use serde::{Deserialize, Serialize};

/// Played this far (as a fraction of the duration) counts as watched.
pub const WATCHED_THRESHOLD: f64 = 0.90;
/// Positions before this are not worth resuming from.
pub const MIN_RESUME_MS: i64 = 60_000;

/// What we keep about a movie or series, enough to draw a poster card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemMeta {
    /// Add-on protocol id, usually an IMDb id such as `tt0111161`.
    pub id: String,
    /// Protocol type: `movie`, `series`, `channel`, `tv`...
    pub kind: String,
    pub name: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    /// `releaseInfo`, e.g. `2010` or `2008-2013`.
    pub year: Option<String>,
}

impl ItemMeta {
    pub fn new(id: impl Into<String>, kind: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
            name: name.into(),
            poster: None,
            background: None,
            year: None,
        }
    }

    pub fn is_series(&self) -> bool {
        self.kind == "series"
    }
}

impl From<&mp_addons::MetaPreview> for ItemMeta {
    fn from(m: &mp_addons::MetaPreview) -> Self {
        Self {
            id: m.id.clone(),
            kind: m.type_.clone(),
            name: m.name.clone(),
            poster: m.poster.clone(),
            background: None,
            year: m.release_info.clone(),
        }
    }
}

impl From<&mp_addons::MetaItem> for ItemMeta {
    fn from(m: &mp_addons::MetaItem) -> Self {
        Self {
            id: m.id.clone(),
            kind: m.type_.clone(),
            name: m.name.clone(),
            poster: m.poster.clone(),
            background: m.background.clone(),
            year: m.release_info.clone(),
        }
    }
}

/// An item as stored, with its library state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub meta: ItemMeta,
    pub in_library: bool,
    /// When it was added to the library.
    pub added_at: Option<i64>,
    pub updated_at: i64,
}

/// Which video of an item: the movie itself, or one episode.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct VideoRef {
    /// Protocol video id: the item id for a movie, `tt123:1:2` for an episode.
    pub video_id: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
}

impl VideoRef {
    /// A movie (the video id is the item id).
    pub fn movie(item_id: impl Into<String>) -> Self {
        Self {
            video_id: item_id.into(),
            season: None,
            episode: None,
        }
    }

    /// An episode with the usual `id:season:episode` video id.
    pub fn episode(item_id: &str, season: u32, episode: u32) -> Self {
        Self {
            video_id: format!("{item_id}:{season}:{episode}"),
            season: Some(season),
            episode: Some(episode),
        }
    }
}

/// A resume point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub item_id: String,
    pub video: VideoRef,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub updated_at: i64,
}

impl Progress {
    pub fn fraction(&self) -> f64 {
        if self.duration_ms <= 0 {
            0.0
        } else {
            (self.position_ms as f64 / self.duration_ms as f64).clamp(0.0, 1.0)
        }
    }

    /// Where to resume once the player knows the real duration. Progress
    /// imported from elsewhere only knows a fraction (see
    /// [`REMOTE_PROGRESS_SCALE`]), so it is scaled to the real duration
    /// whenever the stored duration does not match it.
    pub fn resume_ms(&self, actual_duration_ms: i64) -> i64 {
        if actual_duration_ms <= 0 || (self.duration_ms - actual_duration_ms).abs() <= 2_000 {
            self.position_ms
        } else {
            (self.fraction() * actual_duration_ms as f64) as i64
        }
    }
}

/// Duration stored for progress imported as a bare fraction (e.g. from
/// Trakt, which only reports a percentage). Positions are parts per million.
pub const REMOTE_PROGRESS_SCALE: i64 = 1_000_000;

/// A watched video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watched {
    pub item_id: String,
    pub video: VideoRef,
    /// Last time it was watched.
    pub watched_at: i64,
    pub plays: u32,
}

/// What [`crate::Library::report_progress`] did with a position report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressOutcome {
    /// Saved as a resume point.
    Saved,
    /// Past the watched threshold: marked watched, resume point cleared.
    MarkedWatched,
    /// Too early to be worth resuming; any old resume point was cleared.
    Ignored,
}

/// A row of the continue-watching shelf.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContinueWatching {
    pub item: ItemMeta,
    pub kind: ContinueKind,
    /// When this was last active, for sorting.
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ContinueKind {
    /// Partly watched: resume from the progress.
    Resume(Progress),
    /// A series whose latest activity was finishing this episode; the UI
    /// finds the next one with [`crate::next_episode`].
    NextUp { after: VideoRef },
}

/// A series the user follows: watched at least one episode of, or saved to
/// their library. Smart continue watching and the calendar start here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FollowedSeries {
    pub item: ItemMeta,
    /// The latest finished episode, with when it was finished.
    pub last: Option<(VideoRef, i64)>,
    /// Removed from continue watching at this time.
    pub dismissed_at: Option<i64>,
    pub in_library: bool,
}

/// Library listing order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibrarySort {
    #[default]
    RecentlyAdded,
    Name,
    /// Most recently watched or played first.
    LastWatched,
}
