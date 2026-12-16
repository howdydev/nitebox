mod common;

use std::time::Duration;

use common::*;
use mp_debrid::realdebrid::{Credentials, DeviceAuth, OAuthToken, RealDebrid};
use mp_debrid::{Availability, DebridError, DebridProvider, ResolveOptions};
use serde_json::json;
use wiremock::matchers::{body_string_contains, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn rd(server: &MockServer) -> RealDebrid {
    RealDebrid::with_client(client(), Credentials::ApiToken("TOKEN".into())).with_base_urls(
        format!("{}/rest/1.0", server.uri()),
        format!("{}/oauth/v2", server.uri()),
    )
}

fn files_json(selected: [u8; 3]) -> serde_json::Value {
    json!([
        {"id": 1, "path": "/Movie/Sample/movie-sample.mkv", "bytes": 50_000_000u64, "selected": selected[0]},
        {"id": 2, "path": "/Movie/movie.mkv", "bytes": 4_000_000_000u64, "selected": selected[1]},
        {"id": 3, "path": "/Movie/movie.nfo", "bytes": 2_000u64, "selected": selected[2]},
    ])
}

async fn empty_torrent_list(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/rest/1.0/torrents"))
        .respond_with(ResponseTemplate::new(204))
        .mount(server)
        .await;
}

#[tokio::test]
async fn resolve_adds_selects_and_unrestricts() {
    let server = MockServer::start().await;
    empty_torrent_list(&server).await;

    Mock::given(method("POST"))
        .and(path("/rest/1.0/torrents/addMagnet"))
        .and(header("authorization", "Bearer TOKEN"))
        .and(body_string_contains(format!("btih%3A{HASH}")))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": "TID", "uri": "x"})))
        .expect(1)
        .mount(&server)
        .await;

    // First look: still converting the magnet.
    Mock::given(method("GET"))
        .and(path("/rest/1.0/torrents/info/TID"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "magnet_conversion", "progress": 0, "files": [], "links": []
        })))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    // Then: waiting for file selection.
    Mock::given(method("GET"))
        .and(path("/rest/1.0/torrents/info/TID"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "waiting_files_selection", "progress": 0, "files": files_json([0, 0, 0]), "links": []
        })))
        .up_to_n_times(1)
        .with_priority(2)
        .mount(&server)
        .await;
    // After selection: downloaded (cached), one link for the one selected file.
    Mock::given(method("GET"))
        .and(path("/rest/1.0/torrents/info/TID"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "downloaded", "progress": 100, "files": files_json([0, 1, 0]),
            "links": ["https://real-debrid.com/d/LOCKED"]
        })))
        .with_priority(3)
        .mount(&server)
        .await;

    // The largest non-sample video is file 2.
    Mock::given(method("POST"))
        .and(path("/rest/1.0/torrents/selectFiles/TID"))
        .and(body_string_contains("files=2"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/rest/1.0/unrestrict/link"))
        .and(body_string_contains(
            "link=https%3A%2F%2Freal-debrid.com%2Fd%2FLOCKED",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "U", "filename": "movie.mkv", "filesize": 4_000_000_000u64,
            "download": "https://cdn.example/movie.mkv", "streamable": 1
        })))
        .expect(1)
        .mount(&server)
        .await;

    let link = rd(&server).resolve(&torrent(), &fast()).await.unwrap();
    assert_eq!(link.url, "https://cdn.example/movie.mkv");
    assert_eq!(link.filename.as_deref(), Some("movie.mkv"));
    assert_eq!(link.size, Some(4_000_000_000));
}

#[tokio::test]
async fn resolve_reuses_downloaded_torrent_and_honours_file_idx() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/1.0/torrents"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "OLD", "hash": HASH.to_uppercase(), "status": "downloaded", "filename": "Movie"}
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/1.0/torrents/info/OLD"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "downloaded", "files": files_json([1, 1, 1]),
            "links": ["https://rd/d/1", "https://rd/d/2", "https://rd/d/3"]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/rest/1.0/torrents/addMagnet"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    // file_idx 0 is the first torrent file (Real-Debrid id 1) -> first link.
    Mock::given(method("POST"))
        .and(path("/rest/1.0/unrestrict/link"))
        .and(body_string_contains("link=https%3A%2F%2Frd%2Fd%2F1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "download": "https://cdn.example/sample.mkv", "filename": "movie-sample.mkv", "filesize": 50_000_000u64
        })))
        .expect(1)
        .mount(&server)
        .await;

    let link = rd(&server)
        .resolve(&torrent().with_file_idx(0), &fast())
        .await
        .unwrap();
    assert_eq!(link.url, "https://cdn.example/sample.mkv");
}

#[tokio::test]
async fn resolve_times_out_while_downloading() {
    let server = MockServer::start().await;
    empty_torrent_list(&server).await;
    Mock::given(method("POST"))
        .and(path("/rest/1.0/torrents/addMagnet"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": "TID"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/1.0/torrents/info/TID"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "downloading", "progress": 40, "files": files_json([0, 1, 0]), "links": []
        })))
        .mount(&server)
        .await;

    let opts = ResolveOptions {
        poll_interval: Duration::from_millis(10),
        max_wait: Duration::from_millis(50),
    };
    let err = rd(&server).resolve(&torrent(), &opts).await.unwrap_err();
    match err {
        DebridError::NotReady { progress: Some(p) } => assert!((p - 0.4).abs() < 1e-6),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn check_cached_uses_own_torrents() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/1.0/torrents"))
        .and(query_param("limit", "100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "A", "hash": HASH, "status": "downloaded"},
            {"id": "B", "hash": HASH2, "status": "downloading"}
        ])))
        .mount(&server)
        .await;

    let got = rd(&server).check_cached(&[hash(), hash2()]).await.unwrap();
    assert_eq!(got, vec![Availability::Cached, Availability::Unknown]);
}

#[tokio::test]
async fn maps_error_codes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/1.0/user"))
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(json!({"error": "bad_token", "error_code": 8})),
        )
        .mount(&server)
        .await;
    empty_torrent_list(&server).await;
    Mock::given(method("POST"))
        .and(path("/rest/1.0/torrents/addMagnet"))
        .respond_with(
            ResponseTemplate::new(451)
                .set_body_json(json!({"error": "infringing_file", "error_code": 35})),
        )
        .mount(&server)
        .await;

    let p = rd(&server);
    assert!(matches!(
        p.account().await,
        Err(DebridError::Unauthenticated)
    ));
    assert!(
        matches!(p.resolve(&torrent(), &fast()).await, Err(DebridError::Blocked(m)) if m == "infringing_file")
    );
}

#[tokio::test]
async fn rate_limit_reads_retry_after() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/1.0/user"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "7"))
        .mount(&server)
        .await;
    let err = rd(&server).account().await.unwrap_err();
    assert!(
        matches!(err, DebridError::RateLimited { retry_after: Some(d) } if d == Duration::from_secs(7))
    );
}

#[tokio::test]
async fn account_info() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/1.0/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 1, "username": "alice", "type": "premium", "premium": 86400, "expiration": "2027-01-01T00:00:00.000Z"
        })))
        .mount(&server)
        .await;
    let a = rd(&server).account().await.unwrap();
    assert_eq!(a.username.as_deref(), Some("alice"));
    assert!(a.premium);
    assert!(a.premium_until.is_some());
}

#[tokio::test]
async fn device_code_flow() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/oauth/v2/device/code"))
        .and(query_param("client_id", "X245A4XAIBGVM"))
        .and(query_param("new_credentials", "yes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "device_code": "DEV", "user_code": "ABCD1234", "interval": 5, "expires_in": 1800,
            "verification_url": "https://real-debrid.com/device",
            "direct_verification_url": "https://real-debrid.com/authorize?client_id=X245A4XAIBGVM&device_id=ABCD1234"
        })))
        .mount(&server)
        .await;
    // Not approved yet the first time.
    Mock::given(method("GET"))
        .and(path("/oauth/v2/device/credentials"))
        .respond_with(
            ResponseTemplate::new(403).set_body_json(json!({"error": "authorization_pending"})),
        )
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/oauth/v2/device/credentials"))
        .and(query_param("code", "DEV"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "client_id": "USERCID", "client_secret": "USERSECRET"
        })))
        .with_priority(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/oauth/v2/token"))
        .and(body_string_contains("client_id=USERCID"))
        .and(body_string_contains("client_secret=USERSECRET"))
        .and(body_string_contains("code=DEV"))
        .and(body_string_contains("grant_type=http%3A%2F%2Foauth.net%2Fgrant_type%2Fdevice%2F1.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "ACCESS", "expires_in": 3600, "token_type": "Bearer", "refresh_token": "REFRESH"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let auth = DeviceAuth::with_client(client(), "X245A4XAIBGVM")
        .with_base_url(format!("{}/oauth/v2", server.uri()));
    let code = auth.start().await.unwrap();
    assert_eq!(code.user_code, "ABCD1234");
    assert!(matches!(
        auth.poll(&code).await,
        Err(DebridError::AuthorizationPending)
    ));
    let token = auth.poll(&code).await.unwrap();
    assert_eq!(token.access_token, "ACCESS");
    assert_eq!(token.refresh_token, "REFRESH");
    assert_eq!(token.client_id, "USERCID");
}

#[tokio::test]
async fn expired_oauth_token_is_refreshed() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth/v2/token"))
        .and(body_string_contains("code=OLDREFRESH"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "NEWACCESS", "expires_in": 3600, "token_type": "Bearer", "refresh_token": "NEWREFRESH"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/1.0/user"))
        .and(header("authorization", "Bearer NEWACCESS"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"username": "bob", "type": "free", "premium": 0})),
        )
        .expect(2)
        .mount(&server)
        .await;

    let expired = OAuthToken {
        client_id: "CID".into(),
        client_secret: "SECRET".into(),
        access_token: "OLD".into(),
        refresh_token: "OLDREFRESH".into(),
        expires_at: 0,
    };
    let p = RealDebrid::with_client(client(), Credentials::OAuth(expired)).with_base_urls(
        format!("{}/rest/1.0", server.uri()),
        format!("{}/oauth/v2", server.uri()),
    );
    assert!(!p.account().await.unwrap().premium);
    // Second call reuses the fresh token without refreshing again.
    p.account().await.unwrap();
    match p.credentials().await {
        Credentials::OAuth(t) => {
            assert_eq!(t.access_token, "NEWACCESS");
            assert_eq!(t.refresh_token, "NEWREFRESH");
        }
        other => panic!("unexpected {other:?}"),
    }
}
