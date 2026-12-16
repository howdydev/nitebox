//! Optional TMDB search, used only when the user has entered a TMDB key.
//!
//! TMDB ids mean nothing to most add-ons, so the top results are linked to
//! their IMDb ids (one `external_ids` call each, remembered in memory).
//! Results TMDB can't link keep a `tmdb:<id>` id.

use crate::merge::Candidate;
use mp_addons::MetaPreview;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEFAULT_BASE: &str = "https://api.themoviedb.org/3";
pub const IMAGE_BASE: &str = "https://image.tmdb.org/t/p";
/// How many results get an IMDb lookup.
pub const LINK_TOP: usize = 12;

#[derive(Debug, Clone)]
pub struct TmdbSearch {
    http: reqwest::Client,
    key: String,
    base: String,
    language: String,
    timeout: Duration,
    /// `movie:603` -> `Some("tt0133093")`, `None` when TMDB has no link.
    imdb: Arc<Mutex<HashMap<String, Option<String>>>>,
}

impl TmdbSearch {
    /// `key` is either a v3 API key or a v4 read access token.
    pub fn new(http: reqwest::Client, key: impl Into<String>) -> Self {
        Self {
            http,
            key: key.into().trim().to_owned(),
            base: DEFAULT_BASE.to_owned(),
            language: "en-US".to_owned(),
            timeout: Duration::from_secs(6),
            imdb: Arc::default(),
        }
    }

    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into().trim_end_matches('/').to_owned();
        self
    }

    /// BCP 47 language for titles and overviews, e.g. "de-DE".
    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = language.into();
        self
    }

    /// Something that changes when results would differ, for caches.
    pub fn fingerprint(&self) -> String {
        format!("tmdb:{}", self.language)
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, String> {
        let mut url =
            url::Url::parse(&format!("{}{path}", self.base)).map_err(|e| e.to_string())?;
        url.query_pairs_mut().extend_pairs(query);
        // v4 tokens are JWTs and go in a header; v3 keys are a parameter.
        let bearer = self.key.starts_with("eyJ");
        if !bearer {
            url.query_pairs_mut().append_pair("api_key", &self.key);
        }
        let mut req = self.http.get(url).timeout(self.timeout);
        if bearer {
            req = req.bearer_auth(&self.key);
        }
        let resp = req.send().await.map_err(|e| e.without_url().to_string())?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!("HTTP {}", status.as_u16()));
        }
        resp.json().await.map_err(|e| e.without_url().to_string())
    }

    /// Movies and series matching `query`, best first.
    pub async fn search(&self, query: &str) -> Result<Vec<Candidate>, String> {
        let body = self
            .get(
                "/search/multi",
                &[
                    ("query", query),
                    ("include_adult", "false"),
                    ("language", &self.language),
                    ("page", "1"),
                ],
            )
            .await?;
        let results = body["results"].as_array().cloned().unwrap_or_default();
        let metas: Vec<(String, MetaPreview)> = results.iter().filter_map(to_meta).collect();
        let lookups = metas
            .iter()
            .take(LINK_TOP)
            .map(|(key, _)| self.imdb_for(key));
        let linked = futures_util::future::join_all(lookups).await;
        Ok(metas
            .into_iter()
            .enumerate()
            .map(|(position, (_, meta))| Candidate {
                meta,
                imdb_id: linked.get(position).cloned().flatten(),
                position,
            })
            .collect())
    }

    async fn imdb_for(&self, key: &str) -> Option<String> {
        if let Some(known) = self.imdb.lock().ok()?.get(key) {
            return known.clone();
        }
        let (kind, id) = key.split_once(':')?;
        match self.get(&format!("/{kind}/{id}/external_ids"), &[]).await {
            Ok(v) => {
                let tt = v["imdb_id"]
                    .as_str()
                    .filter(|s| s.starts_with("tt"))
                    .map(str::to_owned);
                if let Ok(mut m) = self.imdb.lock() {
                    m.insert(key.to_owned(), tt.clone());
                }
                tt
            }
            // Not remembered: a network error may pass.
            Err(_) => None,
        }
    }
}

/// `(movie:603, preview)` for a movie or TV result; people are skipped.
fn to_meta(v: &Value) -> Option<(String, MetaPreview)> {
    let (kind, type_, title, date) = match v["media_type"].as_str()? {
        "movie" => ("movie", "movie", "title", "release_date"),
        "tv" => ("tv", "series", "name", "first_air_date"),
        _ => return None,
    };
    let id = v["id"].as_u64()?;
    let name = v[title].as_str().filter(|s| !s.is_empty())?.to_owned();
    let img = |field: &str, size: &str| {
        v[field]
            .as_str()
            .filter(|p| p.starts_with('/'))
            .map(|p| format!("{IMAGE_BASE}/{size}{p}"))
    };
    let year = v[date]
        .as_str()
        .filter(|d| d.len() >= 4)
        .map(|d| d[..4].to_owned());
    let rating = v["vote_average"]
        .as_f64()
        .filter(|r| *r > 0.0 && v["vote_count"].as_u64().unwrap_or(0) >= 20)
        .map(|r| format!("{r:.1}"));
    Some((
        format!("{kind}:{id}"),
        MetaPreview {
            id: format!("tmdb:{id}"),
            type_: type_.to_owned(),
            name,
            poster: img("poster_path", "w342"),
            poster_shape: None,
            description: v["overview"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            release_info: year,
            imdb_rating: rating,
            genres: vec![],
            background: img("backdrop_path", "w1280"),
            logo: None,
            runtime: None,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn maps_movies_and_series_and_skips_people() {
        let movie = json!({"media_type":"movie","id":603,"title":"The Matrix",
            "release_date":"1999-03-30","poster_path":"/p.jpg","vote_average":8.2,"vote_count":20000});
        let (key, m) = to_meta(&movie).unwrap();
        assert_eq!(key, "movie:603");
        assert_eq!(m.id, "tmdb:603");
        assert_eq!(m.type_, "movie");
        assert_eq!(m.release_info.as_deref(), Some("1999"));
        assert_eq!(
            m.poster.as_deref(),
            Some("https://image.tmdb.org/t/p/w342/p.jpg")
        );
        assert_eq!(m.imdb_rating.as_deref(), Some("8.2"));

        let tv = json!({"media_type":"tv","id":1399,"name":"Game of Thrones","first_air_date":"",
            "vote_average":8.4,"vote_count":3});
        let (key, m) = to_meta(&tv).unwrap();
        assert_eq!(key, "tv:1399");
        assert_eq!(m.type_, "series");
        assert_eq!(m.release_info, None);
        assert_eq!(m.imdb_rating, None, "too few votes");

        assert!(to_meta(&json!({"media_type":"person","id":1,"name":"Keanu"})).is_none());
    }
}
