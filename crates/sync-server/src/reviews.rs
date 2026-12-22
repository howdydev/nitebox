//! Community reviews for title pages.
//!
//! - `GET /reviews/{movie|series}/{tt…}.json` ->
//!   `{ "reviews": [{ source, author, rating, likes, date, spoiler, text }] }`
//!
//! The most liked Trakt comments come first; TMDB reviews fill the rest.
//! Either source works alone: `TRAKT_CLIENT_ID` (a Trakt app's Client ID, no
//! secret and no signed-in user) turns on Trakt, `TMDB_API_KEY` turns on
//! TMDB. With neither, the answer is 503 and the app shows no reviews.
//!
//! Answers are kept in the same Postgres cache as the catalog, because
//! Trakt allows each app 500 reads per 5 minutes from one address.

use std::sync::atomic::{AtomicI64, Ordering};

use axum::Router;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::{Value, json};

use crate::AppState;
use crate::tmdb::{
    DETAILS_TTL, Error, HOUR, IDS_TTL, Result, cache_get, cache_put, media, now, respond, tmdb,
};

const TRAKT: &str = "https://api.trakt.tv";
const TRAKT_TTL: i64 = 12 * HOUR;
/// How long the app (and proxies) may keep an answer.
const MAX_AGE: i64 = HOUR;
/// Reviews per title, and how many of them Trakt may fill.
const MAX_REVIEWS: usize = 20;
const MAX_TRAKT: usize = 15;
/// Shorter comments ("Loved it!") say too little for a card.
const MIN_CHARS: usize = 40;
/// Longer reviews are cut.
const MAX_CHARS: usize = 8000;

pub struct Trakt {
    client_id: Option<String>,
    /// Trakt asked us to wait: no requests before this time.
    paused_until: AtomicI64,
}

impl Trakt {
    pub fn from_env() -> Self {
        let client_id = std::env::var("TRAKT_CLIENT_ID")
            .ok()
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty());
        if client_id.is_none() {
            tracing::info!("TRAKT_CLIENT_ID is not set: reviews come from TMDB only");
        }
        Self {
            client_id,
            paused_until: AtomicI64::new(0),
        }
    }
}

pub fn router() -> Router<AppState> {
    Router::new().route("/reviews/{type}/{file}", get(reviews))
}

async fn reviews(
    State(s): State<AppState>,
    Path((type_, file)): Path<(String, String)>,
) -> Response {
    let Some(id) = file.strip_suffix(".json") else {
        return Error::NotFound.into_response();
    };
    respond(build(&s, &type_, id).await, MAX_AGE)
}

async fn build(s: &AppState, type_: &str, imdb: &str) -> Result<Value> {
    let m = media(type_)?;
    let digits = imdb.strip_prefix("tt").ok_or(Error::NotFound)?;
    if digits.is_empty() || digits.len() > 10 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err(Error::NotFound);
    }
    let (trakt, tmdb) = tokio::join!(from_trakt(s, m, imdb), from_tmdb(s, m, imdb));
    if let (Err(_), Err(e)) = (&trakt, &tmdb) {
        return match e {
            Error::NotFound => Ok(json!({ "reviews": [] })),
            _ => tmdb.map(|_| Value::Null),
        };
    }
    Ok(json!({ "reviews": merge(trakt.unwrap_or_default(), tmdb.unwrap_or_default()) }))
}

/// Trakt first, then TMDB up to [`MAX_REVIEWS`], without the same text
/// twice (some people post their review on both).
fn merge(trakt: Vec<Value>, tmdb: Vec<Value>) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    trakt
        .into_iter()
        .take(MAX_TRAKT)
        .chain(tmdb)
        .filter(|r| {
            let start: String = r["text"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .take(80)
                .collect();
            seen.insert(start)
        })
        .take(MAX_REVIEWS)
        .collect()
}

// ---------- Trakt ----------

/// The most liked comments, cached; a stale answer is used when Trakt fails.
async fn from_trakt(s: &AppState, m: &str, imdb: &str) -> Result<Vec<Value>> {
    let Some(client_id) = s.trakt.client_id.as_deref() else {
        return Err(Error::NoKey);
    };
    let key = format!("trakt-comments:v1:{m}:{imdb}");
    let cached = cache_get(&s.db, &key).await;
    if let Some((v, at)) = &cached
        && now() - at < TRAKT_TTL
    {
        return Ok(v.as_array().cloned().unwrap_or_default());
    }
    match fetch_trakt(s, client_id, m, imdb).await {
        Some(list) => {
            cache_put(&s.db, &key, &Value::Array(list.clone())).await;
            Ok(list)
        }
        None => match cached {
            Some((v, _)) => Ok(v.as_array().cloned().unwrap_or_default()),
            None => Err(Error::Upstream),
        },
    }
}

async fn fetch_trakt(s: &AppState, client_id: &str, m: &str, imdb: &str) -> Option<Vec<Value>> {
    if now() < s.trakt.paused_until.load(Ordering::Relaxed) {
        return None;
    }
    let kind = if m == "tv" { "shows" } else { "movies" };
    let r = s
        .tmdb
        .http
        .get(format!("{TRAKT}/{kind}/{imdb}/comments/likes?limit=40"))
        .header("Content-Type", "application/json")
        .header("trakt-api-version", "2")
        .header("trakt-api-key", client_id)
        .send()
        .await
        .map_err(|e| tracing::warn!("trakt: {e}"))
        .ok()?;
    let status = r.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        // Trakt doesn't know the title: remember that too.
        return Some(Vec::new());
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        let wait = r
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(60)
            .clamp(1, HOUR);
        s.trakt.paused_until.store(now() + wait, Ordering::Relaxed);
    }
    if !status.is_success() {
        tracing::warn!(%status, "trakt comments");
        return None;
    }
    let list: Value = r.json().await.ok()?;
    Some(list.as_array()?.iter().filter_map(trakt_review).collect())
}

fn trakt_review(c: &Value) -> Option<Value> {
    // Replies belong to a conversation, not to the title.
    if c["parent_id"].as_u64().unwrap_or(0) != 0 {
        return None;
    }
    let raw = c["comment"].as_str()?;
    // Parts can be marked as spoilers whatever the comment's own flag says.
    let inline = raw.to_lowercase().contains("[spoiler]");
    let user = &c["user"];
    let name = |k: &str| user[k].as_str().map(str::trim).filter(|n| !n.is_empty());
    let author = if user["private"].as_bool() == Some(true) {
        name("username")
    } else {
        name("name").or_else(|| name("username"))
    };
    review(
        "Trakt",
        author.unwrap_or("Trakt user"),
        c["user_stats"]["rating"]
            .as_f64()
            .or_else(|| c["user_rating"].as_f64()),
        c["likes"].as_u64().unwrap_or(0),
        c["created_at"].as_str(),
        inline || c["spoiler"].as_bool() == Some(true),
        raw,
    )
}

// ---------- TMDB ----------

async fn from_tmdb(s: &AppState, m: &str, imdb: &str) -> Result<Vec<Value>> {
    let found = tmdb(
        s,
        &format!("/find/{imdb}"),
        &[("external_source", "imdb_id")],
        IDS_TTL,
    )
    .await?;
    let id = found[format!("{m}_results")][0]["id"]
        .as_u64()
        .ok_or(Error::NotFound)?;
    let v = tmdb(
        s,
        &format!("/{m}/{id}/reviews"),
        &[("language", "en-US"), ("page", "1")],
        DETAILS_TTL,
    )
    .await?;
    Ok(v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(tmdb_review)
        .collect())
}

fn tmdb_review(r: &Value) -> Option<Value> {
    let raw = r["content"].as_str()?;
    review(
        "TMDB",
        r["author"]
            .as_str()
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .unwrap_or("TMDB user"),
        r["author_details"]["rating"].as_f64(),
        0,
        r["created_at"].as_str(),
        warns_of_spoilers(raw),
        raw,
    )
}

/// TMDB has no spoiler flag: go by what the review says about itself.
fn warns_of_spoilers(text: &str) -> bool {
    let mut t = text.to_lowercase();
    for harmless in [
        "spoiler-free",
        "spoiler free",
        "no spoilers",
        "no spoiler",
        "non-spoiler",
        "without spoilers",
        "without spoiling",
    ] {
        t = t.replace(harmless, "");
    }
    t.contains("spoiler")
}

// ---------- shared ----------

fn review(
    source: &str,
    author: &str,
    rating: Option<f64>,
    likes: u64,
    date: Option<&str>,
    spoiler: bool,
    raw: &str,
) -> Option<Value> {
    let text = clean(raw);
    if text.chars().count() < MIN_CHARS {
        return None;
    }
    Some(json!({
        "source": source,
        "author": author,
        // Out of 10; null when the author gave none.
        "rating": rating.filter(|r| (1.0..=10.0).contains(r)).map(|r| r.round() as u8),
        "likes": likes,
        "date": date.and_then(|d| d.get(..10)),
        "spoiler": spoiler,
        "text": text,
    }))
}

/// Plain text: no spoiler tags, simple HTML or Markdown emphasis, at most
/// one blank line in a row and at most [`MAX_CHARS`].
fn clean(raw: &str) -> String {
    let mut t = raw.replace("\r\n", "\n").replace('\r', "\n");
    for tag in [
        "[spoiler]",
        "[/spoiler]",
        "[SPOILER]",
        "[/SPOILER]",
        "[Spoiler]",
        "[/Spoiler]",
        "<em>",
        "</em>",
        "<strong>",
        "</strong>",
        "<b>",
        "</b>",
        "<i>",
        "</i>",
        "<p>",
        "**",
        "__",
    ] {
        t = t.replace(tag, "");
    }
    for (from, to) in [
        ("<br>", "\n"),
        ("<br/>", "\n"),
        ("<br />", "\n"),
        ("</p>", "\n\n"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&amp;", "&"),
    ] {
        t = t.replace(from, to);
    }
    let mut out = String::with_capacity(t.len());
    let mut blank = 0;
    for line in t.lines().map(str::trim) {
        if line.is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(line);
    }
    if out.chars().count() > MAX_CHARS {
        out = out.chars().take(MAX_CHARS).collect();
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: &str = "A slow start, but the last hour is worth every minute of it.";

    #[test]
    fn trakt_comments_are_read() {
        let c = json!({
            "id": 1, "parent_id": 0, "created_at": "2024-03-02T10:00:00.000Z",
            "comment": LONG, "spoiler": false, "review": false, "likes": 12,
            "user_stats": { "rating": 8 },
            "user": { "username": "sam", "name": "Sam P", "private": false },
        });
        let r = trakt_review(&c).unwrap();
        assert_eq!(r["author"], "Sam P");
        assert_eq!(r["rating"], 8);
        assert_eq!(r["likes"], 12);
        assert_eq!(r["date"], "2024-03-02");
        assert_eq!(r["spoiler"], false);

        let mut reply = c.clone();
        reply["parent_id"] = json!(5);
        assert!(trakt_review(&reply).is_none());
        let mut short = c.clone();
        short["comment"] = json!("Loved it!");
        assert!(trakt_review(&short).is_none());
        let mut tagged = c;
        tagged["comment"] = json!(format!("{LONG} [spoiler]He was dead.[/spoiler]"));
        let r = trakt_review(&tagged).unwrap();
        assert_eq!(r["spoiler"], true);
        assert!(!r["text"].as_str().unwrap().contains('['));
    }

    #[test]
    fn tmdb_reviews_are_read() {
        let r = tmdb_review(&json!({
            "author": "Kim", "author_details": { "rating": null },
            "content": format!("**Good.** {LONG}\r\n\r\n\r\n<em>Spoilers ahead</em>"),
            "created_at": "2020-01-05T00:00:00Z",
        }))
        .unwrap();
        assert_eq!(r["rating"], Value::Null);
        assert_eq!(r["spoiler"], true);
        assert_eq!(r["text"], format!("Good. {LONG}\n\nSpoilers ahead"));
        assert!(!warns_of_spoilers("A spoiler-free review"));
    }

    #[test]
    fn trakt_leads_and_repeats_go() {
        let make = |src: &str, n: usize| -> Vec<Value> {
            (0..n)
                .map(|i| json!({ "source": src, "text": format!("{src} review number {i}") }))
                .collect()
        };
        let mut tmdb = make("TMDB", 20);
        tmdb[0]["text"] = json!("Trakt review, number 0!");
        let out = merge(make("Trakt", 30), tmdb);
        assert_eq!(out.len(), MAX_REVIEWS);
        assert!(out[..MAX_TRAKT].iter().all(|r| r["source"] == "Trakt"));
        assert_eq!(out[MAX_TRAKT]["text"], "TMDB review number 1");
        assert_eq!(merge(Vec::new(), make("TMDB", 3)).len(), 3);
    }
}
