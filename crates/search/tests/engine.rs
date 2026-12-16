mod support;

use mp_addons::{InstalledAddon, Manifest};
use mp_search::{Group, SearchEngine, TmdbSearch, search_targets};
use serde_json::json;
use std::time::Duration;
use support::{MockServer, Route};

fn addon(
    server: &MockServer,
    prefix: &str,
    name: &str,
    catalogs: serde_json::Value,
) -> InstalledAddon {
    let manifest: Manifest = serde_json::from_value(json!({
        "id": format!("org.test.{prefix}"),
        "version": "1.0.0",
        "name": name,
        "types": ["movie", "series"],
        "resources": ["catalog"],
        "catalogs": catalogs,
    }))
    .unwrap();
    InstalledAddon {
        transport_url: server.url(&format!("/{prefix}/manifest.json")),
        manifest,
        enabled: true,
    }
}

fn metas(items: &[(&str, &str, &str, &str)]) -> String {
    let metas: Vec<_> = items
        .iter()
        .map(|(id, t, name, year)| json!({"id": id, "type": t, "name": name, "releaseInfo": year, "poster": format!("https://img/{id}.jpg")}))
        .collect();
    json!({ "metas": metas }).to_string()
}

#[test]
fn targets_only_searchable_catalogs() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(MockServer::start());
    let mut a = addon(
        &server,
        "a",
        "A",
        json!([
            {"type": "movie", "id": "top", "extra": [{"name": "search"}, {"name": "skip"}]},
            {"type": "movie", "id": "genres", "extra": [{"name": "genre", "isRequired": true}, {"name": "search"}]},
            {"type": "series", "id": "popular"},
            {"type": "series", "id": "search", "extra": [{"name": "search", "isRequired": true}]},
        ]),
    );
    let targets = search_targets(std::slice::from_ref(&a));
    let ids: Vec<_> = targets
        .iter()
        .map(|t| (t.type_.as_str(), t.catalog_id.as_str()))
        .collect();
    assert_eq!(ids, vec![("movie", "top"), ("series", "search")]);
    a.enabled = false;
    assert!(search_targets(&[a]).is_empty());
}

#[tokio::test]
async fn merges_addons_and_tmdb_progressively_and_caches() {
    let server = MockServer::start().await;
    let cinemeta = addon(
        &server,
        "cm",
        "Cinemeta",
        json!([
            {"type": "movie", "id": "top", "extra": [{"name": "search"}]},
            {"type": "series", "id": "top", "extra": [{"name": "search"}]},
        ]),
    );
    let other = addon(
        &server,
        "ot",
        "Other",
        json!([{"type": "movie", "id": "s", "extra": [{"name": "search", "isRequired": true}]}]),
    );
    let broken = addon(
        &server,
        "br",
        "Broken",
        json!([{"type": "movie", "id": "s", "extra": [{"name": "search"}]}]),
    );
    server.route(
        "/cm/catalog/movie/top/search=the%20matrix.json",
        Route::json(metas(&[
            ("tt0133093", "movie", "The Matrix", "1999"),
            ("tt0234215", "movie", "The Matrix Reloaded", "2003"),
        ])),
    );
    server.route(
        "/cm/catalog/series/top/search=the%20matrix.json",
        Route::json(metas(&[("tt0000001", "series", "The Matrix Show", "2020")])),
    );
    server.route(
        "/ot/catalog/movie/s/search=the%20matrix.json",
        Route::json(metas(&[("tt0133093", "movie", "Matrix", "1999")]))
            .delayed(Duration::from_millis(150)),
    );
    server.route(
        "/br/catalog/movie/s/search=the%20matrix.json",
        Route::status(500),
    );
    server.route(
        "/tmdb/search/multi?query=the+matrix&include_adult=false&language=en-US&page=1&api_key=k",
        Route::json(
            json!({"results": [
                {"media_type": "movie", "id": 603, "title": "The Matrix", "release_date": "1999-03-30"},
                {"media_type": "movie", "id": 9999, "title": "The Matrix Remade", "release_date": "2030-01-01"},
                {"media_type": "person", "id": 6384, "name": "Keanu Reeves"},
            ]})
            .to_string(),
        ),
    );
    server.route(
        "/tmdb/movie/603/external_ids?api_key=k",
        Route::json(r#"{"imdb_id":"tt0133093"}"#),
    );
    server.route(
        "/tmdb/movie/9999/external_ids?api_key=k",
        Route::json(r#"{"imdb_id":null}"#),
    );

    let http = reqwest::Client::new();
    let mut engine = SearchEngine::new(http.clone());
    engine.set_tmdb(Some(
        TmdbSearch::new(http, "k").with_base(server.url("/tmdb")),
    ));
    let addons = vec![cinemeta, other, broken];

    let mut updates = Vec::new();
    let res = engine
        .search(&addons, "  the   matrix ", |r| {
            updates.push((r.pending, r.hits.len()))
        })
        .await
        .unwrap();
    assert_eq!(res.sources, 5);
    assert!(res.is_complete());
    assert_eq!(updates.first(), Some(&(5, 0)));
    assert_eq!(updates.len(), 6, "one update per source plus the start");
    assert_eq!(res.errors.len(), 1);
    assert!(res.errors[0].starts_with("Broken: "), "{:?}", res.errors);

    let ids: Vec<_> = res.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids[0], "tt0133093");
    assert_eq!(ids.len(), 4, "{ids:?}");
    assert!(ids.contains(&"tmdb:9999"));
    let matrix = &res.hits[0];
    assert_eq!(matrix.name, "The Matrix");
    assert_eq!(matrix.sources.len(), 3);

    let groups = res.groups();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].0, Group::Movies);
    assert_eq!(groups[0].1.len(), 3);
    assert_eq!(groups[1].0, Group::Series);

    // Same query, different spelling: served from memory.
    let hits_before = server.hits("/cm/catalog/movie/top/search=the%20matrix.json");
    let again = engine.search(&addons, "The Matrix", |_| {}).await.unwrap();
    assert!(again.cached);
    assert_eq!(again.hits, res.hits);
    assert_eq!(
        server.hits("/cm/catalog/movie/top/search=the%20matrix.json"),
        hits_before
    );

    assert!(engine.search(&addons, "a", |_| {}).await.is_none());
}

#[tokio::test]
async fn nothing_to_search() {
    let engine = SearchEngine::new(reqwest::Client::new());
    let res = engine.search(&[], "dune", |_| {}).await.unwrap();
    assert!(res.no_sources());
    assert!(res.hits.is_empty());
}
