//! OpenSubtitles.com REST API (v1).
//!
//! Needs an API key from <https://www.opensubtitles.com/consumers>, sent as
//! `Api-Key`, and a descriptive `User-Agent`. Searching works with the key
//! alone; downloads count against a daily quota, which is higher when the
//! user signs in with [`OpenSubtitles::login`].
//!
//! Search parameters are sent sorted and lower-case, and IMDb ids without
//! the `tt` prefix or leading zeros, as the API asks (it redirects
//! otherwise).

use std::sync::RwLock;
use std::time::Duration;

use reqwest::{Client, Method, RequestBuilder, StatusCode};
use serde::Deserialize;
use serde_json::json;

use crate::{Language, SubtitleSource, SubtitleTrack};

pub const DEFAULT_BASE: &str = "https://api.opensubtitles.com/api/v1";

#[derive(Debug, thiserror::Error)]
pub enum OpenSubtitlesError {
    #[error("invalid API key or login")]
    Unauthenticated,
    /// Daily download quota used up; `reset_time` is as the API words it.
    #[error("download quota reached (resets {reset_time})")]
    QuotaExceeded { reset_time: String },
    #[error("rate limited")]
    RateLimited { retry_after: Option<Duration> },
    #[error("OpenSubtitles answered {status}: {message}")]
    Api { status: u16, message: String },
    #[error("http error: {0}")]
    Http(String),
    #[error("unexpected response: {0}")]
    Decode(String),
}

impl From<reqwest::Error> for OpenSubtitlesError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_decode() {
            Self::Decode(e.to_string())
        } else {
            Self::Http(e.to_string())
        }
    }
}

/// What to search for. Fill in what you know; the movie hash gives the
/// best matches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    /// IMDb id of the movie, or of the series for episodes (`tt0903747`).
    pub imdb_id: Option<String>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    /// From [`crate::movie_hash`].
    pub movie_hash: Option<String>,
    /// Free text, e.g. a file name, when there is no id.
    pub query: Option<String>,
    pub languages: Vec<Language>,
    /// Leave out machine- and AI-translated subtitles.
    pub exclude_machine_translated: bool,
}

impl Query {
    fn params(&self) -> Vec<(&'static str, String)> {
        let mut p: Vec<(&'static str, String)> = Vec::new();
        if self.exclude_machine_translated {
            p.push(("ai_translated", "exclude".into()));
            p.push(("machine_translated", "exclude".into()));
        }
        if let Some(e) = self.episode {
            p.push(("episode_number", e.to_string()));
        }
        if let Some(id) = &self.imdb_id {
            let numeric = id.trim_start_matches("tt").trim_start_matches('0');
            let key = if self.season.is_some() || self.episode.is_some() {
                "parent_imdb_id"
            } else {
                "imdb_id"
            };
            p.push((key, numeric.to_owned()));
        }
        if !self.languages.is_empty() {
            let mut codes: Vec<String> = self
                .languages
                .iter()
                .map(|l| l.opensubtitles_code().to_ascii_lowercase())
                .collect();
            codes.sort();
            codes.dedup();
            p.push(("languages", codes.join(",")));
        }
        if let Some(h) = &self.movie_hash {
            p.push(("moviehash", h.to_ascii_lowercase()));
        }
        if let Some(q) = &self.query {
            p.push(("query", q.to_lowercase()));
        }
        if let Some(s) = self.season {
            p.push(("season_number", s.to_string()));
        }
        p.sort_by(|a, b| a.0.cmp(b.0));
        p
    }
}

/// A link from [`OpenSubtitles::download`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Download {
    pub link: String,
    pub file_name: Option<String>,
    /// Downloads left today.
    pub remaining: Option<i64>,
}

pub struct OpenSubtitles {
    http: Client,
    base: RwLock<String>,
    api_key: String,
    user_agent: String,
    token: RwLock<Option<String>>,
}

impl OpenSubtitles {
    /// `user_agent` should name the app and version, e.g. `MyPlayer v0.1`.
    pub fn new(api_key: impl Into<String>, user_agent: impl Into<String>) -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        Self::with_client(http, api_key, user_agent)
    }

    pub fn with_client(
        http: Client,
        api_key: impl Into<String>,
        user_agent: impl Into<String>,
    ) -> Self {
        Self {
            http,
            base: RwLock::new(DEFAULT_BASE.into()),
            api_key: api_key.into(),
            user_agent: user_agent.into(),
            token: RwLock::new(None),
        }
    }

    pub fn with_base_url(self, base: impl Into<String>) -> Self {
        *self.base.write().unwrap() = base.into().trim_end_matches('/').to_owned();
        self
    }

    /// Use a token saved from an earlier [`login`](Self::login).
    pub fn set_token(&self, token: Option<String>) {
        *self.token.write().unwrap() = token;
    }

    fn req(&self, method: Method, path: &str) -> RequestBuilder {
        let base = self.base.read().unwrap().clone();
        let mut r = self
            .http
            .request(method, format!("{base}{path}"))
            .header("Api-Key", &self.api_key)
            .header(reqwest::header::USER_AGENT, &self.user_agent)
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(t) = self.token.read().unwrap().as_deref() {
            r = r.bearer_auth(t);
        }
        r
    }

    async fn send<T: for<'de> Deserialize<'de>>(
        &self,
        req: RequestBuilder,
    ) -> Result<T, OpenSubtitlesError> {
        let resp = req.send().await?;
        let status = resp.status();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
            .map(Duration::from_secs);
        let body = resp.bytes().await?;
        match status {
            s if s.is_success() => {
                serde_json::from_slice(&body).map_err(|e| OpenSubtitlesError::Decode(e.to_string()))
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                Err(OpenSubtitlesError::Unauthenticated)
            }
            StatusCode::TOO_MANY_REQUESTS => Err(OpenSubtitlesError::RateLimited { retry_after }),
            StatusCode::NOT_ACCEPTABLE => {
                // Quota reached: the body says when it resets.
                let reset_time = serde_json::from_slice::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|v| {
                        v.get("reset_time")
                            .and_then(|r| r.as_str())
                            .map(str::to_owned)
                    })
                    .unwrap_or_default();
                Err(OpenSubtitlesError::QuotaExceeded { reset_time })
            }
            s => Err(OpenSubtitlesError::Api {
                status: s.as_u16(),
                message: String::from_utf8_lossy(&body).chars().take(300).collect(),
            }),
        }
    }

    /// Sign in for a bigger download quota. Returns the token to save; it
    /// is also used for later calls. Switches to the per-user API host the
    /// response names, as the API asks.
    pub async fn login(
        &self,
        username: &str,
        password: &str,
    ) -> Result<String, OpenSubtitlesError> {
        #[derive(Deserialize)]
        struct LoginResp {
            token: String,
            base_url: Option<String>,
        }
        let r: LoginResp = self
            .send(
                self.req(Method::POST, "/login")
                    .json(&json!({"username": username, "password": password})),
            )
            .await?;
        if let Some(host) = r.base_url.filter(|h| !h.is_empty() && !h.contains('/')) {
            // Only switch hosts for the real service, never in tests.
            if self
                .base
                .read()
                .unwrap()
                .starts_with("https://api.opensubtitles.com")
            {
                *self.base.write().unwrap() = format!("https://{host}/api/v1");
            }
        }
        self.set_token(Some(r.token.clone()));
        Ok(r.token)
    }

    /// Search. Results are tracks without URLs; call
    /// [`download`](Self::download) for the one the user picks.
    pub async fn search(&self, query: &Query) -> Result<Vec<SubtitleTrack>, OpenSubtitlesError> {
        let resp: SearchResponse = self
            .send(self.req(Method::GET, "/subtitles").query(&query.params()))
            .await?;
        let mut out = Vec::new();
        for d in resp.data {
            let a = d.attributes;
            let Some(file) = a.files.first() else {
                continue;
            };
            out.push(SubtitleTrack {
                id: format!("opensubtitles:{}", file.file_id),
                language: Language::parse(a.language.as_deref().unwrap_or("und")),
                label: a.release.clone().or_else(|| file.file_name.clone()),
                url: None,
                source: SubtitleSource::OpenSubtitles {
                    file_id: file.file_id,
                    hash_match: a.moviehash_match,
                    downloads: a.download_count,
                },
                hearing_impaired: a.hearing_impaired,
                machine_translated: a.machine_translated || a.ai_translated,
            });
        }
        Ok(out)
    }

    /// Get a temporary link to the subtitle file (counts against the quota).
    pub async fn download(&self, file_id: u64) -> Result<Download, OpenSubtitlesError> {
        self.send(
            self.req(Method::POST, "/download")
                .json(&json!({"file_id": file_id})),
        )
        .await
    }

    /// Download link for a track from [`search`](Self::search), filled in.
    pub async fn resolve(
        &self,
        mut track: SubtitleTrack,
    ) -> Result<SubtitleTrack, OpenSubtitlesError> {
        if let SubtitleSource::OpenSubtitles { file_id, .. } = track.source {
            track.url = Some(self.download(file_id).await?.link);
        }
        Ok(track)
    }
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    data: Vec<SearchItem>,
}

#[derive(Deserialize)]
struct SearchItem {
    attributes: Attributes,
}

#[derive(Deserialize)]
struct Attributes {
    language: Option<String>,
    #[serde(default)]
    download_count: u64,
    #[serde(default)]
    hearing_impaired: bool,
    #[serde(default)]
    machine_translated: bool,
    #[serde(default)]
    ai_translated: bool,
    #[serde(default)]
    moviehash_match: bool,
    release: Option<String>,
    #[serde(default)]
    files: Vec<FileEntry>,
}

#[derive(Deserialize)]
struct FileEntry {
    file_id: u64,
    file_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_sorted_and_normalized() {
        let q = Query {
            imdb_id: Some("tt0903747".into()),
            season: Some(1),
            episode: Some(2),
            movie_hash: Some("8E245D9679D31E12".into()),
            languages: vec![Language::parse("pob"), Language::parse("eng")],
            exclude_machine_translated: true,
            ..Default::default()
        };
        let p = q.params();
        let keys: Vec<&str> = p.iter().map(|(k, _)| *k).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
        let get = |k: &str| p.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("parent_imdb_id"), Some("903747"));
        assert_eq!(get("imdb_id"), None);
        assert_eq!(get("languages"), Some("en,pt-br"));
        assert_eq!(get("moviehash"), Some("8e245d9679d31e12"));

        let movie = Query {
            imdb_id: Some("tt0111161".into()),
            ..Default::default()
        };
        assert_eq!(movie.params(), vec![("imdb_id", "111161".to_string())]);
    }
}
