mod common;

use common::*;
use mp_debrid::alldebrid::{AllDebrid, PinAuth};
use mp_debrid::{Availability, DebridError, DebridProvider};
use serde_json::json;
use wiremock::matchers::{body_string_contains, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn ad(server: &MockServer) -> AllDebrid {
    AllDebrid::with_client(client(), "KEY").with_base_url(server.uri())
}

fn ok(data: serde_json::Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"status": "success", "data": data}))
}

fn err(code: &str) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .set_body_json(json!({"status": "error", "error": {"code": code, "message": "nope"}}))
}

#[tokio::test]
async fn resolve_waits_then_unlocks_biggest_video() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v4/magnet/upload"))
        .and(header("authorization", "Bearer KEY"))
        .and(query_param("agent", "mp-media-player"))
        .and(body_string_contains(format!("btih%3A{HASH}")))
        .respond_with(ok(
            json!({"magnets": [{"magnet": "m", "hash": HASH, "id": 42, "ready": false}]}),
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v4.1/magnet/status"))
        .and(body_string_contains("id=42"))
        .respond_with(ok(json!({"magnets": {"id": 42, "hash": HASH, "status": "Downloading", "statusCode": 1, "downloaded": 50, "size": 100}})))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v4.1/magnet/status"))
        .respond_with(ok(
            json!({"magnets": {"id": 42, "hash": HASH, "status": "Ready", "statusCode": 4}}),
        ))
        .with_priority(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v4/magnet/files"))
        .and(body_string_contains("id%5B%5D=42"))
        .respond_with(ok(json!({"magnets": [{"id": "42", "files": [
            {"n": "Show", "e": [
                {"n": "S01E01.mkv", "s": 1_000_000u64, "l": "https://alldebrid.com/f/E1"},
                {"n": "S01E02.mkv", "s": 3_000_000u64, "l": "https://alldebrid.com/f/E2"},
                {"n": "Subs", "e": [{"n": "en.srt", "s": 10u64, "l": "https://alldebrid.com/f/SRT"}]}
            ]}
        ]}]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v4/link/unlock"))
        .and(query_param("link", "https://alldebrid.com/f/E2"))
        .respond_with(ok(json!({"link": "https://cdn.example/e2.mkv", "filename": "S01E02.mkv", "filesize": 3_000_000u64})))
        .expect(1)
        .mount(&server)
        .await;

    let link = ad(&server).resolve(&torrent(), &fast()).await.unwrap();
    assert_eq!(link.url, "https://cdn.example/e2.mkv");
    assert_eq!(link.filename.as_deref(), Some("S01E02.mkv"));
}

#[tokio::test]
async fn resolve_by_file_idx_and_delayed_link() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v4/magnet/upload"))
        .respond_with(ok(
            json!({"magnets": [{"hash": HASH, "id": 7, "ready": true}]}),
        ))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v4.1/magnet/status"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v4/magnet/files"))
        .respond_with(ok(json!({"magnets": [{"id": "7", "files": [
            {"n": "a.mkv", "s": 9_000u64, "l": "https://alldebrid.com/f/A"},
            {"n": "b.mkv", "s": 1_000u64, "l": "https://alldebrid.com/f/B"}
        ]}]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v4/link/unlock"))
        .and(query_param("link", "https://alldebrid.com/f/B"))
        .respond_with(ok(
            json!({"link": "", "filename": "b.mkv", "filesize": 1000, "delayed": 99}),
        ))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v4/link/delayed"))
        .and(query_param("id", "99"))
        .respond_with(ok(
            json!({"status": 2, "time_left": 0, "link": "https://cdn.example/b.mkv"}),
        ))
        .mount(&server)
        .await;

    let link = ad(&server)
        .resolve(&torrent().with_file_idx(1), &fast())
        .await
        .unwrap();
    assert_eq!(link.url, "https://cdn.example/b.mkv");
}

#[tokio::test]
async fn failed_magnet_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v4/magnet/upload"))
        .respond_with(ok(
            json!({"magnets": [{"hash": HASH, "id": 5, "ready": false}]}),
        ))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v4.1/magnet/status"))
        .respond_with(ok(
            json!({"magnets": {"id": 5, "status": "Dead", "statusCode": 7}}),
        ))
        .mount(&server)
        .await;
    let e = ad(&server).resolve(&torrent(), &fast()).await.unwrap_err();
    assert!(matches!(e, DebridError::Provider { code: Some(c), .. } if c == "MAGNET_STATUS_7"));
}

#[tokio::test]
async fn check_cached_and_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v4.1/magnet/status"))
        .respond_with(ok(json!({"magnets": [
            {"id": 1, "hash": HASH, "status": "Ready", "statusCode": 4},
            {"id": 2, "hash": HASH2, "status": "Downloading", "statusCode": 1}
        ]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v4/user"))
        .respond_with(err("AUTH_BAD_APIKEY"))
        .mount(&server)
        .await;

    let p = ad(&server);
    let got = p.check_cached(&[hash2(), hash()]).await.unwrap();
    assert_eq!(got, vec![Availability::Unknown, Availability::Cached]);
    assert!(matches!(
        p.account().await,
        Err(DebridError::Unauthenticated)
    ));
}

#[tokio::test]
async fn account_info() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v4/user"))
        .respond_with(ok(json!({"user": {"username": "carol", "isPremium": true, "premiumUntil": 1_900_000_000u64}})))
        .mount(&server)
        .await;
    let a = ad(&server).account().await.unwrap();
    assert_eq!(a.username.as_deref(), Some("carol"));
    assert!(a.premium);
    assert_eq!(a.premium_until, Some(1_900_000_000));
}

#[tokio::test]
async fn pin_flow() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v4.1/pin/get"))
        .respond_with(ok(json!({
            "pin": "ABCD", "check": "CHK", "expires_in": 600,
            "user_url": "https://alldebrid.com/pin/?pin=ABCD", "base_url": "https://alldebrid.com/pin/"
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v4/pin/check"))
        .respond_with(ok(json!({"activated": false, "expires_in": 590})))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v4/pin/check"))
        .and(body_string_contains("pin=ABCD"))
        .and(body_string_contains("check=CHK"))
        .respond_with(ok(
            json!({"activated": true, "apikey": "NEWKEY", "expires_in": 580}),
        ))
        .with_priority(2)
        .mount(&server)
        .await;

    let auth = PinAuth::with_client(client()).with_base_url(server.uri());
    let pin = auth.start().await.unwrap();
    assert_eq!(pin.pin, "ABCD");
    assert!(matches!(
        auth.poll(&pin).await,
        Err(DebridError::AuthorizationPending)
    ));
    assert_eq!(auth.poll(&pin).await.unwrap(), "NEWKEY");
}
