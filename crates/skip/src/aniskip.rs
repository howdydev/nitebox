//! AniSkip (<https://aniskip.com>): crowd-sourced anime opening and ending
//! times, looked up by MyAnimeList id and episode number. Mapping an IMDb
//! or Kitsu id to a MAL id is up to the caller (anime add-ons usually
//! provide it).

use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde::Deserialize;

use crate::{Segment, SegmentKind, SkipSource};

pub const DEFAULT_BASE: &str = "https://api.aniskip.com/v2";

#[derive(Debug, thiserror::Error)]
pub enum AniSkipError {
    #[error("http error: {0}")]
    Http(String),
    #[error("AniSkip answered {0}")]
    Status(u16),
    #[error("unexpected response: {0}")]
    Decode(String),
}

pub struct AniSkip {
    http: Client,
    base: String,
}

#[derive(Deserialize)]
struct Response {
    #[serde(default)]
    found: bool,
    #[serde(default)]
    results: Vec<SkipResult>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkipResult {
    interval: Interval,
    skip_type: String,
    #[serde(default)]
    episode_length: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Interval {
    start_time: f64,
    end_time: f64,
}

impl Default for AniSkip {
    fn default() -> Self {
        Self::new()
    }
}

impl AniSkip {
    pub fn new() -> Self {
        let http = Client::builder()
            .user_agent(concat!("mp-media-player/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default();
        Self {
            http,
            base: DEFAULT_BASE.into(),
        }
    }

    pub fn with_client(http: Client, base: impl Into<String>) -> Self {
        Self {
            http,
            base: base.into().trim_end_matches('/').to_owned(),
        }
    }

    /// Skip times for one episode. `episode_length` (seconds, 0 if unknown)
    /// lets AniSkip pick times submitted for a matching release, and lets
    /// us rescale times submitted for a slightly different cut.
    pub async fn skip_times(
        &self,
        mal_id: u64,
        episode: u32,
        episode_length: f64,
    ) -> Result<Vec<Segment>, AniSkipError> {
        let url = format!("{}/skip-times/{mal_id}/{episode}", self.base);
        let query = [
            ("types[]", "op"),
            ("types[]", "ed"),
            ("types[]", "mixed-op"),
            ("types[]", "mixed-ed"),
            ("types[]", "recap"),
        ];
        let resp = self
            .http
            .get(url)
            .query(&query)
            .query(&[(
                "episodeLength",
                format!("{}", episode_length.max(0.0).round() as u64),
            )])
            .send()
            .await
            .map_err(|e| AniSkipError::Http(e.to_string()))?;
        // 404 means nobody submitted times for this episode.
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        if !resp.status().is_success() {
            return Err(AniSkipError::Status(resp.status().as_u16()));
        }
        let body: Response = resp
            .json()
            .await
            .map_err(|e| AniSkipError::Decode(e.to_string()))?;
        if !body.found {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for r in body.results {
            let kind = match r.skip_type.as_str() {
                "op" | "mixed-op" => SegmentKind::Intro,
                "ed" | "mixed-ed" => SegmentKind::Credits,
                "recap" => SegmentKind::Recap,
                _ => continue,
            };
            // Times submitted for a release of another length are scaled.
            let scale = if episode_length > 0.0 && r.episode_length > 0.0 {
                episode_length / r.episode_length
            } else {
                1.0
            };
            if !(0.95..=1.05).contains(&scale) {
                continue; // too different to trust
            }
            out.push(Segment::new(
                kind,
                r.interval.start_time * scale,
                r.interval.end_time * scale,
                SkipSource::AniSkip,
            ));
        }
        Ok(out)
    }
}
