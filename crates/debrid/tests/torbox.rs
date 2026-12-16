mod common;

use common::*;
use mp_debrid::torbox::TorBox;
use mp_debrid::{Availability, DebridError, DebridProvider, ProviderKind, provider_with_api_key};
use serde_json::json;
use wiremock::matchers::{body_string_contains, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn tb(server: &MockServer) -> TorBox {
    TorBox::with_client(client(), "KEY").with_base_url(server.uri())
}

fn ok(data: serde_json::Value) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .set_body_json(json!({"success": true, "error": null, "detail": "ok", "data": data}))
}

#[tokio::test]
async fn check_cached_lists_cached_hashes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/torrents/checkcached"))
        .and(header("authorization", "Bearer KEY"))
        .and(query_param("hash", format!("{HASH},{HASH2}")))
        .and(query_param("format", "list"))
        .respond_with(ok(json!([{"name": "Movie", "size": 1, "hash": HASH2}])))
        .mount(&server)
        .await;
    let got = tb(&server).check_cached(&[hash(), hash2()]).await.unwrap();
    assert_eq!(got, vec![Availability::NotCached, Availability::Cached]);
}

#[tokio::test]
async fn check_cached_none() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/torrents/checkcached"))
        .respond_with(ok(serde_json::Value::Null))
        .mount(&server)
        .await;
    let got = tb(&server).check_cached(&[hash()]).await.unwrap();
    assert_eq!(got, vec![Availability::NotCached]);
}

#[tokio::test]
async fn resolve_creates_waits_and_requests_link() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/torrents/createtorrent"))
        .and(body_string_contains("name=\"magnet\""))
        .and(body_string_contains(format!("urn:btih:{HASH}")))
        .respond_with(ok(json!({"torrent_id": 77, "hash": HASH, "auth_id": "x"})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/torrents/mylist"))
        .and(query_param("id", "77"))
        .respond_with(ok(json!({"id": 77, "hash": HASH, "download_present": false, "progress": 0.5, "files": []})))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/torrents/mylist"))
        .respond_with(ok(
            json!({"id": 77, "hash": HASH, "download_present": true, "progress": 1.0, "files": [
                {"id": 0, "name": "Movie/movie.mkv", "short_name": "movie.mkv", "size": 5_000u64},
                {"id": 1, "name": "Movie/movie.srt", "short_name": "movie.srt", "size": 5u64}
            ]}),
        ))
        .with_priority(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/torrents/requestdl"))
        .and(query_param("torrent_id", "77"))
        .and(query_param("file_id", "0"))
        .and(query_param("token", "KEY"))
        .respond_with(ok(json!("https://cdn.example/movie.mkv")))
        .expect(1)
        .mount(&server)
        .await;

    let link = tb(&server).resolve(&torrent(), &fast()).await.unwrap();
    assert_eq!(link.url, "https://cdn.example/movie.mkv");
    assert_eq!(link.filename.as_deref(), Some("movie.mkv"));
    assert_eq!(link.size, Some(5_000));
}

#[tokio::test]
async fn auth_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user/me"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "success": false, "error": "BAD_TOKEN", "detail": "Invalid token", "data": null
        })))
        .mount(&server)
        .await;
    assert!(matches!(
        tb(&server).account().await,
        Err(DebridError::Unauthenticated)
    ));
}

#[test]
fn factory_builds_every_provider() {
    for kind in ProviderKind::ALL {
        let p = provider_with_api_key(kind, "k");
        assert_eq!(p.kind(), kind);
        assert_eq!(ProviderKind::from_id(p.id()), Some(kind));
    }
}
