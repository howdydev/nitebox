use mp_skip::aniskip::AniSkip;
use mp_skip::{SegmentKind, SkipSource};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn client(server: &MockServer) -> AniSkip {
    AniSkip::with_client(reqwest::Client::new(), server.uri())
}

#[tokio::test]
async fn maps_and_scales_skip_times() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/skip-times/21/5"))
        .and(query_param("episodeLength", "1420"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "found": true,
            "results": [
                { "interval": { "startTime": 90.0, "endTime": 180.0 }, "skipType": "op",
                  "skipId": "a", "episodeLength": 1420.0 },
                { "interval": { "startTime": 1300.0, "endTime": 1390.0 }, "skipType": "mixed-ed",
                  "skipId": "b", "episodeLength": 1400.0 },
                { "interval": { "startTime": 0.0, "endTime": 60.0 }, "skipType": "recap",
                  "skipId": "c", "episodeLength": 1800.0 }
            ],
            "message": "Successfully found skip times", "statusCode": 200
        })))
        .mount(&server)
        .await;

    let segs = client(&server)
        .await
        .skip_times(21, 5, 1420.0)
        .await
        .unwrap();
    assert_eq!(
        segs.len(),
        2,
        "the recap timed for a much longer release is dropped: {segs:?}"
    );
    assert_eq!(segs[0].kind, SegmentKind::Intro);
    assert_eq!((segs[0].start, segs[0].end), (90.0, 180.0));
    assert_eq!(segs[0].source, SkipSource::AniSkip);
    assert_eq!(segs[1].kind, SegmentKind::Credits);
    let scale = 1420.0 / 1400.0;
    assert!((segs[1].start - 1300.0 * scale).abs() < 1e-9);
}

#[tokio::test]
async fn missing_episode_is_empty() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/skip-times/21/999"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "found": false, "results": [], "message": "No episode found", "statusCode": 404
        })))
        .mount(&server)
        .await;
    assert!(
        client(&server)
            .await
            .skip_times(21, 999, 1420.0)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn server_error_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    assert!(
        client(&server)
            .await
            .skip_times(21, 1, 1420.0)
            .await
            .is_err()
    );
}
