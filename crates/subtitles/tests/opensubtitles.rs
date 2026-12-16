use mp_subtitles::opensubtitles::{OpenSubtitles, OpenSubtitlesError, Query};
use mp_subtitles::{Language, SubtitleSource, SubtitleTrack, rank_tracks};
use serde_json::json;
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn os(server: &MockServer) -> OpenSubtitles {
    OpenSubtitles::with_client(reqwest::Client::new(), "KEY", "TestPlayer v0.1")
        .with_base_url(server.uri())
}

fn result(
    file_id: u64,
    lang: &str,
    downloads: u64,
    hash_match: bool,
    hi: bool,
) -> serde_json::Value {
    json!({
        "id": file_id.to_string(), "type": "subtitle",
        "attributes": {
            "language": lang, "download_count": downloads, "hearing_impaired": hi,
            "machine_translated": false, "ai_translated": false, "moviehash_match": hash_match,
            "release": format!("Release.{file_id}"), "fps": 23.976,
            "files": [{"file_id": file_id, "cd_number": 1, "file_name": format!("{file_id}.srt")}]
        }
    })
}

#[tokio::test]
async fn search_rank_and_download() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/subtitles"))
        .and(header("Api-Key", "KEY"))
        .and(header("User-Agent", "TestPlayer v0.1"))
        .and(query_param("imdb_id", "111161"))
        .and(query_param("languages", "en,pt-br"))
        .and(query_param("moviehash", "8e245d9679d31e12"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 4, "total_pages": 1, "page": 1,
            "data": [
                result(1, "en", 5000, false, false),
                result(2, "en", 10, true, false),
                result(3, "pt-BR", 900, false, false),
                result(4, "en", 99_999, false, true),
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/download"))
        .and(body_json(json!({"file_id": 2})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "link": "https://dl.opensubtitles.org/x/2.srt", "file_name": "2.srt",
            "requests": 1, "remaining": 4, "message": "ok",
            "reset_time": "23 hours", "reset_time_utc": "2026-12-17T00:00:00.000Z"
        })))
        .mount(&server)
        .await;

    let client = os(&server);
    let q = Query {
        imdb_id: Some("tt0111161".into()),
        movie_hash: Some("8e245d9679d31e12".into()),
        languages: vec![Language::parse("en"), Language::parse("pob")],
        ..Default::default()
    };
    let tracks = client.search(&q).await.unwrap();
    assert_eq!(tracks.len(), 4);
    assert!(tracks.iter().all(|t| t.url.is_none()));

    let ranked = rank_tracks(tracks, &q.languages, false);
    let ids: Vec<&str> = ranked.iter().map(|t| t.id.as_str()).collect();
    // Hash match first even with few downloads; hearing-impaired after regular.
    assert_eq!(
        ids,
        [
            "opensubtitles:2",
            "opensubtitles:1",
            "opensubtitles:4",
            "opensubtitles:3"
        ]
    );

    let best = client.resolve(ranked[0].clone()).await.unwrap();
    assert_eq!(
        best.url.as_deref(),
        Some("https://dl.opensubtitles.org/x/2.srt")
    );
    assert_eq!(best.label.as_deref(), Some("Release.2"));
    assert!(matches!(
        best.source,
        SubtitleSource::OpenSubtitles {
            hash_match: true,
            ..
        }
    ));
}

#[tokio::test]
async fn login_then_bearer_and_quota() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/login"))
        .and(body_json(json!({"username": "u", "password": "p"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "user": {"allowed_downloads": 20}, "base_url": "vip-api.opensubtitles.com", "token": "JWT", "status": 200
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/download"))
        .and(header("Authorization", "Bearer JWT"))
        .respond_with(ResponseTemplate::new(406).set_body_json(json!({
            "requests": 21, "remaining": -1, "message": "You have downloaded your allowed 20 subtitles for 24h",
            "reset_time": "3 hours and 2 minutes", "reset_time_utc": "2026-12-17T00:00:00.000Z"
        })))
        .mount(&server)
        .await;

    let client = os(&server);
    assert_eq!(client.login("u", "p").await.unwrap(), "JWT");
    match client.download(7).await {
        Err(OpenSubtitlesError::QuotaExceeded { reset_time }) => {
            assert_eq!(reset_time, "3 hours and 2 minutes")
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn bad_key_and_rate_limit() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/subtitles"))
        .and(query_param("query", "sintel"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "2"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/subtitles"))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_json(json!({"message": "You cannot consume this service"})),
        )
        .mount(&server)
        .await;

    let client = os(&server);
    let q = Query {
        query: Some("Sintel".into()),
        ..Default::default()
    };
    assert!(matches!(
        client.search(&q).await,
        Err(OpenSubtitlesError::RateLimited {
            retry_after: Some(_)
        })
    ));
    let q = Query {
        imdb_id: Some("tt1".into()),
        ..Default::default()
    };
    assert!(matches!(
        client.search(&q).await,
        Err(OpenSubtitlesError::Unauthenticated)
    ));
}

#[test]
fn mixes_with_addon_tracks() {
    let sub: mp_addons::Subtitle =
        serde_json::from_value(json!({"url": "https://addon/en.vtt", "lang": "eng"})).unwrap();
    let addon = SubtitleTrack::from_addon("Subs", &sub);
    assert_eq!(addon.language, Language::parse("en"));
    assert_eq!(addon.url.as_deref(), Some("https://addon/en.vtt"));
}
