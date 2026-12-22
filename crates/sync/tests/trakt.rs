use mp_library::{ItemMeta, Library, VideoRef};
use mp_sync::trakt::*;
use serde_json::json;
use wiremock::matchers::{body_json, body_partial_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const MIN: i64 = 60_000;

fn config(server: &MockServer) -> TraktConfig {
    TraktConfig::new("CID", None).with_base_url(server.uri())
}

fn fresh_token() -> TraktToken {
    TraktToken {
        access_token: "ACCESS".into(),
        refresh_token: "REFRESH".into(),
        expires_at: i64::MAX / 2,
    }
}

fn client(server: &MockServer) -> TraktClient {
    TraktClient::with_client(reqwest::Client::new(), config(server), fresh_token())
}

#[tokio::test]
async fn device_flow_statuses() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth/device/code"))
        .and(header("trakt-api-key", "CID"))
        .and(body_json(json!({"client_id": "CID"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "device_code": "DEV", "user_code": "5055CC52", "verification_url": "https://trakt.tv/activate",
            "expires_in": 600, "interval": 5
        })))
        .mount(&server)
        .await;
    for (status, prio) in [(400, 1), (429, 2), (418, 3)] {
        Mock::given(method("POST"))
            .and(path("/oauth/device/token"))
            .respond_with(ResponseTemplate::new(status))
            .up_to_n_times(1)
            .with_priority(prio)
            .mount(&server)
            .await;
    }
    Mock::given(method("POST"))
        .and(path("/oauth/device/token"))
        .and(body_json(json!({"code": "DEV", "client_id": "CID"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "A", "token_type": "bearer", "expires_in": 7_776_000,
            "refresh_token": "R", "scope": "public", "created_at": 1_800_000_000
        })))
        .with_priority(4)
        .mount(&server)
        .await;

    let auth = DeviceAuth::with_client(reqwest::Client::new(), config(&server));
    let code = auth.start().await.unwrap();
    assert_eq!(code.user_code, "5055CC52");
    assert!(matches!(
        auth.poll(&code).await,
        Err(TraktError::AuthorizationPending)
    ));
    assert!(matches!(auth.poll(&code).await, Err(TraktError::SlowDown)));
    assert!(matches!(
        auth.poll(&code).await,
        Err(TraktError::AuthorizationDenied)
    ));
    let t = auth.poll(&code).await.unwrap();
    assert_eq!(t.access_token, "A");
    assert_eq!(t.expires_at, 1_800_000_000 + 7_776_000);
}

#[tokio::test]
async fn older_apps_still_send_their_secret() {
    let server = MockServer::start().await;
    let tokens = ResponseTemplate::new(200)
        .set_body_json(json!({"access_token": "A", "refresh_token": "R", "expires_in": 604_800}));
    for (p, body) in [
        (
            "/oauth/device/token",
            json!({"code": "DEV", "client_id": "CID", "client_secret": "SECRET"}),
        ),
        (
            "/oauth/token",
            json!({
                "refresh_token": "REFRESH", "client_id": "CID", "client_secret": "SECRET",
                "redirect_uri": "urn:ietf:wg:oauth:2.0:oob", "grant_type": "refresh_token"
            }),
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(p))
            .and(body_json(body))
            .respond_with(tokens.clone())
            .expect(1)
            .mount(&server)
            .await;
    }
    let config = TraktConfig::new("CID", Some("SECRET")).with_base_url(server.uri());
    let auth = DeviceAuth::with_client(reqwest::Client::new(), config);
    let code = DeviceCode {
        device_code: "DEV".into(),
        user_code: String::new(),
        verification_url: String::new(),
        expires_in: 600,
        interval: 5,
    };
    auth.poll(&code).await.unwrap();
    auth.refresh(&fresh_token()).await.unwrap();
}

#[tokio::test]
async fn refreshes_expired_token_before_calling() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .and(body_json(json!({
            "refresh_token": "OLDR", "client_id": "CID", "grant_type": "refresh_token",
            "redirect_uri": "urn:ietf:wg:oauth:2.0:oob"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "NEWA", "refresh_token": "NEWR", "expires_in": 7_776_000, "created_at": 4_000_000_000i64
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/sync/last_activities"))
        .and(header("authorization", "Bearer NEWA"))
        .and(header("trakt-api-version", "2"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"all": "2026-12-01T00:00:00.000Z"})),
        )
        .mount(&server)
        .await;

    let expired = TraktToken {
        access_token: "OLDA".into(),
        refresh_token: "OLDR".into(),
        expires_at: 0,
    };
    let c = TraktClient::with_client(reqwest::Client::new(), config(&server), expired);
    let a = c.last_activities().await.unwrap();
    assert_eq!(a.all.as_deref(), Some("2026-12-01T00:00:00.000Z"));
    assert_eq!(c.token().await.refresh_token, "NEWR");
}

#[tokio::test]
async fn revoked_token_gives_unauthenticated() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/sync/playback"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    assert!(matches!(
        client(&server).playback().await,
        Err(TraktError::Unauthenticated)
    ));
}

#[tokio::test]
async fn follows_pagination() {
    let server = MockServer::start().await;
    let movie = |imdb: &str| {
        json!({"plays": 1, "last_watched_at": "2026-01-01T00:00:00.000Z",
               "movie": {"title": imdb, "year": 2000, "ids": {"trakt": 1, "imdb": imdb}}})
    };
    for (page, body) in [
        ("1", json!([movie("tt1"), movie("tt2")])),
        ("2", json!([movie("tt3")])),
    ] {
        Mock::given(method("GET"))
            .and(path("/sync/watched/movies"))
            .and(query_param("page", page))
            .and(query_param("limit", "100"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("x-pagination-page", page)
                    .insert_header("x-pagination-page-count", "2")
                    .set_body_json(body),
            )
            .expect(1)
            .mount(&server)
            .await;
    }
    let all = client(&server).watched_movies().await.unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[2].movie.ids.imdb.as_deref(), Some("tt3"));
}

#[tokio::test]
async fn scrobbles_episode() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/scrobble/pause"))
        .and(body_json(json!({
            "show": {"ids": {"imdb": "tt2"}}, "episode": {"season": 1, "number": 3}, "progress": 42.5
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 1, "action": "pause"})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/scrobble/stop"))
        .respond_with(ResponseTemplate::new(409))
        .mount(&server)
        .await;

    let meta = ItemMeta::new("tt2", "series", "Show");
    let target = ScrobbleTarget::from_library(&meta, &VideoRef::episode("tt2", 1, 3)).unwrap();
    let c = client(&server);
    c.scrobble(ScrobbleAction::Pause, &target, 42.5)
        .await
        .unwrap();
    // 409 "already scrobbled" is not an error.
    c.scrobble(ScrobbleAction::Stop, &target, 95.0)
        .await
        .unwrap();
    // Non-IMDb items cannot be scrobbled.
    assert!(
        ScrobbleTarget::from_library(
            &ItemMeta::new("kitsu:1", "series", "x"),
            &VideoRef::movie("x")
        )
        .is_none()
    );
}

async fn mount_remote_state(server: &MockServer, activities: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path("/sync/last_activities"))
        .respond_with(ResponseTemplate::new(200).set_body_json(activities))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/sync/watched/movies"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"plays": 2, "last_watched_at": "2026-11-01T20:00:00.000Z",
             "movie": {"title": "Remote Film", "year": 2010, "ids": {"trakt": 5, "imdb": "tt5"}}},
            {"plays": 1, "last_watched_at": "2026-11-02T20:00:00.000Z",
             "movie": {"title": "No IMDb", "year": 2011, "ids": {"trakt": 6}}}
        ])))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/sync/watched/shows"))
        .and(query_param("extended", "progress"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"plays": 2, "last_watched_at": "2026-11-03T20:00:00.000Z",
             "show": {"title": "Remote Show", "year": 2020, "ids": {"trakt": 7, "imdb": "tt7"}},
             "seasons": [{"number": 1, "episodes": [
                {"number": 1, "plays": 1, "last_watched_at": "2026-11-03T19:00:00.000Z"},
                {"number": 2, "plays": 1, "last_watched_at": "2026-11-03T20:00:00.000Z"}
             ]}]}
        ])))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/sync/playback"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"progress": 25.0, "paused_at": "2026-11-04T20:00:00.000Z", "id": 9, "type": "episode",
             "episode": {"season": 1, "number": 3, "title": "E3", "ids": {"trakt": 99}},
             "show": {"title": "Remote Show", "year": 2020, "ids": {"trakt": 7, "imdb": "tt7"}}}
        ])))
        .mount(server)
        .await;
}

#[tokio::test]
async fn full_sync_pushes_then_pulls_and_skips_when_unchanged() {
    let server = MockServer::start().await;
    let activities = json!({
        "all": "2026-11-04T20:00:00.000Z",
        "movies": {"watched_at": "2026-11-02T20:00:00.000Z", "paused_at": null},
        "episodes": {"watched_at": "2026-11-03T20:00:00.000Z", "paused_at": "2026-11-04T20:00:00.000Z"}
    });
    mount_remote_state(&server, activities).await;

    // Local plays to push: one movie, two episodes of one show.
    let lib = Library::open_in_memory().unwrap();
    let film = ItemMeta::new("tt1", "movie", "Local Film");
    let show = ItemMeta::new("tt2", "series", "Local Show");
    let t = parse_time("2026-12-01T10:00:00.000Z").unwrap();
    lib.mark_watched(&film, &VideoRef::movie("tt1"), t).unwrap();
    lib.mark_watched(&show, &VideoRef::episode("tt2", 1, 1), t + MIN)
        .unwrap();
    lib.mark_watched(&show, &VideoRef::episode("tt2", 1, 2), t + 2 * MIN)
        .unwrap();

    let pushed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let seen = pushed.clone();
    Mock::given(method("POST"))
        .and(path("/sync/history"))
        .respond_with(move |req: &Request| {
            seen.lock()
                .unwrap()
                .push(serde_json::from_slice(&req.body).unwrap());
            ResponseTemplate::new(201).set_body_json(json!({"added": {"movies": 1, "episodes": 2}}))
        })
        .mount(&server)
        .await;

    let c = client(&server);
    let now = t + 10 * MIN;
    let report = TraktSync::run(&lib, &c, now).await.unwrap();
    assert_eq!(report.pushed_movies, 1);
    assert_eq!(report.pushed_episodes, 2);
    assert_eq!(
        report.pulled_watched, 3,
        "2 episodes + 1 movie with an IMDb id"
    );
    assert_eq!(report.pulled_progress, 1);

    let body = pushed.lock().unwrap()[0].clone();
    assert_eq!(
        body["movies"],
        json!([{"ids": {"imdb": "tt1"}, "watched_at": "2026-12-01T10:00:00.000Z"}])
    );
    assert_eq!(
        body["shows"],
        json!([{"ids": {"imdb": "tt2"}, "seasons": [{"number": 1, "episodes": [
            {"number": 1, "watched_at": "2026-12-01T10:01:00.000Z"},
            {"number": 2, "watched_at": "2026-12-01T10:02:00.000Z"}
        ]}]}])
    );

    // Pulled into the library.
    let w = lib.watched_for_item("tt5").unwrap();
    assert_eq!((w.len(), w[0].plays), (1, 2));
    assert_eq!(lib.item("tt5").unwrap().unwrap().meta.name, "Remote Film");
    assert_eq!(lib.watched_for_item("tt7").unwrap().len(), 2);
    let p = lib.progress("tt7", "tt7:1:3").unwrap().unwrap();
    assert!((p.fraction() - 0.25).abs() < 1e-6);
    // The show is next up / resumable in continue watching.
    assert!(
        lib.continue_watching(10)
            .unwrap()
            .iter()
            .any(|c| c.item.id == "tt7")
    );

    // Second run: nothing new locally, nothing changed remotely.
    let report = TraktSync::run(&lib, &c, now + MIN).await.unwrap();
    assert!(report.remote_unchanged);
    assert_eq!((report.pushed_movies, report.pulled_watched), (0, 0));
    assert_eq!(
        pushed.lock().unwrap().len(),
        1,
        "pulled plays are not pushed back"
    );

    // A new local play after that is pushed on the next run.
    lib.mark_watched(&film, &VideoRef::movie("tt1"), now + 2 * MIN)
        .unwrap();
    TraktSync::run(&lib, &c, now + 3 * MIN).await.unwrap();
    assert_eq!(pushed.lock().unwrap().len(), 2);

    // Reset forgets cursors, so everything is pulled again.
    TraktSync::reset(&lib).unwrap();
    let report = TraktSync::run(&lib, &c, now + 4 * MIN).await.unwrap();
    assert!(!report.remote_unchanged);
}
