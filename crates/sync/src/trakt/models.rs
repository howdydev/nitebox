//! The parts of Trakt's JSON this crate reads and writes.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ids {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trakt: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imdb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tvdb: Option<u64>,
}

impl Ids {
    pub fn imdb(id: impl Into<String>) -> Self {
        Self {
            imdb: Some(id.into()),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Movie {
    pub title: Option<String>,
    pub year: Option<u32>,
    pub ids: Ids,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Show {
    pub title: Option<String>,
    pub year: Option<u32>,
    pub ids: Ids,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Episode {
    pub season: u32,
    pub number: u32,
    pub title: Option<String>,
    #[serde(default)]
    pub ids: Ids,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WatchedMovie {
    pub plays: u32,
    pub last_watched_at: String,
    pub movie: Movie,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WatchedShow {
    pub plays: u32,
    pub last_watched_at: String,
    pub show: Show,
    /// Only with `extended=progress`.
    #[serde(default)]
    pub seasons: Vec<WatchedSeason>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WatchedSeason {
    pub number: u32,
    #[serde(default)]
    pub episodes: Vec<WatchedEpisode>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WatchedEpisode {
    pub number: u32,
    pub plays: u32,
    pub last_watched_at: String,
}

/// A paused item from `/sync/playback`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Playback {
    /// Percent, 0 to 100.
    pub progress: f64,
    pub paused_at: String,
    pub id: u64,
    #[serde(rename = "type")]
    pub kind: String,
    pub movie: Option<Movie>,
    pub episode: Option<Episode>,
    pub show: Option<Show>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityGroup {
    pub watched_at: Option<String>,
    pub paused_at: Option<String>,
}

/// `/sync/last_activities`: compared between syncs to skip unchanged parts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastActivities {
    pub all: Option<String>,
    #[serde(default)]
    pub movies: ActivityGroup,
    #[serde(default)]
    pub episodes: ActivityGroup,
}

/// Result counts of `/sync/history`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct HistoryCounts {
    #[serde(default)]
    pub movies: u32,
    #[serde(default)]
    pub episodes: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct HistoryResult {
    #[serde(default)]
    pub added: HistoryCounts,
}
