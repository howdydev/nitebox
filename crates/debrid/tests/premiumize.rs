mod common;

use common::*;
use mp_debrid::premiumize::Premiumize;
use mp_debrid::{Availability, DebridError, DebridProvider};
use serde_json::json;
use wiremock::matchers::{body_string_contains, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn pm(server: &MockServer) -> Premiumize {
    Premiumize::with_client(client(), "KEY").with_base_url(server.uri())
}

#[tokio::test]
async fn check_cached_maps_each_item() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/cache/check"))
        .and(query_param("apikey", "KEY"))
        .and(query_param("items[]", HASH))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "success", "response": [true, false], "transcoded": [false, false],
            "filename": ["movie.mkv", null], "filesize": ["123", null]
        })))
        .mount(&server)
        .await;
    let got = pm(&server).check_cached(&[hash(), hash2()]).await.unwrap();
    assert_eq!(got, vec![Availability::Cached, Availability::NotCached]);
}

#[tokio::test]
async fn resolve_uses_directdl() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/transfer/directdl"))
        .and(query_param("apikey", "KEY"))
        .and(body_string_contains(format!("btih%3A{HASH}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "success", "location": "x", "filename": "Movie", "filesize": 0,
            "content": [
                {"path": "Movie/movie.mkv", "size": 4_000u64, "link": "https://cdn.example/movie.mkv", "stream_link": "https://cdn.example/movie.mp4"},
                {"path": "Movie/extra.mkv", "size": 400u64, "link": "https://cdn.example/extra.mkv"}
            ]
        })))
        .mount(&server)
        .await;
    let p = pm(&server);
    let link = p.resolve(&torrent(), &fast()).await.unwrap();
    assert_eq!(link.url, "https://cdn.example/movie.mkv");
    assert_eq!(link.filename.as_deref(), Some("movie.mkv"));
    let link = p
        .resolve(&torrent().with_file_idx(1), &fast())
        .await
        .unwrap();
    assert_eq!(link.url, "https://cdn.example/extra.mkv");
}

#[tokio::test]
async fn resolve_not_cached() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/transfer/directdl"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"status": "error", "message": "content not in cache"})),
        )
        .mount(&server)
        .await;
    assert!(matches!(
        pm(&server).resolve(&torrent(), &fast()).await,
        Err(DebridError::NotCached)
    ));
}

#[tokio::test]
async fn bad_key_and_account() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/account/info"))
        .and(query_param("apikey", "BAD"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"status": "error", "message": "Not logged in."})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/account/info"))
        .and(query_param("apikey", "KEY"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "success", "customer_id": "12345", "premium_until": 1_900_000_000u64, "limit_used": 0.1
        })))
        .mount(&server)
        .await;

    let bad = Premiumize::with_client(client(), "BAD").with_base_url(server.uri());
    assert!(matches!(
        bad.account().await,
        Err(DebridError::Unauthenticated)
    ));
    let a = pm(&server).account().await.unwrap();
    assert_eq!(a.username.as_deref(), Some("12345"));
    assert!(a.premium);
}

#[tokio::test]
async fn add_creates_transfer() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/transfer/create"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"status": "success", "id": "T1", "name": "Movie", "type": "torrent"}),
        ))
        .mount(&server)
        .await;
    let added = pm(&server).add(&torrent()).await.unwrap();
    assert_eq!(added.id, "T1");
    assert!(!added.ready);
}
