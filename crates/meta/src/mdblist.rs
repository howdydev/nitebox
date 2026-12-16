//! MDBList API (<https://api.mdblist.com>): ratings from many sources in
//! one request, including the Rotten Tomatoes audience score, Letterboxd
//! and Trakt. Free keys allow 1,000 requests a day.
//!
//! Each rating has a raw `value` (in the source's own scale) and a
//! normalised `score` (0..100); either may be null.

use serde_json::Value;

use crate::{
    Enricher, Enrichment, MediaKind, MetaError, Provider, Rating, RatingSource, clamp_score,
    status_error,
};

pub const DEFAULT_BASE: &str = "https://api.mdblist.com";

async fn get(e: &Enricher, key: &str, path: &str) -> Result<Option<Value>, MetaError> {
    let resp = e
        .http()
        .get(format!("{}{path}", e.endpoints().mdblist))
        .query(&[("apikey", key)])
        .send()
        .await?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(status_error(Provider::MdbList, status));
    }
    let v: Value = resp.json().await?;
    if let Some(err) = v["error"].as_str() {
        let err = err.to_ascii_lowercase();
        return if err.contains("api key") || err.contains("apikey") {
            Err(MetaError::InvalidKey(Provider::MdbList.name()))
        } else if err.contains("limit") {
            Err(MetaError::RateLimited(Provider::MdbList.name()))
        } else {
            Ok(None)
        };
    }
    Ok(Some(v))
}

pub(crate) async fn fetch(
    e: &Enricher,
    key: &str,
    imdb_id: &str,
    kind: MediaKind,
) -> Result<Option<Value>, MetaError> {
    let k = match kind {
        MediaKind::Movie => "movie",
        MediaKind::Series => "show",
    };
    get(e, key, &format!("/imdb/{k}/{imdb_id}")).await
}

pub(crate) async fn check_key(e: &Enricher, key: &str) -> Result<(), MetaError> {
    match get(e, key, "/user").await? {
        Some(_) => Ok(()),
        None => Err(MetaError::InvalidKey(Provider::MdbList.name())),
    }
}

pub(crate) fn apply(v: &Value, out: &mut Enrichment) {
    let imdb_id = out.imdb_id.clone();
    for r in v["ratings"].as_array().into_iter().flatten() {
        let Some(src) = r["source"].as_str() else {
            continue;
        };
        let value = r["value"].as_f64();
        let score = r["score"].as_f64();
        if value.is_none() && score.is_none() {
            continue;
        }
        let votes = r["votes"].as_u64().filter(|&v| v > 0);
        let url = r["url"]
            .as_str()
            .filter(|u| u.starts_with("http"))
            .map(str::to_owned);
        let (source, display, norm) = match src {
            "imdb" => {
                let n = value.or(score.map(|s| s / 10.0)).unwrap_or_default();
                (RatingSource::Imdb, format!("{n:.1}"), n * 10.0)
            }
            "tomatoes" => {
                let n = value.or(score).unwrap_or_default();
                (
                    RatingSource::RottenTomatoes,
                    format!("{}%", n.round() as u32),
                    n,
                )
            }
            "popcorn" | "tomatoesaudience" => {
                let n = value.or(score).unwrap_or_default();
                (
                    RatingSource::RottenTomatoesAudience,
                    format!("{}%", n.round() as u32),
                    n,
                )
            }
            "metacritic" => {
                let n = value.or(score).unwrap_or_default();
                (RatingSource::Metacritic, format!("{}", n.round() as u32), n)
            }
            "letterboxd" => {
                let n = value.or(score.map(|s| s / 20.0)).unwrap_or_default();
                (RatingSource::Letterboxd, format!("{n:.1}"), n * 20.0)
            }
            "trakt" => {
                let n = score.or(value).unwrap_or_default();
                (RatingSource::Trakt, format!("{}%", n.round() as u32), n)
            }
            "tmdb" => {
                let n = score.or(value).unwrap_or_default();
                (RatingSource::Tmdb, format!("{:.1}", n / 10.0), n)
            }
            "myanimelist" => {
                let n = value.or(score.map(|s| s / 10.0)).unwrap_or_default();
                (RatingSource::MyAnimeList, format!("{n:.2}"), n * 10.0)
            }
            _ => continue,
        };
        if norm <= 0.0 {
            continue;
        }
        let url = url.or_else(|| match source {
            RatingSource::Imdb => imdb_id
                .as_ref()
                .map(|id| format!("https://www.imdb.com/title/{id}/")),
            _ => None,
        });
        out.add_rating(Rating {
            source,
            display,
            score: clamp_score(norm),
            votes,
            url,
        });
    }
    if out.certification.is_none() {
        out.certification = v["certification"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
}
