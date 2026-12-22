//! The built-in Nitebox catalog: a Stremio-compatible add-on (catalogs and
//! meta, never streams) built from TMDB, so the app's Home rows and title
//! pages work without Cinemeta and without each user's own TMDB key.
//!
//! - `GET /tmdb/manifest.json`
//! - `GET /tmdb/catalog/{movie|series}/{trending|popular|top|search}[/{extra}].json`
//!   (`extra`: `genre=…&skip=…&search=…`)
//! - `GET /tmdb/catalog/movie/collections[/skip=…].json`: film series
//!   ("James Bond", "Harry Potter"…) as cards with ids `nbcol:<label>`
//! - `GET /tmdb/catalog/movie/collection/genre=<label>.json`: one series'
//!   films in release order
//! - `GET /tmdb/catalog/{movie|series}/person/genre=<tmdb person id>.json`:
//!   a person's films or series (cast buttons on title pages)
//! - `GET /tmdb/catalog/movie/foryou/genre=<tt…,tt…>.json`: "For you",
//!   films and series like the given titles (what the user watched, most
//!   recent first), from TMDB recommendations; the cards mix both types
//! - `GET /tmdb/meta/{movie|series}/{tt…}.json` (series include every episode)
//! - `/tmdb/kids/…`: the same for kids profiles, family titles only (US
//!   rating up to PG for films in Family / Animation; Kids genre series)
//!
//! Ids are IMDb ids (`tt…`), like Cinemeta, so stream add-ons keep working;
//! titles TMDB has no IMDb id for are left out.
//!
//! One app key from the environment (`TMDB_API_KEY`: a v3 API key or a v4
//! read access token). Every TMDB answer is cached in Postgres
//! (`tmdb_cache`), and stale answers are served when TMDB is down, so one
//! key serves every user. Without a key the endpoints answer 503 and the
//! app falls back to Cinemeta.
//!
//! This product uses the TMDB API but is not endorsed or certified by TMDB.

use std::time::Duration;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::StreamExt;
use serde_json::{Value, json};

use crate::AppState;

const API: &str = "https://api.themoviedb.org/3";
const IMG: &str = "https://image.tmdb.org/t/p";
const LANGUAGE: &str = "en-US";
/// Titles per catalog page (one TMDB page).
const PAGE: usize = 20;

pub(crate) const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// Lists change during the day.
const LIST_TTL: i64 = 6 * HOUR;
pub(crate) const DETAILS_TTL: i64 = DAY;
/// TMDB id <-> IMDb id rarely changes.
pub(crate) const IDS_TTL: i64 = 30 * DAY;
/// Rows older than this are deleted by [`cleanup`].
const KEEP: i64 = 60 * DAY;

pub struct Tmdb {
    pub(crate) http: reqwest::Client,
    key: Option<String>,
}

impl Tmdb {
    pub fn from_env() -> Self {
        let key = std::env::var("TMDB_API_KEY")
            .ok()
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty());
        if key.is_none() {
            tracing::warn!("TMDB_API_KEY is not set: the Nitebox catalog is off");
        }
        let http = reqwest::Client::builder()
            .user_agent(concat!("nitebox-sync/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_default();
        Self { http, key }
    }

    /// Whether the catalog is on (a TMDB key is set).
    pub fn enabled(&self) -> bool {
        self.key.is_some()
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/tmdb/manifest.json", get(manifest))
        .route("/tmdb/catalog/{type}/{file}", get(catalog))
        .route("/tmdb/catalog/{type}/{id}/{extra}", get(catalog_extra))
        .route("/tmdb/meta/{type}/{file}", get(meta))
        // Kids profiles: family titles only (same meta).
        .route("/tmdb/kids/manifest.json", get(kids_manifest))
        .route("/tmdb/kids/catalog/{type}/{file}", get(kids_catalog))
        .route(
            "/tmdb/kids/catalog/{type}/{id}/{extra}",
            get(kids_catalog_extra),
        )
        .route("/tmdb/kids/meta/{type}/{file}", get(meta))
}

/// Delete cache rows nobody asked for in a long time.
pub async fn cleanup(db: &sqlx::PgPool, now: i64) {
    let _ = sqlx::query("DELETE FROM tmdb_cache WHERE fetched_at < $1")
        .bind(now - KEEP)
        .execute(db)
        .await;
}

// ---------- errors ----------

#[derive(Debug)]
pub(crate) enum Error {
    NoKey,
    NotFound,
    BadRequest,
    Upstream,
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, msg) = match self {
            Error::NoKey => (StatusCode::SERVICE_UNAVAILABLE, "catalog_off"),
            Error::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            Error::BadRequest => (StatusCode::BAD_REQUEST, "bad_request"),
            Error::Upstream => (StatusCode::BAD_GATEWAY, "tmdb_unavailable"),
        };
        with_headers(
            (status, axum::Json(json!({ "error": msg }))).into_response(),
            60,
        )
    }
}

pub(crate) type Result<T> = std::result::Result<T, Error>;

fn with_headers(mut r: Response, max_age: i64) -> Response {
    let h = r.headers_mut();
    h.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("public, max-age={max_age}")) {
        h.insert(header::CACHE_CONTROL, v);
    }
    r
}

fn json_response(body: Value, max_age: i64) -> Response {
    with_headers(axum::Json(body).into_response(), max_age)
}

// ---------- cached TMDB requests ----------

pub(crate) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub(crate) async fn cache_get(db: &sqlx::PgPool, key: &str) -> Option<(Value, i64)> {
    let row: Option<(String, i64)> =
        sqlx::query_as("SELECT body, fetched_at FROM tmdb_cache WHERE key = $1")
            .bind(key)
            .fetch_optional(db)
            .await
            .map_err(|e| tracing::warn!("tmdb cache: {e}"))
            .ok()
            .flatten();
    let (body, at) = row?;
    serde_json::from_str(&body).ok().map(|v| (v, at))
}

pub(crate) async fn cache_put(db: &sqlx::PgPool, key: &str, body: &Value) {
    let r = sqlx::query(
        "INSERT INTO tmdb_cache (key, body, fetched_at) VALUES ($1, $2, $3)
         ON CONFLICT (key) DO UPDATE SET body = EXCLUDED.body, fetched_at = EXCLUDED.fetched_at",
    )
    .bind(key)
    .bind(body.to_string())
    .bind(now())
    .execute(db)
    .await;
    if let Err(e) = r {
        tracing::warn!("tmdb cache: {e}");
    }
}

/// `GET {API}{path}?{params}`, cached for `ttl` seconds; a stale answer is
/// used when TMDB fails.
pub(crate) async fn tmdb(
    s: &AppState,
    path: &str,
    params: &[(&str, &str)],
    ttl: i64,
) -> Result<Value> {
    let Some(key) = s.tmdb.key.as_deref() else {
        return Err(Error::NoKey);
    };
    let mut sorted: Vec<(&str, &str)> = params.to_vec();
    sorted.sort();
    let cache_key = format!(
        "api:{path}?{}",
        sorted
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&")
    );
    let cached = cache_get(&s.db, &cache_key).await;
    if let Some((v, at)) = &cached
        && now() - at < ttl
    {
        return Ok(v.clone());
    }

    // A v4 read access token is a JWT; anything else is a v3 key.
    let bearer = key.starts_with("eyJ");
    let mut q: Vec<(&str, &str)> = sorted.clone();
    if !bearer {
        q.push(("api_key", key));
    }
    let url = reqwest::Url::parse_with_params(&format!("{API}{path}"), &q)
        .map_err(|_| Error::BadRequest)?;
    let mut req = s.tmdb.http.get(url);
    if bearer {
        req = req.bearer_auth(key);
    }
    let fetched = match req.send().await {
        Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => return Err(Error::NotFound),
        Ok(r) if r.status().is_success() => r.json::<Value>().await.ok(),
        Ok(r) => {
            tracing::warn!(status = %r.status(), path, "tmdb");
            None
        }
        Err(e) => {
            tracing::warn!(path, "tmdb: {e}");
            None
        }
    };
    match (fetched, cached) {
        (Some(v), _) => {
            cache_put(&s.db, &cache_key, &v).await;
            Ok(v)
        }
        (None, Some((v, _))) => Ok(v),
        (None, None) => Err(Error::Upstream),
    }
}

/// A finished answer of ours, cached so a page is one database read.
async fn cached_output<F>(s: &AppState, key: &str, ttl: i64, build: F) -> Result<Value>
where
    F: std::future::Future<Output = Result<Value>>,
{
    let key = format!("out:{key}");
    let cached = cache_get(&s.db, &key).await;
    if let Some((v, at)) = &cached
        && now() - at < ttl
    {
        return Ok(v.clone());
    }
    match build.await {
        Ok(v) => {
            cache_put(&s.db, &key, &v).await;
            Ok(v)
        }
        Err(Error::Upstream) if cached.is_some() => Ok(cached.map(|c| c.0).unwrap_or_default()),
        Err(e) => Err(e),
    }
}

// ---------- types, genres ----------

/// Stremio type -> TMDB media type.
pub(crate) fn media(type_: &str) -> Result<&'static str> {
    match type_ {
        "movie" => Ok("movie"),
        "series" => Ok("tv"),
        _ => Err(Error::NotFound),
    }
}

const MOVIE_GENRES: &[(u32, &str)] = &[
    (28, "Action"),
    (12, "Adventure"),
    (16, "Animation"),
    (35, "Comedy"),
    (80, "Crime"),
    (99, "Documentary"),
    (18, "Drama"),
    (10751, "Family"),
    (14, "Fantasy"),
    (36, "History"),
    (27, "Horror"),
    (10402, "Music"),
    (9648, "Mystery"),
    (10749, "Romance"),
    (878, "Science Fiction"),
    (53, "Thriller"),
    (10752, "War"),
    (37, "Western"),
];

const TV_GENRES: &[(u32, &str)] = &[
    (10759, "Action & Adventure"),
    (16, "Animation"),
    (35, "Comedy"),
    (80, "Crime"),
    (99, "Documentary"),
    (18, "Drama"),
    (10751, "Family"),
    (10762, "Kids"),
    (9648, "Mystery"),
    (10764, "Reality"),
    (10765, "Sci-Fi & Fantasy"),
    (10768, "War & Politics"),
    (37, "Western"),
];

/// News and talk shows crowd the series lists.
const TV_EXCLUDED: &str = "10763,10767";

fn genres_for(m: &str) -> &'static [(u32, &'static str)] {
    if m == "tv" { TV_GENRES } else { MOVIE_GENRES }
}

fn genre_name(m: &str, id: u64) -> Option<&'static str> {
    genres_for(m)
        .iter()
        .chain(MOVIE_GENRES)
        .find(|(g, _)| u64::from(*g) == id)
        .map(|(_, n)| *n)
}

// ---------- manifest ----------

async fn manifest(State(s): State<AppState>) -> Response {
    build_manifest(&s, false)
}

async fn kids_manifest(State(s): State<AppState>) -> Response {
    build_manifest(&s, true)
}

fn build_manifest(s: &AppState, kids: bool) -> Response {
    if s.tmdb.key.is_none() {
        return Error::NoKey.into_response();
    }
    let mut catalogs = Vec::new();
    for (type_, m) in [("movie", "movie"), ("series", "tv")] {
        let genres: Vec<&str> = genres_for(m).iter().map(|(_, n)| *n).collect();
        let browse = |id: &str, name: &str, genre: bool| {
            let mut extra = vec![json!({ "name": "skip" })];
            if genre {
                extra.insert(0, json!({ "name": "genre", "options": genres }));
            }
            json!({ "type": type_, "id": id, "name": name, "extra": extra })
        };
        catalogs.push(browse("trending", "Trending", false));
        catalogs.push(browse("popular", "Popular", true));
        catalogs.push(browse("top", "Top rated", true));
        if m == "movie" {
            let names: Vec<&str> = COLLECTIONS
                .iter()
                .map(|(n, _)| *n)
                .filter(|n| !kids || KIDS_COLLECTIONS.contains(n))
                .collect();
            catalogs.push(json!({
                "type": "movie", "id": "collections", "name": "Collections",
                "extra": [{ "name": "skip" }],
            }));
            catalogs.push(json!({
                "type": "movie", "id": "collection", "name": "Collection",
                "extra": [{ "name": "genre", "options": names, "isRequired": true }],
            }));
        }
        catalogs.push(json!({
            "type": type_, "id": "search", "name": "Search",
            "extra": [{ "name": "search", "isRequired": true }],
        }));
    }
    json_response(
        json!({
            "id": "app.nitebox.catalog",
            "version": env!("CARGO_PKG_VERSION"),
            "name": "Nitebox",
            "description": "Movies and series from TMDB. This product uses the TMDB API but is not endorsed or certified by TMDB.",
            "types": ["movie", "series"],
            "resources": ["catalog", { "name": "meta", "types": ["movie", "series"], "idPrefixes": ["tt"] }],
            "idPrefixes": ["tt"],
            "catalogs": catalogs,
        }),
        DAY,
    )
}

// ---------- catalogs ----------

/// `genre=Action&skip=20` (already without `.json`), percent-decoded.
fn parse_extra(extra: &str) -> Vec<(String, String)> {
    extra
        .split('&')
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            Some((decode(k), decode(v)))
        })
        .collect()
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = |c: u8| (c as char).to_digit(16);
                match (hex(b[i + 1]), hex(b[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 3;
                        continue;
                    }
                    _ => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn catalog(
    State(s): State<AppState>,
    Path((type_, file)): Path<(String, String)>,
) -> Response {
    let Some(id) = file.strip_suffix(".json") else {
        return Error::NotFound.into_response();
    };
    respond(build_catalog(&s, &type_, id, &[], false).await, LIST_TTL)
}

async fn kids_catalog(
    State(s): State<AppState>,
    Path((type_, file)): Path<(String, String)>,
) -> Response {
    let Some(id) = file.strip_suffix(".json") else {
        return Error::NotFound.into_response();
    };
    respond(build_catalog(&s, &type_, id, &[], true).await, LIST_TTL)
}

async fn kids_catalog_extra(
    State(s): State<AppState>,
    Path((type_, id, extra)): Path<(String, String, String)>,
) -> Response {
    let Some(extra) = extra.strip_suffix(".json") else {
        return Error::NotFound.into_response();
    };
    respond(
        build_catalog(&s, &type_, &id, &parse_extra(extra), true).await,
        LIST_TTL,
    )
}

async fn catalog_extra(
    State(s): State<AppState>,
    Path((type_, id, extra)): Path<(String, String, String)>,
) -> Response {
    let Some(extra) = extra.strip_suffix(".json") else {
        return Error::NotFound.into_response();
    };
    respond(
        build_catalog(&s, &type_, &id, &parse_extra(extra), false).await,
        LIST_TTL,
    )
}

pub(crate) fn respond(r: Result<Value>, max_age: i64) -> Response {
    match r {
        Ok(mut v) => {
            v["cacheMaxAge"] = json!(max_age);
            json_response(v, max_age)
        }
        Err(e) => e.into_response(),
    }
}

async fn build_catalog(
    s: &AppState,
    type_: &str,
    id: &str,
    extra: &[(String, String)],
    kids: bool,
) -> Result<Value> {
    let m = media(type_)?;
    let get = |k: &str| {
        extra
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let skip: usize = get("skip").and_then(|v| v.parse().ok()).unwrap_or(0);
    let page = (skip / PAGE + 1).min(500).to_string();
    if m == "movie" && id == "collections" {
        return if skip > 0 {
            Ok(json!({ "metas": [] }))
        } else {
            build_collections(s, kids).await
        };
    }
    if m == "movie" && id == "collection" {
        let label = get("genre").ok_or(Error::BadRequest)?;
        if kids
            && !KIDS_COLLECTIONS
                .iter()
                .any(|k| k.eq_ignore_ascii_case(&label))
        {
            return Err(Error::NotFound);
        }
        return if skip > 0 {
            Ok(json!({ "metas": [] }))
        } else {
            build_collection(s, &label).await
        };
    }
    if id == "foryou" {
        let seeds = get("genre").ok_or(Error::BadRequest)?;
        return if skip > 0 {
            Ok(json!({ "metas": [] }))
        } else {
            build_for_you(s, &seeds, kids).await
        };
    }
    if id == "person" {
        // The genre is the TMDB person id (cast buttons on title pages).
        let person: u64 = get("genre")
            .and_then(|g| g.parse().ok())
            .ok_or(Error::BadRequest)?;
        return if skip > 0 {
            Ok(json!({ "metas": [] }))
        } else {
            build_person(s, m, type_, person, kids).await
        };
    }
    let genre = match get("genre") {
        Some(g) => Some(
            genres_for(m)
                .iter()
                .find(|(_, n)| n.eq_ignore_ascii_case(&g))
                .map(|(i, _)| i.to_string())
                .ok_or(Error::NotFound)?,
        ),
        None => None,
    };
    let search = get("search");
    let key = format!(
        "catalog{}:{m}:{id}:{}:{}:{page}",
        if kids { "-kids" } else { "" },
        genre.as_deref().unwrap_or(""),
        search.as_deref().unwrap_or("").to_lowercase()
    );
    cached_output(s, &key, LIST_TTL, async {
        let path;
        let mut params: Vec<(&str, &str)> = vec![("language", LANGUAGE), ("page", &page)];
        let kids_genres;
        match id {
            "trending" | "popular" | "top" if kids => {
                path = format!("/discover/{m}");
                params.push(("include_adult", "false"));
                params.push((
                    "sort_by",
                    if id == "top" {
                        "vote_average.desc"
                    } else {
                        "popularity.desc"
                    },
                ));
                params.push(("vote_count.gte", if id == "top" { "200" } else { "20" }));
                kids_genres = match (&genre, m) {
                    // TV's Family genre includes soaps and game shows: Kids only.
                    (Some(g), "tv") if g == "10762" => g.clone(),
                    (Some(g), "tv") => format!("{g},10762"),
                    (Some(g), _) => g.clone(),
                    (None, "tv") => "10762".to_owned(),
                    (None, _) => "10751|16".to_owned(),
                };
                params.push(("with_genres", &kids_genres));
                if m == "movie" {
                    params.push(("certification_country", "US"));
                    params.push(("certification.lte", "PG"));
                } else {
                    params.push(("without_genres", TV_EXCLUDED));
                }
            }
            "trending" => path = format!("/trending/{m}/week"),
            "popular" | "top" => {
                path = format!("/discover/{m}");
                params.push(("include_adult", "false"));
                if id == "popular" {
                    params.push(("sort_by", "popularity.desc"));
                    params.push(("vote_count.gte", if m == "tv" { "20" } else { "50" }));
                } else {
                    params.push(("sort_by", "vote_average.desc"));
                    params.push(("vote_count.gte", if m == "tv" { "300" } else { "1000" }));
                }
                if m == "tv" {
                    params.push(("without_genres", TV_EXCLUDED));
                }
                if let Some(g) = &genre {
                    params.push(("with_genres", g));
                }
            }
            "search" => {
                let Some(q) = &search else {
                    return Err(Error::BadRequest);
                };
                path = format!("/search/{m}");
                params.push(("query", q));
                params.push(("include_adult", "false"));
            }
            _ => return Err(Error::NotFound),
        }
        let list = tmdb(s, &path, &params, LIST_TTL).await?;
        let mut results = list["results"].as_array().cloned().unwrap_or_default();
        if kids {
            results.retain(|r| kids_title(m, r));
        }
        let metas: Vec<Value> = futures_util::stream::iter(results)
            .map(|r| preview(s, m, type_, r))
            .buffered(8)
            .filter_map(|p| async move { p })
            .collect()
            .await;
        Ok(json!({ "metas": metas }))
    })
    .await
}

// ---------- people ----------

/// A person's films or series (cast and directing), most popular first.
async fn build_person(
    s: &AppState,
    m: &str,
    type_: &str,
    person: u64,
    kids: bool,
) -> Result<Value> {
    let key = format!("person{}:v1:{m}:{person}", if kids { "-kids" } else { "" });
    cached_output(s, &key, DETAILS_TTL, async {
        let credits = tmdb(
            s,
            &format!("/person/{person}/{m}_credits"),
            &[("language", LANGUAGE)],
            DETAILS_TTL,
        )
        .await?;
        let mut seen = std::collections::HashSet::new();
        let mut results: Vec<Value> = credits["cast"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(
                credits["crew"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|c| matches!(c["job"].as_str(), Some("Director" | "Creator"))),
            )
            .filter(|r| {
                r["adult"].as_bool() != Some(true)
                    && r["poster_path"].as_str().is_some()
                    // Talk shows and award shows list nearly everyone.
                    && !(m == "tv"
                        && r["genre_ids"].as_array().is_some_and(|g| {
                            g.iter().any(|x| matches!(x.as_u64(), Some(10767 | 10763 | 10764)))
                        }))
            })
            .filter(|r| r["id"].as_u64().is_some_and(|id| seen.insert(id)))
            .cloned()
            .collect();
        if kids {
            results.retain(|r| kids_title(m, r));
        }
        results.sort_by(|a, b| {
            let p = |r: &Value| r["popularity"].as_f64().unwrap_or(0.0);
            p(b).total_cmp(&p(a))
        });
        results.truncate(60);
        let metas: Vec<Value> = futures_util::stream::iter(results)
            .map(|r| preview(s, m, type_, r))
            .buffered(8)
            .filter_map(|p| async move { p })
            .collect()
            .await;
        Ok(json!({ "metas": metas }))
    })
    .await
}

// ---------- for you ----------

/// Most titles "For you" starts from.
const MAX_SEEDS: usize = 8;
/// Cards in a "For you" row.
const FOR_YOU_LEN: usize = 40;

/// The seeds from `tt1,tt2,…`: IMDb ids only, no repeats, at most
/// [`MAX_SEEDS`], in the order given (most recent first).
fn for_you_seeds(list: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in list.split(',').map(str::trim) {
        let ok = id.len() > 2
            && id.len() <= 12
            && id.starts_with("tt")
            && id[2..].chars().all(|c| c.is_ascii_digit());
        if ok && !out.iter().any(|o| o == id) {
            out.push(id.to_owned());
        }
        if out.len() == MAX_SEEDS {
            break;
        }
    }
    out
}

/// A seed's TMDB media type and id, from its IMDb id.
async fn find_imdb(s: &AppState, imdb: &str) -> Option<(&'static str, u64)> {
    let v = tmdb(
        s,
        &format!("/find/{imdb}"),
        &[("external_source", "imdb_id")],
        IDS_TTL,
    )
    .await
    .ok()?;
    for (key, m) in [("movie_results", "movie"), ("tv_results", "tv")] {
        if let Some(id) = v[key][0]["id"].as_u64() {
            return Some((m, id));
        }
    }
    None
}

/// A film's US rating is G or PG (kids profiles).
async fn kids_rated(s: &AppState, tmdb_id: u64) -> bool {
    let Ok(v) = tmdb(s, &format!("/movie/{tmdb_id}/release_dates"), &[], IDS_TTL).await else {
        return false;
    };
    v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["iso_3166_1"] == "US")
        .flat_map(|r| r["release_dates"].as_array().into_iter().flatten())
        .filter_map(|d| d["certification"].as_str().filter(|c| !c.is_empty()))
        .any(|c| matches!(c, "G" | "PG"))
}

/// Films and series like the seeds: each seed's TMDB recommendations
/// (similar titles when it has none), scored by how many seeds lead to a
/// title, how high it is in their lists and how recent the seed is.
async fn build_for_you(s: &AppState, list: &str, kids: bool) -> Result<Value> {
    let seeds = for_you_seeds(list);
    if seeds.is_empty() {
        return Err(Error::BadRequest);
    }
    let key = format!(
        "foryou{}:v2:{}",
        if kids { "-kids" } else { "" },
        seeds.join(",")
    );
    cached_output(s, &key, DETAILS_TTL, async {
        let found: Vec<(&'static str, u64)> =
            futures_util::future::join_all(seeds.iter().map(|imdb| find_imdb(s, imdb)))
                .await
                .into_iter()
                .flatten()
                .collect();
        if found.is_empty() {
            return Ok(json!({ "metas": [] }));
        }
        let lists: Vec<(usize, &'static str, Vec<Value>)> =
            futures_util::future::join_all(found.iter().copied().enumerate().map(
                |(i, (m, id))| async move {
                    let mut results = Vec::new();
                    for what in ["recommendations", "similar"] {
                        if let Ok(v) = tmdb(
                            s,
                            &format!("/{m}/{id}/{what}"),
                            &[("language", LANGUAGE), ("page", "1")],
                            DETAILS_TTL,
                        )
                        .await
                        {
                            results = v["results"].as_array().cloned().unwrap_or_default();
                        }
                        if !results.is_empty() {
                            break;
                        }
                    }
                    (i, m, results)
                },
            ))
            .await;

        let today = today();
        // (media, tmdb id) -> (score, result)
        let mut scored: Vec<((&'static str, u64), f64, Value)> = Vec::new();
        for (i, seed_m, results) in lists {
            let weight = 1.0 / (1.0 + 0.35 * i as f64);
            for (pos, r) in results.into_iter().enumerate() {
                let m = match r["media_type"].as_str() {
                    Some("tv") => "tv",
                    Some("movie") => "movie",
                    _ => seed_m,
                };
                let Some(id) = r["id"].as_u64() else { continue };
                if found.contains(&(m, id))
                    || r["adult"].as_bool() == Some(true)
                    || r["poster_path"].as_str().is_none()
                    || r["vote_count"].as_u64().unwrap_or(0) < 10
                    // Not out yet: nothing to watch.
                    || first_date(m, &r).as_str().is_none_or(|d| d > today.as_str())
                    || (kids && !kids_title(m, &r))
                    // Talk, news and reality shows are poor picks.
                    || (m == "tv"
                        && r["genre_ids"].as_array().is_some_and(|g| {
                            g.iter().any(|x| matches!(x.as_u64(), Some(10767 | 10763 | 10764)))
                        }))
                {
                    continue;
                }
                let points = weight * (1.0 - pos as f64 / 25.0).max(0.2);
                match scored.iter_mut().find(|(k, ..)| *k == (m, id)) {
                    Some(e) => e.1 += points,
                    None => scored.push(((m, id), points, r)),
                }
            }
        }
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        scored.truncate(FOR_YOU_LEN + 10);
        let mut metas: Vec<Value> = Vec::new();
        for chunk in scored.chunks(8) {
            let previews = futures_util::future::join_all(chunk.iter().map(
                |&((m, id), _, ref r)| async move {
                    if kids && m == "movie" && !kids_rated(s, id).await {
                        return None;
                    }
                    let type_ = if m == "tv" { "series" } else { "movie" };
                    preview(s, m, type_, r.clone()).await
                },
            ))
            .await;
            metas.extend(previews.into_iter().flatten());
            if metas.len() >= FOR_YOU_LEN {
                break;
            }
        }
        metas.truncate(FOR_YOU_LEN);
        Ok(json!({ "metas": metas }))
    })
    .await
}

// ---------- collections ----------

/// Film series offered as collections: label (also the `genre` option and
/// the card id `nbcol:<label>`), TMDB collection search. Keep the labels
/// in step with COLLECTIONS in the app's builtin.rs.
/// Collections a kids profile sees.
const KIDS_COLLECTIONS: &[&str] = &[
    "Toy Story",
    "Shrek",
    "How to Train Your Dragon",
    "Despicable Me",
    "Kung Fu Panda",
];

/// A family title (search results): films in the Family or Animation
/// genre, series in Kids (TV's Family genre includes soaps and game shows),
/// and never adult.
fn kids_title(m: &str, r: &Value) -> bool {
    let family: &[u64] = if m == "tv" { &[10762] } else { &[10751, 16] };
    r["adult"].as_bool() != Some(true)
        && r["genre_ids"].as_array().is_some_and(|g| {
            g.iter()
                .any(|x| x.as_u64().is_some_and(|i| family.contains(&i)))
        })
}

pub const COLLECTIONS: &[(&str, &str)] = &[
    ("James Bond", "James Bond Collection"),
    ("Harry Potter", "Harry Potter Collection"),
    ("The Lord of the Rings", "The Lord of the Rings Collection"),
    ("The Hobbit", "The Hobbit Collection"),
    ("Star Wars", "Star Wars Collection"),
    ("The Avengers", "The Avengers Collection"),
    ("Iron Man", "Iron Man Collection"),
    ("Captain America", "Captain America Collection"),
    ("Thor", "Thor Collection"),
    (
        "Guardians of the Galaxy",
        "Guardians of the Galaxy Collection",
    ),
    ("Spider-Man (MCU)", "Spider-Man (Avengers) Collection"),
    ("X-Men", "X-Men Collection"),
    ("The Dark Knight", "The Dark Knight Collection"),
    ("Jurassic Park", "Jurassic Park Collection"),
    ("Mission: Impossible", "Mission: Impossible Collection"),
    ("Fast & Furious", "The Fast and the Furious Collection"),
    ("John Wick", "John Wick Collection"),
    ("The Matrix", "The Matrix Collection"),
    ("Indiana Jones", "Indiana Jones Collection"),
    ("Back to the Future", "Back to the Future Collection"),
    (
        "Pirates of the Caribbean",
        "Pirates of the Caribbean Collection",
    ),
    ("The Bourne films", "The Bourne Collection"),
    ("The Hunger Games", "The Hunger Games Collection"),
    ("Alien", "Alien Collection"),
    ("Terminator", "The Terminator Collection"),
    ("Rocky", "Rocky Collection"),
    ("Creed", "Creed Collection"),
    ("Die Hard", "Die Hard Collection"),
    ("The Godfather", "The Godfather Collection"),
    ("Toy Story", "Toy Story Collection"),
    ("Shrek", "Shrek Collection"),
    (
        "How to Train Your Dragon",
        "How to Train Your Dragon Collection",
    ),
    ("Despicable Me", "Despicable Me Collection"),
    ("Kung Fu Panda", "Kung Fu Panda Collection"),
    ("Mad Max", "Mad Max Collection"),
    (
        "Planet of the Apes",
        "Planet of the Apes (Reboot) Collection",
    ),
    ("Ocean's", "Ocean's Collection"),
    ("Men in Black", "Men in Black Collection"),
    ("The Conjuring", "The Conjuring Collection"),
    ("Dune", "Dune Collection"),
];

/// The TMDB collection for a label, with its details.
async fn collection(s: &AppState, label: &str) -> Result<Value> {
    let query = COLLECTIONS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(label))
        .map(|(_, q)| *q)
        .ok_or(Error::NotFound)?;
    let found = tmdb(
        s,
        "/search/collection",
        &[("query", query), ("language", LANGUAGE)],
        IDS_TTL,
    )
    .await?;
    let results = found["results"].as_array().cloned().unwrap_or_default();
    // Prefer an exact name match, else TMDB's best match.
    let id = results
        .iter()
        .find(|r| {
            r["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(query))
        })
        .or(results.first())
        .and_then(|r| r["id"].as_u64())
        .ok_or(Error::NotFound)?;
    tmdb(
        s,
        &format!("/collection/{id}"),
        &[("language", LANGUAGE)],
        DETAILS_TTL,
    )
    .await
}

/// The films of a collection that are out, oldest first (watch order).
fn released_parts(c: &Value) -> Vec<Value> {
    let today = today();
    let mut parts: Vec<Value> = c["parts"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| {
            p["release_date"]
                .as_str()
                .is_some_and(|d| d.len() >= 10 && d[..10] <= *today)
        })
        .collect();
    parts.sort_by(|a, b| {
        a["release_date"]
            .as_str()
            .unwrap_or_default()
            .cmp(b["release_date"].as_str().unwrap_or_default())
    });
    parts
}

/// Today as `YYYY-MM-DD` (UTC).
fn today() -> String {
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = now().div_euclid(DAY) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Every collection as a card. Cards open the `collection` catalog.
async fn build_collections(s: &AppState, kids: bool) -> Result<Value> {
    let key = if kids {
        "collections-kids:v1"
    } else {
        "collections:v1"
    };
    cached_output(s, key, DETAILS_TTL, async {
        let mut futs = Vec::new();
        for (label, _) in COLLECTIONS {
            if kids && !KIDS_COLLECTIONS.contains(label) {
                continue;
            }
            futs.push(collection_card(s, label));
        }
        let cards: Vec<Value> = futures_util::future::join_all(futs)
            .await
            .into_iter()
            .flatten()
            .collect();
        if cards.is_empty() {
            return Err(Error::Upstream);
        }
        Ok(json!({ "metas": cards }))
    })
    .await
}

/// A collection as a card (needs at least two films out).
async fn collection_card(s: &AppState, label: &'static str) -> Option<Value> {
    let c = collection(s, label).await.ok()?;
    let n = released_parts(&c).len();
    if n < 2 {
        return None;
    }
    Some(json!({
        "id": format!("nbcol:{label}"),
        "type": "movie",
        "name": label,
        "poster": image(&c["poster_path"], "w342"),
        "posterShape": "poster",
        "background": image(&c["backdrop_path"], "w1280"),
        "description": c["overview"].as_str().filter(|o| !o.is_empty()),
        "releaseInfo": format!("{n} films"),
    }))
}

/// One collection's films in watch order.
async fn build_collection(s: &AppState, label: &str) -> Result<Value> {
    let key = format!("collection:v1:{}", label.to_lowercase());
    cached_output(s, &key, DETAILS_TTL, async {
        let c = collection(s, label).await?;
        let metas: Vec<Value> = futures_util::stream::iter(released_parts(&c))
            .map(|p| preview(s, "movie", "movie", p))
            .buffered(8)
            .filter_map(|p| async move { p })
            .collect()
            .await;
        Ok(json!({ "metas": metas }))
    })
    .await
}

/// The IMDb id of a TMDB title.
async fn imdb_id(s: &AppState, m: &str, tmdb_id: u64) -> Option<String> {
    let v = tmdb(s, &format!("/{m}/{tmdb_id}/external_ids"), &[], IDS_TTL)
        .await
        .ok()?;
    v["imdb_id"]
        .as_str()
        .filter(|i| i.starts_with("tt"))
        .map(str::to_owned)
}

fn image(path: &Value, size: &str) -> Option<String> {
    path.as_str()
        .filter(|p| p.starts_with('/'))
        .map(|p| format!("{IMG}/{size}{p}"))
}

fn year(date: &Value) -> Option<String> {
    date.as_str()
        .and_then(|d| d.get(..4))
        .filter(|y| y.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_owned)
}

fn title(m: &str, r: &Value) -> String {
    let k = if m == "tv" { "name" } else { "title" };
    r[k].as_str().unwrap_or_default().to_owned()
}

fn first_date(m: &str, r: &Value) -> Value {
    r[if m == "tv" {
        "first_air_date"
    } else {
        "release_date"
    }]
    .clone()
}

async fn preview(s: &AppState, m: &str, type_: &str, r: Value) -> Option<Value> {
    let tmdb_id = r["id"].as_u64()?;
    let name = title(m, &r);
    if name.is_empty() {
        return None;
    }
    let id = imdb_id(s, m, tmdb_id).await?;
    let genres: Vec<&str> = r["genre_ids"]
        .as_array()
        .map(|g| {
            g.iter()
                .filter_map(|x| x.as_u64().and_then(|i| genre_name(m, i)))
                .collect()
        })
        .unwrap_or_default();
    Some(json!({
        "id": id,
        "type": type_,
        "name": name,
        "poster": image(&r["poster_path"], "w342"),
        "posterShape": "poster",
        "background": image(&r["backdrop_path"], "w1280"),
        "description": r["overview"].as_str().filter(|o| !o.is_empty()),
        "releaseInfo": year(&first_date(m, &r)),
        "genres": genres,
    }))
}

// ---------- meta ----------

async fn meta(State(s): State<AppState>, Path((type_, file)): Path<(String, String)>) -> Response {
    let Some(id) = file.strip_suffix(".json") else {
        return Error::NotFound.into_response();
    };
    respond(build_meta(&s, &type_, id).await, DAY)
}

async fn build_meta(s: &AppState, type_: &str, imdb: &str) -> Result<Value> {
    let m = media(type_)?;
    if !imdb.starts_with("tt") || !imdb[2..].chars().all(|c| c.is_ascii_digit()) {
        return Err(Error::NotFound);
    }
    let key = format!("meta:{m}:{imdb}");
    cached_output(s, &key, DETAILS_TTL, async {
        let found = tmdb(
            s,
            &format!("/find/{imdb}"),
            &[("external_source", "imdb_id")],
            IDS_TTL,
        )
        .await?;
        let tmdb_id = found[if m == "tv" {
            "tv_results"
        } else {
            "movie_results"
        }]
        .get(0)
        .and_then(|r| r["id"].as_u64())
        .ok_or(Error::NotFound)?;
        let d = tmdb(
            s,
            &format!("/{m}/{tmdb_id}"),
            &[
                ("language", LANGUAGE),
                ("append_to_response", "credits,videos,images"),
                ("include_image_language", "en,null"),
            ],
            DETAILS_TTL,
        )
        .await?;

        let genres: Vec<&str> = d["genres"]
            .as_array()
            .map(|g| g.iter().filter_map(|x| x["name"].as_str()).collect())
            .unwrap_or_default();
        let cast: Vec<&str> = d["credits"]["cast"]
            .as_array()
            .map(|c| {
                c.iter()
                    .take(10)
                    .filter_map(|p| p["name"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        let director: Vec<&str> = if m == "tv" {
            d["created_by"]
                .as_array()
                .map(|c| c.iter().filter_map(|p| p["name"].as_str()).collect())
                .unwrap_or_default()
        } else {
            d["credits"]["crew"]
                .as_array()
                .map(|c| {
                    c.iter()
                        .filter(|p| p["job"] == "Director")
                        .filter_map(|p| p["name"].as_str())
                        .collect()
                })
                .unwrap_or_default()
        };
        let trailers: Vec<Value> = d["videos"]["results"]
            .as_array()
            .map(|v| {
                v.iter()
                    .filter(|x| x["site"] == "YouTube" && x["type"] == "Trailer")
                    .filter_map(|x| x["key"].as_str())
                    .take(3)
                    .map(|k| json!({ "source": k, "type": "Trailer" }))
                    .collect()
            })
            .unwrap_or_default();
        let logo = d["images"]["logos"]
            .as_array()
            .and_then(|l| l.first())
            .and_then(|l| image(&l["file_path"], "w500"));

        let first = year(&first_date(m, &d));
        let (release_info, runtime) = if m == "tv" {
            let ended = matches!(d["status"].as_str(), Some("Ended" | "Canceled"));
            let last = year(&d["last_air_date"]);
            let info = match (first, ended, last) {
                (Some(f), true, Some(l)) if l != f => Some(format!("{f}-{l}")),
                (Some(f), true, _) => Some(f),
                (Some(f), false, _) => Some(format!("{f}-")),
                _ => None,
            };
            let rt = d["episode_run_time"]
                .as_array()
                .and_then(|r| r.first())
                .and_then(Value::as_u64)
                .filter(|n| *n > 0)
                .map(|n| format!("{n} min"));
            (info, rt)
        } else {
            let rt = d["runtime"]
                .as_u64()
                .filter(|n| *n > 0)
                .map(|n| format!("{n} min"));
            (first, rt)
        };

        let videos = if m == "tv" {
            episodes(s, tmdb_id, imdb, &d).await
        } else {
            Vec::new()
        };

        Ok(json!({
            "meta": {
                "id": imdb,
                "type": type_,
                "name": title(m, &d),
                "poster": image(&d["poster_path"], "w500"),
                "background": image(&d["backdrop_path"], "original"),
                "logo": logo,
                "description": d["overview"].as_str().filter(|o| !o.is_empty()),
                "releaseInfo": release_info,
                "runtime": runtime,
                "genres": genres,
                "cast": cast,
                "director": director,
                "trailers": trailers,
                "videos": videos,
            }
        }))
    })
    .await
}

/// Every episode of every season (specials left out), ids `tt…:S:E`.
async fn episodes(s: &AppState, tmdb_id: u64, imdb: &str, d: &Value) -> Vec<Value> {
    let seasons: Vec<u64> = d["seasons"]
        .as_array()
        .map(|ss| {
            ss.iter()
                .filter(|x| x["episode_count"].as_u64().unwrap_or(0) > 0)
                .filter_map(|x| x["season_number"].as_u64())
                .filter(|n| *n > 0)
                .take(100)
                .collect()
        })
        .unwrap_or_default();
    let ended = matches!(d["status"].as_str(), Some("Ended" | "Canceled"));
    let ttl = if ended { 7 * DAY } else { DETAILS_TTL };
    let pages: Vec<Option<Value>> = futures_util::stream::iter(seasons)
        .map(|n| async move {
            tmdb(
                s,
                &format!("/tv/{tmdb_id}/season/{n}"),
                &[("language", LANGUAGE)],
                ttl,
            )
            .await
            .ok()
        })
        .buffered(6)
        .collect()
        .await;
    let mut out = Vec::new();
    for season in pages.into_iter().flatten() {
        let Some(eps) = season["episodes"].as_array() else {
            continue;
        };
        for e in eps {
            let (Some(sn), Some(en)) = (e["season_number"].as_u64(), e["episode_number"].as_u64())
            else {
                continue;
            };
            let released = e["air_date"]
                .as_str()
                .filter(|a| a.len() == 10)
                .map(|a| format!("{a}T00:00:00.000Z"));
            out.push(json!({
                "id": format!("{imdb}:{sn}:{en}"),
                "title": e["name"].as_str().unwrap_or_default(),
                "season": sn,
                "episode": en,
                "released": released,
                "thumbnail": image(&e["still_path"], "w300"),
                "overview": e["overview"].as_str().filter(|o| !o.is_empty()),
            }));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kids_collections_exist() {
        for k in KIDS_COLLECTIONS {
            assert!(COLLECTIONS.iter().any(|(n, _)| n == k), "{k}");
        }
        let family = serde_json::json!({ "genre_ids": [16, 35] });
        let horror = serde_json::json!({ "genre_ids": [27] });
        assert!(kids_title("movie", &family));
        assert!(!kids_title("movie", &horror));
    }

    #[test]
    fn for_you_seeds_are_checked() {
        assert_eq!(
            for_you_seeds("tt1, tt2,tt1,x,tt3a,nm123,tt4"),
            vec!["tt1", "tt2", "tt4"]
        );
        let many: Vec<String> = (1..20).map(|i| format!("tt{i}")).collect();
        assert_eq!(for_you_seeds(&many.join(",")).len(), MAX_SEEDS);
    }

    #[test]
    fn today_is_a_date() {
        let t = super::today();
        assert_eq!(t.len(), 10);
        assert!(t.as_str() > "2025-01-01");
    }

    #[test]
    fn parts_are_released_and_in_order() {
        let c = serde_json::json!({ "parts": [
            { "id": 2, "release_date": "2008-11-14" },
            { "id": 1, "release_date": "2006-11-14" },
            { "id": 3, "release_date": "" },
            { "id": 4, "release_date": "2999-01-01" },
        ]});
        let ids: Vec<u64> = super::released_parts(&c)
            .iter()
            .map(|p| p["id"].as_u64().unwrap())
            .collect();
        assert_eq!(ids, [1, 2]);
    }

    #[test]
    fn extra_is_decoded() {
        assert_eq!(
            parse_extra("genre=Science%20Fiction&skip=40"),
            vec![
                ("genre".into(), "Science Fiction".into()),
                ("skip".into(), "40".into())
            ]
        );
        assert_eq!(decode("a%2"), "a%2");
        assert_eq!(decode("Action%20%26%20Adventure"), "Action & Adventure");
    }
}
