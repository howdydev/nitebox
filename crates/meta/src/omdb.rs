//! OMDb API (<https://www.omdbapi.com/>): IMDb, Rotten Tomatoes and
//! Metacritic ratings plus awards, by IMDb id. Free keys allow 1,000
//! requests a day.

use serde_json::Value;

use crate::{
    Enricher, Enrichment, MetaError, Provider, Rating, RatingSource, clamp_score, parse_number,
    status_error,
};

pub const DEFAULT_BASE: &str = "https://www.omdbapi.com";

async fn get(e: &Enricher, key: &str, imdb_id: &str) -> Result<Option<Value>, MetaError> {
    let resp = e
        .http()
        .get(format!("{}/", e.endpoints().omdb))
        .query(&[("i", imdb_id), ("apikey", key)])
        .send()
        .await?;
    let status = resp.status();
    // OMDb answers 401 with a JSON error for bad keys and exhausted quotas.
    let body: Value = match resp.json().await {
        Ok(v) => v,
        Err(_) if !status.is_success() => return Err(status_error(Provider::Omdb, status)),
        Err(e) => return Err(e.into()),
    };
    if body["Response"] == "False" {
        let err = body["Error"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        return if err.contains("api key") {
            Err(MetaError::InvalidKey(Provider::Omdb.name()))
        } else if err.contains("limit") {
            Err(MetaError::RateLimited(Provider::Omdb.name()))
        } else if err.contains("not found") || err.contains("incorrect imdb") {
            Ok(None)
        } else if !status.is_success() {
            Err(status_error(Provider::Omdb, status))
        } else {
            Err(MetaError::Decode(err))
        };
    }
    if !status.is_success() {
        return Err(status_error(Provider::Omdb, status));
    }
    Ok(Some(body))
}

pub(crate) async fn fetch(
    e: &Enricher,
    key: &str,
    imdb_id: &str,
) -> Result<Option<Value>, MetaError> {
    get(e, key, imdb_id).await
}

pub(crate) async fn check_key(e: &Enricher, key: &str) -> Result<(), MetaError> {
    get(e, key, "tt0111161").await.map(|_| ())
}

fn field(v: &Value, name: &str) -> Option<String> {
    v[name]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "N/A")
        .map(str::to_owned)
}

pub(crate) fn apply(v: &Value, out: &mut Enrichment) {
    let imdb_id = field(v, "imdbID");
    if let Some(r) = field(v, "imdbRating")
        && let Some(n) = parse_number(&r)
    {
        out.add_rating(Rating {
            source: RatingSource::Imdb,
            display: format!("{n:.1}"),
            score: clamp_score(n * 10.0),
            votes: field(v, "imdbVotes")
                .and_then(|s| parse_number(&s))
                .map(|n| n as u64),
            url: imdb_id
                .as_ref()
                .map(|id| format!("https://www.imdb.com/title/{id}/")),
        });
    }
    for r in v["Ratings"].as_array().into_iter().flatten() {
        let (Some(src), Some(val)) = (r["Source"].as_str(), field(r, "Value")) else {
            continue;
        };
        let Some(n) = parse_number(&val) else {
            continue;
        };
        match src {
            "Rotten Tomatoes" => out.add_rating(Rating {
                source: RatingSource::RottenTomatoes,
                display: format!("{}%", n as u32),
                score: clamp_score(n),
                votes: None,
                url: None,
            }),
            "Metacritic" => out.add_rating(Rating {
                source: RatingSource::Metacritic,
                display: format!("{}", n as u32),
                score: clamp_score(n),
                votes: None,
                url: None,
            }),
            _ => {}
        }
    }
    if out.awards.is_none() {
        out.awards = field(v, "Awards");
    }
    if out.certification.is_none() {
        out.certification = field(v, "Rated").filter(|r| r != "Not Rated" && r != "Unrated");
    }
    if out.overview.is_none() {
        out.overview = field(v, "Plot");
    }
}
