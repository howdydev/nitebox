mod support;

use mp_addons::cache::{CachePolicy, unix_now};
use mp_addons::ranking::{Resolution, VideoCodec};
use mp_addons::*;
use serde_json::json;
use std::collections::HashSet;
use std::time::{Duration, Instant};
use support::{MockServer, Route, fixture};

fn addon(
    server: &MockServer,
    id: &str,
    manifest: serde_json::Value,
    enabled: bool,
) -> InstalledAddon {
    let mut m = manifest;
    m["id"] = json!(id);
    m["version"] = json!("1.0.0");
    m["name"] = json!(format!("Add-on {id}"));
    let manifest: Manifest = serde_json::from_value(m).unwrap();
    validate_manifest(&manifest).unwrap();
    InstalledAddon {
        transport_url: server.url(&format!("/{id}/manifest.json")),
        manifest,
        enabled,
    }
}

fn stream_manifest(prefixes: &[&str]) -> serde_json::Value {
    json!({ "types": ["movie", "series"], "resources": ["stream"], "idPrefixes": prefixes })
}

/// alpha: catalog+meta+stream; beta: catalog+stream; gamma: other prefix;
/// slow: times out; broken: HTTP 500; off: disabled.
async fn setup() -> (MockServer, Vec<InstalledAddon>) {
    let s = MockServer::start().await;
    let addons = vec![
        addon(
            &s,
            "alpha",
            json!({
                "types": ["movie"],
                "resources": ["catalog", "meta", "stream"],
                "idPrefixes": ["tt"],
                "catalogs": [
                    { "type": "movie", "id": "top", "name": "Top" },
                    { "type": "movie", "id": "search", "extra": [{ "name": "search", "isRequired": true }] }
                ]
            }),
            true,
        ),
        addon(&s, "slow", stream_manifest(&["tt"]), true),
        addon(
            &s,
            "beta",
            json!({
                "types": ["movie", "series"],
                "resources": ["catalog", { "name": "stream", "types": ["movie"], "idPrefixes": ["tt"] }],
                "catalogs": [{ "type": "movie", "id": "new" }, { "type": "series", "id": "new" }]
            }),
            true,
        ),
        addon(&s, "gamma", stream_manifest(&["other:"]), true),
        addon(&s, "broken", stream_manifest(&["tt"]), true),
        addon(&s, "off", stream_manifest(&["tt"]), false),
    ];
    s.route(
        "/alpha/catalog/movie/top.json",
        Route::json(fixture("catalog.json")),
    );
    s.route(
        "/alpha/catalog/movie/search/search=film.json",
        Route::json(fixture("catalog.json")),
    );
    s.route(
        "/beta/catalog/movie/new.json",
        Route::json(fixture("catalog_beta.json")),
    );
    s.route(
        "/alpha/meta/movie/tt0000001.json",
        Route::json(r#"{"meta":{"id":"tt0000001","type":"movie","name":"Example Film"}}"#),
    );
    s.route(
        "/alpha/stream/movie/tt0000001.json",
        Route::json(fixture("streams_alpha.json")),
    );
    s.route(
        "/beta/stream/movie/tt0000001.json",
        Route::json(fixture("streams_beta.json")),
    );
    s.route(
        "/slow/stream/movie/tt0000001.json",
        Route::json(fixture("streams_beta.json")).delayed(Duration::from_secs(3)),
    );
    s.route("/broken/stream/movie/tt0000001.json", Route::status(500));
    s.route(
        "/off/stream/movie/tt0000001.json",
        Route::json(fixture("streams_beta.json")),
    );
    (s, addons)
}

fn aggregator() -> Aggregator {
    Aggregator::new(reqwest::Client::new()).with_timeout(Duration::from_millis(500))
}

#[tokio::test]
async fn streams_are_tagged_and_failures_isolated() {
    let (s, addons) = setup().await;
    let started = Instant::now();
    let agg = aggregator().streams(&addons, "movie", "tt0000001").await;
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "requests run in parallel with a timeout"
    );

    let ok: Vec<_> = agg
        .results
        .iter()
        .map(|t| (t.addon_id.as_str(), t.value.len()))
        .collect();
    assert_eq!(ok, [("alpha", 2), ("beta", 2)]);
    assert_eq!(agg.results[1].addon_name, "Add-on beta");

    let mut errs: Vec<_> = agg
        .errors
        .iter()
        .map(|e| (e.addon_id.as_str(), e.kind.clone()))
        .collect();
    errs.sort_by_key(|e| e.0);
    assert_eq!(errs[0].0, "broken");
    assert!(
        matches!(&errs[0].1, FailureKind::Request(m) if m.contains("500")),
        "{:?}",
        errs[0].1
    );
    assert_eq!(
        errs[1],
        ("slow", FailureKind::Timeout(Duration::from_millis(500)))
    );
    assert_eq!(agg.errors.len(), 2);
    assert_eq!(agg.errors[0].request, "stream/movie/tt0000001");

    assert_eq!(
        s.hits("/gamma/stream/movie/tt0000001.json"),
        0,
        "id prefix not supported"
    );
    assert_eq!(s.hits("/off/stream/movie/tt0000001.json"), 0, "disabled");

    // Series: beta's stream resource is movie-only.
    let series = aggregator()
        .streams(&addons, "series", "tt0000001:1:1")
        .await;
    assert_eq!(s.hits("/beta/stream/series/tt0000001:1:1.json"), 0);
    assert!(series.results.is_empty());
}

#[tokio::test]
async fn ranked_aggregated_streams() {
    let (_s, addons) = setup().await;
    let agg = aggregator().streams(&addons, "movie", "tt0000001").await;
    let flat = agg.flatten_streams();
    assert_eq!(flat.len(), 4);

    let cached: HashSet<String> = ["bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned()].into();
    let ranked = rank_by(flat, |s| &s.stream, &cached, &RankingConfig::default());
    let summary: Vec<_> = ranked
        .iter()
        .map(|r| {
            (
                r.item.addon_id.as_str(),
                r.attrs.cached,
                r.attrs.resolution,
                r.attrs.codec,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("beta", true, Some(Resolution::P1080), Some(VideoCodec::Av1)),
            (
                "alpha",
                false,
                Some(Resolution::P2160),
                Some(VideoCodec::Hevc)
            ),
            (
                "beta",
                false,
                Some(Resolution::P1080),
                Some(VideoCodec::H264)
            ),
            (
                "alpha",
                false,
                Some(Resolution::P720),
                Some(VideoCodec::H264)
            ),
        ]
    );
    assert_eq!(
        ranked[1].attrs.badges(),
        ["4K", "HDR10", "HEVC", "15.0 GB", "DD+", "5.1"]
    );
    assert_eq!(
        ranked[2].attrs.badges(),
        ["1080p", "H.264", "9.8 GB", "AAC", "2.0"]
    );
}

#[tokio::test]
async fn catalogs_meta_and_extras() {
    let (_s, addons) = setup().await;
    let agg = aggregator().catalogs(&addons, "movie", None, &[]).await;
    let pages: Vec<_> = agg
        .results
        .iter()
        .map(|t| {
            (
                t.addon_id.as_str(),
                t.value.catalog_id.as_str(),
                t.value.metas.len(),
            )
        })
        .collect();
    // alpha/search needs `search`, so it is skipped without it.
    assert_eq!(pages, [("alpha", "top", 2), ("beta", "new", 1)]);
    assert_eq!(agg.results[0].value.catalog_name.as_deref(), Some("Top"));
    assert!(agg.errors.is_empty());

    let only = aggregator()
        .catalogs(&addons, "movie", Some("new"), &[])
        .await;
    assert_eq!(only.results.len(), 1);

    let search = aggregator()
        .catalogs(&addons, "movie", None, &[("search", "film")])
        .await;
    let pages: Vec<_> = search
        .results
        .iter()
        .map(|t| (t.addon_id.as_str(), t.value.catalog_id.as_str()))
        .collect();
    assert_eq!(pages, [("alpha", "search")]);

    // beta declares a series catalog but serves nothing: reported, not fatal.
    let series = aggregator().catalogs(&addons, "series", None, &[]).await;
    assert!(series.results.is_empty());
    assert_eq!(series.errors.len(), 1);
    assert_eq!(series.errors[0].request, "catalog/series/new");

    let meta = aggregator().meta(&addons, "movie", "tt0000001").await;
    assert_eq!(meta.results.len(), 1);
    assert_eq!(meta.results[0].value.name, "Example Film");
    assert!(meta.errors.is_empty());
}

#[tokio::test]
async fn subtitles_are_aggregated() {
    let s = MockServer::start().await;
    let addons = vec![addon(
        &s,
        "subs",
        json!({ "types": ["movie"], "resources": ["subtitles"] }),
        true,
    )];
    s.route(
        "/subs/subtitles/movie/tt0000001.json",
        Route::json(fixture("subtitles.json")),
    );
    let agg = aggregator()
        .subtitles(&addons, "movie", "tt0000001", &[])
        .await;
    assert_eq!(agg.results[0].value.len(), 2);
    assert_eq!(agg.results[0].value[1].lang, "nld");
}

#[tokio::test]
async fn cache_respects_max_age() {
    let (s, addons) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let agg = aggregator().with_cache(ResponseCache::new(dir.path(), CachePolicy::default()));

    // alpha streams carry cacheMaxAge 3600; beta streams use the default TTL.
    for _ in 0..3 {
        let r = agg.streams(&addons, "movie", "tt0000001").await;
        assert_eq!(r.results.len(), 2);
    }
    assert_eq!(s.hits("/alpha/stream/movie/tt0000001.json"), 1);
    assert_eq!(s.hits("/beta/stream/movie/tt0000001.json"), 1);
    assert_eq!(
        s.hits("/broken/stream/movie/tt0000001.json"),
        3,
        "errors are not cached"
    );

    // beta's catalog says cacheMaxAge 0: never cached.
    for _ in 0..2 {
        agg.catalogs(&addons, "movie", Some("new"), &[]).await;
    }
    assert_eq!(s.hits("/beta/catalog/movie/new.json"), 2);
}

#[tokio::test]
async fn stale_error_and_stale_revalidate() {
    let s = MockServer::start().await;
    let addons = vec![addon(&s, "a", stream_manifest(&["tt"]), true)];
    let dir = tempfile::tempdir().unwrap();
    let cache = ResponseCache::new(dir.path(), CachePolicy::default());
    let agg = aggregator().with_cache(cache.clone());
    let path = "/a/stream/movie/tt1.json";
    let url = s.url(path);

    // Expired but within staleError, and the add-on is down: serve stale.
    let old = br#"{"streams":[{"url":"https://media.example/old.mp4"}],"cacheMaxAge":10,"staleError":100000}"#;
    cache.store(&url, "stream", old, unix_now() - 1000).unwrap();
    s.route(path, Route::status(503));
    let r = agg.streams(&addons, "movie", "tt1").await;
    assert_eq!(r.results.len(), 1, "{:?}", r.errors);
    assert_eq!(s.hits(path), 1);

    // Add-on back up: the live answer replaces the stale entry.
    s.route(
        path,
        Route::json(r#"{"streams":[],"cacheMaxAge":10,"staleRevalidate":100000}"#),
    );
    let r = agg.streams(&addons, "movie", "tt1").await;
    assert!(r.results[0].value.is_empty());
    assert_eq!(s.hits(path), 2);

    // Within staleRevalidate: served from cache immediately, refreshed in the background.
    cache
        .store(&url, "stream", br#"{"streams":[{"url":"https://media.example/stale.mp4"}],"cacheMaxAge":10,"staleRevalidate":100000}"#, unix_now() - 20)
        .unwrap();
    let r = agg.streams(&addons, "movie", "tt1").await;
    assert_eq!(r.results[0].value.len(), 1, "stale value served");
    for _ in 0..50 {
        if s.hits(path) == 3
            && cache
                .load(&url)
                .is_some_and(|e| e.body["streams"].as_array().unwrap().is_empty())
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("background revalidation did not refresh the cache");
}

/// Live check against Cinemeta (the public metadata add-on). Run with
/// `cargo test -p mp-addons -- --ignored`.
#[tokio::test]
#[ignore = "network"]
async fn live_cinemeta() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = AddonManager::open(dir.path(), reqwest::Client::new()).unwrap();
    m.install(
        "https://v3-cinemeta.strem.io/manifest.json",
        OnDuplicate::Reject,
    )
    .await
    .unwrap();
    let agg = Aggregator::new(reqwest::Client::new());
    let cat = agg.catalogs(m.addons(), "movie", Some("top"), &[]).await;
    assert!(cat.errors.is_empty(), "{:?}", cat.errors);
    assert!(!cat.results[0].value.metas.is_empty());
    let id = cat.results[0].value.metas[0].id.clone();
    let meta = agg.meta(m.addons(), "movie", &id).await;
    assert_eq!(meta.results[0].value.id, id);
}
