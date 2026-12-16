//! Authenticated Trakt API calls.

use std::time::Duration;

use mp_library::{ItemMeta, VideoRef, Watched};
use reqwest::{Client, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::auth::{api_error, now_secs};
use super::{
    DeviceAuth, HistoryResult, LastActivities, Playback, TraktConfig, TraktError, TraktToken,
    WatchedMovie, WatchedShow, default_client, format_time,
};

/// Refresh this long before the access token expires.
const REFRESH_MARGIN_SECS: i64 = 24 * 3600;
/// Page size for paginated endpoints (Trakt caps at 250, and at 100 with
/// `extended=progress`).
const PAGE_LIMIT: u32 = 100;
/// Safety stop for pagination.
const MAX_PAGES: u32 = 500;

pub struct TraktClient {
    http: Client,
    config: TraktConfig,
    token: Mutex<TraktToken>,
}

/// What is being played, for scrobbling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScrobbleTarget {
    Movie {
        imdb: String,
    },
    Episode {
        show_imdb: String,
        season: u32,
        episode: u32,
    },
}

impl ScrobbleTarget {
    /// From library types. Only IMDb-identified items (`tt…`) can be
    /// matched on Trakt.
    pub fn from_library(meta: &ItemMeta, video: &VideoRef) -> Option<Self> {
        if !meta.id.starts_with("tt") {
            return None;
        }
        match (meta.is_series(), video.season, video.episode) {
            (true, Some(season), Some(episode)) => Some(ScrobbleTarget::Episode {
                show_imdb: meta.id.clone(),
                season,
                episode,
            }),
            (false, _, _) => Some(ScrobbleTarget::Movie {
                imdb: meta.id.clone(),
            }),
            _ => None,
        }
    }

    fn body(&self, progress: f64) -> Value {
        let progress = (progress.clamp(0.0, 100.0) * 100.0).round() / 100.0;
        match self {
            ScrobbleTarget::Movie { imdb } => {
                json!({"movie": {"ids": {"imdb": imdb}}, "progress": progress})
            }
            ScrobbleTarget::Episode {
                show_imdb,
                season,
                episode,
            } => json!({
                "show": {"ids": {"imdb": show_imdb}},
                "episode": {"season": season, "number": episode},
                "progress": progress
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrobbleAction {
    /// Playback started or resumed.
    Start,
    /// Paused or closed early: Trakt keeps it as a resume point.
    Pause,
    /// Finished: at 80% or more Trakt adds it to history.
    Stop,
}

struct Page {
    status: StatusCode,
    page_count: Option<u32>,
    body: Vec<u8>,
}

impl TraktClient {
    pub fn new(config: TraktConfig, token: TraktToken) -> Self {
        Self::with_client(default_client(), config, token)
    }

    pub fn with_client(http: Client, config: TraktConfig, token: TraktToken) -> Self {
        Self {
            http,
            config,
            token: Mutex::new(token),
        }
    }

    /// The current tokens, refreshed ones included, to persist.
    pub async fn token(&self) -> TraktToken {
        self.token.lock().await.clone()
    }

    async fn access_token(&self, force_refresh: bool) -> Result<String, TraktError> {
        let mut token = self.token.lock().await;
        if force_refresh || token.expires_within(now_secs(), REFRESH_MARGIN_SECS) {
            tracing::debug!("refreshing Trakt token");
            let fresh = DeviceAuth::with_client(self.http.clone(), self.config.clone())
                .refresh(&token)
                .await?;
            *token = fresh;
        }
        Ok(token.access_token.clone())
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<Page, TraktError> {
        let mut refreshed = false;
        loop {
            let access = self.access_token(refreshed).await?;
            let mut req = self
                .http
                .request(method.clone(), format!("{}{}", self.config.base_url, path))
                .header("trakt-api-version", "2")
                .header("trakt-api-key", &self.config.client_id)
                .bearer_auth(access)
                .query(query);
            if let Some(b) = body {
                req = req.json(b);
            }
            let resp = req.send().await?;
            let status = resp.status();
            if status == StatusCode::UNAUTHORIZED && !refreshed {
                // Token revoked or expired early: refresh once and retry.
                refreshed = true;
                continue;
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                let retry_after = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse().ok())
                    .map(Duration::from_secs);
                return Err(TraktError::RateLimited { retry_after });
            }
            let page_count = resp
                .headers()
                .get("x-pagination-page-count")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse().ok());
            let body = resp.bytes().await?.to_vec();
            if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                return Err(TraktError::Unauthenticated);
            }
            return Ok(Page {
                status,
                page_count,
                body,
            });
        }
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<T, TraktError> {
        let page = self.request(method, path, query, body).await?;
        if !page.status.is_success() {
            return Err(api_error(page.status, &page.body));
        }
        serde_json::from_slice(&page.body).map_err(|e| TraktError::Decode(e.to_string()))
    }

    /// GET every page of a paginated list.
    async fn get_all<T: DeserializeOwned>(
        &self,
        path: &str,
        extra: &[(&str, String)],
    ) -> Result<Vec<T>, TraktError> {
        let mut out = Vec::new();
        let mut page_no = 1;
        loop {
            let mut query = vec![
                ("page", page_no.to_string()),
                ("limit", PAGE_LIMIT.to_string()),
            ];
            query.extend(extra.iter().cloned());
            let page = self.request(Method::GET, path, &query, None).await?;
            if !page.status.is_success() {
                return Err(api_error(page.status, &page.body));
            }
            let items: Vec<T> = serde_json::from_slice(&page.body)
                .map_err(|e| TraktError::Decode(e.to_string()))?;
            let empty = items.is_empty();
            out.extend(items);
            // Without the header the endpoint is not paginated.
            let last = page.page_count.unwrap_or(1);
            if empty || page_no >= last || page_no >= MAX_PAGES {
                return Ok(out);
            }
            page_no += 1;
        }
    }

    pub async fn last_activities(&self) -> Result<LastActivities, TraktError> {
        self.call(Method::GET, "/sync/last_activities", &[], None)
            .await
    }

    pub async fn watched_movies(&self) -> Result<Vec<WatchedMovie>, TraktError> {
        self.get_all("/sync/watched/movies", &[]).await
    }

    /// Watched shows with per-episode plays.
    pub async fn watched_shows(&self) -> Result<Vec<WatchedShow>, TraktError> {
        self.get_all("/sync/watched/shows", &[("extended", "progress".into())])
            .await
    }

    pub async fn playback(&self) -> Result<Vec<Playback>, TraktError> {
        self.call(Method::GET, "/sync/playback", &[], None).await
    }

    /// Add plays to the user's history. Items without IMDb ids are skipped.
    pub async fn add_history(
        &self,
        items: &[(ItemMeta, Watched)],
    ) -> Result<HistoryResult, TraktError> {
        let body = history_body(items);
        self.call(Method::POST, "/sync/history", &[], Some(&body))
            .await
    }

    /// Report playback state. Call `Start` on play/resume, `Pause` on pause
    /// and `Stop` when playback ends; `progress` is a percentage.
    pub async fn scrobble(
        &self,
        action: ScrobbleAction,
        target: &ScrobbleTarget,
        progress: f64,
    ) -> Result<(), TraktError> {
        let path = match action {
            ScrobbleAction::Start => "/scrobble/start",
            ScrobbleAction::Pause => "/scrobble/pause",
            ScrobbleAction::Stop => "/scrobble/stop",
        };
        let page = self
            .request(Method::POST, path, &[], Some(&target.body(progress)))
            .await?;
        match page.status.as_u16() {
            200..=299 => Ok(()),
            // Already scrobbled moments ago: nothing to do.
            409 => Ok(()),
            _ => Err(api_error(page.status, &page.body)),
        }
    }
}

/// `{movies: [...], shows: [{ids, seasons: [{number, episodes: [...]}]}]}`
fn history_body(items: &[(ItemMeta, Watched)]) -> Value {
    use std::collections::BTreeMap;
    let mut movies = Vec::new();
    // show id -> season -> episodes
    let mut shows: BTreeMap<&str, BTreeMap<u32, Vec<Value>>> = BTreeMap::new();
    for (meta, w) in items {
        if !meta.id.starts_with("tt") {
            continue;
        }
        let at = format_time(w.watched_at);
        match (meta.is_series(), w.video.season, w.video.episode) {
            (true, Some(s), Some(e)) => shows
                .entry(meta.id.as_str())
                .or_default()
                .entry(s)
                .or_default()
                .push(json!({"number": e, "watched_at": at})),
            (false, _, _) => movies.push(json!({"ids": {"imdb": meta.id}, "watched_at": at})),
            _ => {}
        }
    }
    let shows: Vec<Value> = shows
        .into_iter()
        .map(|(id, seasons)| {
            let seasons: Vec<Value> = seasons
                .into_iter()
                .map(|(n, eps)| json!({"number": n, "episodes": eps}))
                .collect();
            json!({"ids": {"imdb": id}, "seasons": seasons})
        })
        .collect();
    json!({"movies": movies, "shows": shows})
}
