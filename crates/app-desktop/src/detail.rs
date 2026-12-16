//! Title detail page: backdrop, description, actions, seasons and episodes
//! (series) and the streams list.
//!
//! Pure state (no Slint): commands in, [`DetailAction`]s out. `main.rs`
//! renders it into `DetailView` and feeds it meta / streams from the
//! network worker (or generated samples for the mock catalog).
//!
//! Focus lanes, top to bottom:
//! * [`LANE_TOP`]: the back button.
//! * [`LANE_ACTIONS`]: Play / Resume, My List, Watched.
//! * [`LANE_SEASONS`]: season chips (series only). Moving onto a chip shows
//!   that season's episodes.
//! * [`LANE_EPISODES`]: episode cards (series only). Activating one selects
//!   it and loads its streams.
//! * [`LANE_STREAMS`] and below: one lane per stream. Activating plays it.
//! * After the streams ([`Detail::extras_base`]): cast, trailers and "More
//!   like this", from the optional metadata providers (mp-meta). Their lane
//!   numbers move with the stream count.

use crate::catalog::{Episode, Item, Kind};
use crate::focus::{Focus, FocusModel, Move};
use crate::input::Command;

pub const LANE_TOP: usize = 0;
pub const LANE_ACTIONS: usize = 1;
pub const LANE_SEASONS: usize = 2;
pub const LANE_EPISODES: usize = 3;
pub const LANE_STREAMS: usize = 4;

/// Columns of the actions lane.
pub const ACT_PLAY: usize = 0;
pub const ACT_LIST: usize = 1;
pub const ACT_WATCHED: usize = 2;
/// Only when a trailer is known.
pub const ACT_TRAILER: usize = 3;
pub const ACTIONS: usize = 3;

/// Extra rows after the streams, as offsets from [`Detail::extras_base`].
pub const EXTRA_CAST: usize = 0;
pub const EXTRA_TRAILERS: usize = 1;
pub const EXTRA_SIMILAR: usize = 2;
pub const EXTRA_ROWS: usize = 3;

/// One episode of a series.
#[derive(Debug, Clone, PartialEq)]
pub struct DetailEpisode {
    pub season: u32,
    pub number: u32,
    pub title: String,
    pub overview: String,
    /// Add-on video id, used to ask for this episode's streams.
    pub video_id: Option<String>,
    pub thumb_url: Option<String>,
    pub released: Option<String>,
}

impl DetailEpisode {
    pub fn as_episode(&self) -> Episode {
        Episode {
            season: self.season,
            number: self.number,
            title: self.title.clone(),
        }
    }
}

/// One playable stream, already ranked.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamRow {
    /// The add-on that returned it.
    pub addon: String,
    /// The add-on's short name for the stream, e.g. "4K HDR".
    pub name: String,
    /// Longer description (often the file name and size), may span lines.
    pub detail: String,
    pub badges: Vec<String>,
    /// Direct URL, when the stream is a plain link.
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Load {
    Loading,
    Ready,
    Failed(String),
}

/// What activating something on the page asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub enum DetailAction {
    None,
    Close,
    Play {
        episode: Option<(u32, u32)>,
        stream: Option<usize>,
    },
    ToggleList,
    ToggleWatched,
    /// Ask for the streams of the selected episode (or the movie).
    LoadStreams,
    /// Play trailer `n` of [`Detail::extras`].
    PlayTrailer(usize),
    /// Open "More like this" title `n`.
    OpenSimilar(usize),
}

#[derive(Debug, Clone)]
pub struct Detail {
    pub item: u32,
    pub kind_series: bool,
    /// Watch progress (continue watching), 0..1.
    pub progress: Option<f32>,
    pub episodes: Vec<DetailEpisode>,
    /// Season numbers in display order (specials last).
    pub seasons: Vec<u32>,
    /// Index into `seasons` of the season shown.
    pub season: usize,
    /// Index into `episodes` of the selected episode.
    pub selected: Option<usize>,
    /// Episode to select once the episode list arrives.
    wanted: Option<(u32, u32)>,
    pub meta: Load,
    pub streams: Vec<StreamRow>,
    pub streams_load: Load,
    pub focus: FocusModel,
    /// Synopsis (from the catalog, replaced by the add-on's full meta).
    pub description: String,
    /// Add-on type and id of the title (none for the mock catalog).
    pub source: Option<(String, String)>,
    /// Ratings, cast, trailers... from the metadata providers the user
    /// enabled. `None` until they answer (or with none enabled).
    pub extras: Option<Box<mp_meta::Enrichment>>,
}

impl Detail {
    /// Open the page for `item`. `episode` preselects an episode (resume).
    pub fn new(item: &Item, episode: Option<(u32, u32)>, progress: Option<f32>) -> Self {
        let kind_series = matches!(item.kind, Kind::Series { .. });
        let mut focus = FocusModel::new(vec![1, ACTIONS, 0, 0]);
        focus.focus_at(LANE_ACTIONS, ACT_PLAY);
        Self {
            item: item.id,
            kind_series,
            progress,
            episodes: Vec::new(),
            seasons: Vec::new(),
            season: 0,
            selected: None,
            wanted: episode,
            meta: Load::Loading,
            streams: Vec::new(),
            streams_load: Load::Loading,
            focus,
            description: item.description.clone(),
            source: item.source.clone(),
            extras: None,
        }
    }

    /// The episode list arrived (empty for movies).
    pub fn set_episodes(&mut self, mut episodes: Vec<DetailEpisode>) {
        // Season order: 1, 2, ... then specials (season 0).
        episodes.sort_by_key(|e| (e.season == 0, e.season, e.number));
        let mut seasons: Vec<u32> = Vec::new();
        for e in &episodes {
            if !seasons.contains(&e.season) {
                seasons.push(e.season);
            }
        }
        if !episodes.is_empty() {
            self.kind_series = true;
        }
        let selected = self
            .wanted
            .and_then(|(s, n)| episodes.iter().position(|e| e.season == s && e.number == n))
            .or((!episodes.is_empty()).then_some(0));
        self.episodes = episodes;
        self.seasons = seasons;
        self.meta = Load::Ready;
        self.selected = selected;
        self.season = selected
            .and_then(|i| {
                self.seasons
                    .iter()
                    .position(|&s| s == self.episodes[i].season)
            })
            .unwrap_or(0);
        self.focus.set_len(
            LANE_SEASONS,
            if self.seasons.len() > 1 {
                self.seasons.len()
            } else {
                0
            },
        );
        self.focus.remember(LANE_SEASONS, self.season);
        self.refresh_episode_lane();
        if let Some(i) = selected {
            let col = self
                .season_episodes()
                .iter()
                .position(|&e| e == i)
                .unwrap_or(0);
            self.focus.remember(LANE_EPISODES, col);
        }
    }

    pub fn meta_failed(&mut self, why: String) {
        self.meta = Load::Failed(why);
    }

    /// Indexes into `episodes` of the season shown.
    pub fn season_episodes(&self) -> Vec<usize> {
        let Some(&s) = self.seasons.get(self.season) else {
            return Vec::new();
        };
        (0..self.episodes.len())
            .filter(|&i| self.episodes[i].season == s)
            .collect()
    }

    pub fn selected_episode(&self) -> Option<&DetailEpisode> {
        self.selected.and_then(|i| self.episodes.get(i))
    }

    fn refresh_episode_lane(&mut self) {
        let n = self.season_episodes().len();
        self.focus.set_len(LANE_EPISODES, n);
    }

    /// Streams arrived for the current selection.
    pub fn set_streams(&mut self, result: Result<Vec<StreamRow>, String>) {
        let old = self.streams.len();
        match result {
            Ok(rows) => {
                self.streams = rows;
                self.streams_load = Load::Ready;
            }
            Err(e) => {
                self.streams.clear();
                self.streams_load = Load::Failed(e);
            }
        }
        for i in 0..old.max(self.streams.len()) {
            self.focus
                .set_len(LANE_STREAMS + i, usize::from(i < self.streams.len()));
        }
        self.move_extra_lanes(LANE_STREAMS + old);
    }

    /// Load the streams again (after playback: "Last used" moved).
    pub fn reload_streams(&mut self) {
        self.clear_streams();
    }

    fn clear_streams(&mut self) {
        let old = self.streams.len();
        self.streams.clear();
        self.streams_load = Load::Loading;
        for i in 0..old {
            self.focus.set_len(LANE_STREAMS + i, 0);
        }
        self.move_extra_lanes(LANE_STREAMS + old);
    }

    /// First lane after the streams: the cast row.
    pub fn extras_base(&self) -> usize {
        LANE_STREAMS + self.streams.len()
    }

    fn extra_len(&self, row: usize) -> usize {
        let Some(e) = self.extras.as_deref() else {
            return 0;
        };
        match row {
            EXTRA_CAST => e.cast.len(),
            EXTRA_TRAILERS => e.trailers.len(),
            EXTRA_SIMILAR => e.similar.len(),
            _ => 0,
        }
    }

    /// Re-place the extra rows after the streams (their count changed).
    fn move_extra_lanes(&mut self, old_base: usize) {
        let base = self.extras_base();
        // Keep the focus on the same extra row when it moves.
        let focused_row = self
            .focus
            .focus()
            .filter(|f| f.lane >= old_base && f.lane < old_base + EXTRA_ROWS && old_base != base)
            .map(|f| (f.lane - old_base, f.col));
        // Old extra lanes now below the new ones are left over; those above
        // are stream lanes again (already sized by the caller).
        for row in 0..EXTRA_ROWS {
            if old_base + row >= base + EXTRA_ROWS {
                self.focus.set_len(old_base + row, 0);
            }
        }
        for row in 0..EXTRA_ROWS {
            self.focus.set_len(base + row, self.extra_len(row));
        }
        if let Some((row, col)) = focused_row {
            self.focus.focus_at(base + row, col);
        }
    }

    /// Enrichment arrived from the metadata providers.
    pub fn set_extras(&mut self, e: mp_meta::Enrichment) {
        // Provider overviews are localised and usually fuller.
        if let Some(o) = e.overview.as_ref().filter(|o| o.len() > 40) {
            self.description = o.clone();
        }
        let has_trailer = !e.trailers.is_empty();
        self.extras = Some(Box::new(e));
        self.focus
            .set_len(LANE_ACTIONS, ACTIONS + usize::from(has_trailer));
        let base = self.extras_base();
        self.move_extra_lanes(base);
    }

    /// Add-on meta arrived with a description: use it unless the metadata
    /// providers already gave a fuller one (they can answer first, from
    /// cache).
    pub fn set_addon_description(&mut self, desc: &str) {
        let extras_overview = self
            .extras
            .as_ref()
            .and_then(|e| e.overview.as_ref())
            .is_some_and(|o| o.len() > 40);
        if !extras_overview && !desc.trim().is_empty() {
            self.description = desc.to_owned();
        }
    }

    /// Which extra row (`EXTRA_*`) a lane is, if any.
    pub fn extra_row(&self, lane: usize) -> Option<usize> {
        lane.checked_sub(self.extras_base())
            .filter(|&r| r < EXTRA_ROWS)
    }

    /// Select an episode (index into `episodes`). Returns whether streams
    /// need loading.
    fn select(&mut self, i: usize) -> bool {
        if self.selected == Some(i) && self.streams_load != Load::Loading {
            return false;
        }
        self.selected = Some(i);
        self.clear_streams();
        true
    }

    pub fn command(&mut self, cmd: Command) -> (bool, DetailAction) {
        let action = match cmd {
            Command::Up => self.go(Move::Up),
            Command::Down => self.go(Move::Down),
            Command::Left => self.go(Move::Left),
            Command::Right => self.go(Move::Right),
            Command::Next => self.go(Move::Next),
            Command::Prev => self.go(Move::Prev),
            Command::Back => {
                // From deep in the page, first jump back to the actions.
                match self.focus.focus() {
                    Some(f) if f.lane > LANE_ACTIONS => {
                        self.focus.focus_at(LANE_ACTIONS, ACT_PLAY);
                        DetailAction::None
                    }
                    _ => DetailAction::Close,
                }
            }
            Command::Activate => self.activate(),
            Command::PlayPause => DetailAction::Play {
                episode: self.play_episode(),
                stream: None,
            },
            _ => return (false, DetailAction::None),
        };
        (true, action)
    }

    fn go(&mut self, m: Move) -> DetailAction {
        if self.focus.go(m) {
            self.on_focus_moved();
        }
        DetailAction::None
    }

    /// Season chips switch the episode list as soon as they get focus.
    fn on_focus_moved(&mut self) {
        if let Some(f) = self.focus.focus()
            && f.lane == LANE_SEASONS
            && f.col != self.season
        {
            self.season = f.col;
            self.focus.reset_memory(LANE_EPISODES);
            self.refresh_episode_lane();
        }
    }

    pub fn hover(&mut self, lane: usize, col: usize) {
        if self.focus.focus_at(lane, col) {
            self.on_focus_moved();
        }
    }

    pub fn click(&mut self, lane: usize, col: usize) -> DetailAction {
        self.hover(lane, col);
        self.activate()
    }

    fn play_episode(&self) -> Option<(u32, u32)> {
        self.selected_episode().map(|e| (e.season, e.number))
    }

    fn activate(&mut self) -> DetailAction {
        let Some(f) = self.focus.focus() else {
            return DetailAction::None;
        };
        match f.lane {
            LANE_TOP => DetailAction::Close,
            LANE_ACTIONS => match f.col {
                ACT_PLAY => DetailAction::Play {
                    episode: self.play_episode(),
                    stream: (!self.streams.is_empty()).then_some(0),
                },
                ACT_LIST => DetailAction::ToggleList,
                ACT_WATCHED => DetailAction::ToggleWatched,
                ACT_TRAILER => DetailAction::PlayTrailer(0),
                _ => DetailAction::None,
            },
            LANE_SEASONS => {
                // Already switched on focus; jump down to the episodes.
                self.focus.go(Move::Down);
                DetailAction::None
            }
            LANE_EPISODES => {
                let Some(&i) = self.season_episodes().get(f.col) else {
                    return DetailAction::None;
                };
                if self.select(i) {
                    DetailAction::LoadStreams
                } else if !self.streams.is_empty() {
                    // Selected again with streams shown: go to them.
                    self.focus.focus_at(LANE_STREAMS, 0);
                    DetailAction::None
                } else {
                    DetailAction::None
                }
            }
            lane => match self.extra_row(lane) {
                Some(EXTRA_TRAILERS) => DetailAction::PlayTrailer(f.col),
                Some(EXTRA_SIMILAR) => DetailAction::OpenSimilar(f.col),
                Some(_) => DetailAction::None,
                None => DetailAction::Play {
                    episode: self.play_episode(),
                    stream: Some(lane - LANE_STREAMS),
                },
            },
        }
    }

    /// Label of the primary button.
    pub fn play_label(&self) -> String {
        match (self.selected_episode(), self.progress) {
            (Some(e), Some(_)) => format!("Resume S{} E{}", e.season, e.number),
            (Some(e), None) => format!("Play S{} E{}", e.season, e.number),
            (None, Some(_)) => "Resume".to_owned(),
            (None, None) => "Play".to_owned(),
        }
    }

    /// Focus for rendering.
    pub fn focused(&self) -> Focus {
        self.focus.focus().unwrap_or_default()
    }
}

/// Sample streams for the mock catalog: clearly labelled, deterministic.
pub fn sample_streams(item: u32, episode: Option<(u32, u32)>) -> Vec<StreamRow> {
    let seed = item as usize * 31 + episode.map_or(0, |(s, n)| s as usize * 7 + n as usize);
    let variants: [(&str, &[&str], f32); 6] = [
        ("4K HDR", &["4K", "HDR10", "HEVC", "Atmos", "7.1"], 18.4),
        ("4K DV", &["4K", "DV", "HEVC", "DD+", "5.1"], 15.9),
        ("1080p", &["1080p", "HEVC", "DD+", "5.1"], 6.2),
        ("1080p", &["1080p", "H.264", "AAC", "2.0"], 3.4),
        ("720p", &["720p", "H.264", "AAC", "2.0"], 1.6),
        ("480p", &["480p", "H.264", "AAC", "2.0"], 0.7),
    ];
    let addons = ["Sample source A", "Sample source B"];
    let n = 4 + seed % 3;
    (0..n)
        .map(|i| {
            let (name, badges, gb) = variants[(i + seed % 2) % variants.len()];
            let size = gb * (0.85 + ((seed + i * 13) % 30) as f32 / 100.0);
            let mut badges: Vec<String> = badges.iter().map(|b| (*b).to_owned()).collect();
            badges.insert(badges.len().min(3), format!("{size:.1} GB"));
            StreamRow {
                addon: addons[(seed + i) % 2].to_owned(),
                name: name.to_owned(),
                detail: format!("Sample stream {} · for layout only", i + 1),
                badges,
                url: None,
            }
        })
        .collect()
}

/// Mock episode list with generated overviews.
pub fn sample_episodes(item: &Item) -> Vec<DetailEpisode> {
    crate::catalog::episodes(item)
        .into_iter()
        .map(|e| DetailEpisode {
            overview: format!(
                "Episode {} of season {}. A sample synopsis, shown for layout only.",
                e.number, e.season
            ),
            season: e.season,
            number: e.number,
            title: e.title,
            video_id: None,
            thumb_url: None,
            released: None,
        })
        .collect()
}

/// Episodes from an add-on's meta `videos`.
pub fn episodes_from_meta(meta: &mp_core::addons::MetaItem) -> Vec<DetailEpisode> {
    meta.videos
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let season = v.season.unwrap_or(1);
            let number = v.episode.unwrap_or(i as u32 + 1);
            DetailEpisode {
                season,
                number,
                title: v
                    .title
                    .clone()
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| format!("Episode {number}")),
                overview: v.overview.clone().unwrap_or_default(),
                video_id: Some(v.id.clone()),
                thumb_url: v.thumbnail.clone().filter(|u| u.starts_with("http")),
                released: v
                    .released
                    .as_deref()
                    .and_then(|r| r.get(..10))
                    .map(str::to_owned),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;

    fn series() -> Detail {
        let c = catalog::mock();
        let item = c.item(4).unwrap(); // 3 seasons
        let mut d = Detail::new(item, Some((2, 5)), Some(0.7));
        d.set_episodes(sample_episodes(item));
        d
    }

    #[test]
    fn resume_episode_is_preselected_and_its_season_shown() {
        let d = series();
        assert_eq!(d.seasons, vec![1, 2, 3]);
        assert_eq!(d.season, 1);
        let e = d.selected_episode().unwrap();
        assert_eq!((e.season, e.number), (2, 5));
        assert_eq!(d.play_label(), "Resume S2 E5");
        assert_eq!(
            d.focus.focus(),
            Some(Focus::new(LANE_ACTIONS, ACT_PLAY)),
            "focus starts on Play"
        );
        assert_eq!(d.focus.len(LANE_SEASONS), 3);
        assert_eq!(d.focus.len(LANE_EPISODES), 8);
    }

    #[test]
    fn focusing_a_season_chip_switches_episodes() {
        let mut d = series();
        d.command(Command::Down); // seasons, remembered on season 2
        assert_eq!(d.focused(), Focus::new(LANE_SEASONS, 1));
        d.command(Command::Right);
        assert_eq!(d.season, 2);
        d.command(Command::Down);
        assert_eq!(
            d.focused(),
            Focus::new(LANE_EPISODES, 0),
            "new season starts at its first episode"
        );
    }

    #[test]
    fn activating_an_episode_loads_streams_then_reaches_them() {
        let mut d = series();
        d.set_streams(Ok(sample_streams(4, Some((2, 5)))));
        d.focus.focus_at(LANE_EPISODES, 2);
        assert_eq!(d.command(Command::Activate).1, DetailAction::LoadStreams);
        assert_eq!(d.streams_load, Load::Loading);
        assert!(d.streams.is_empty());
        assert_eq!(d.focus.len(LANE_STREAMS), 0, "stream lanes are emptied");
        let n = sample_streams(4, Some((2, 3))).len();
        d.set_streams(Ok(sample_streams(4, Some((2, 3)))));
        assert_eq!(d.focus.len(LANE_STREAMS + n - 1), 1);
        // Activating the same episode again jumps to its streams.
        assert_eq!(d.command(Command::Activate).1, DetailAction::None);
        assert_eq!(d.focused(), Focus::new(LANE_STREAMS, 0));
        assert_eq!(
            d.command(Command::Activate).1,
            DetailAction::Play {
                episode: Some((2, 3)),
                stream: Some(0)
            }
        );
    }

    #[test]
    fn back_climbs_to_actions_then_closes() {
        let mut d = series();
        d.focus.focus_at(LANE_EPISODES, 3);
        assert_eq!(d.command(Command::Back).1, DetailAction::None);
        assert_eq!(d.focused(), Focus::new(LANE_ACTIONS, ACT_PLAY));
        assert_eq!(d.command(Command::Back).1, DetailAction::Close);
    }

    fn extras() -> mp_meta::Enrichment {
        let person = |n: &str| mp_meta::CastMember {
            name: n.into(),
            character: None,
            photo: None,
            tmdb_id: None,
        };
        mp_meta::Enrichment {
            overview: Some(
                "A much fuller overview from the metadata provider, in the user's language.".into(),
            ),
            cast: vec![person("A"), person("B"), person("C")],
            trailers: vec![mp_meta::Trailer {
                name: "Trailer".into(),
                site: mp_meta::VideoSite::YouTube,
                key: "k".into(),
                kind: "Trailer".into(),
                official: true,
                language: None,
            }],
            similar: vec![mp_meta::SimilarTitle {
                tmdb_id: 1,
                kind: mp_meta::MediaKind::Movie,
                name: "Other".into(),
                year: None,
                poster: None,
                backdrop: None,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn extras_follow_the_streams() {
        let c = catalog::mock();
        let mut d = Detail::new(c.item(2).unwrap(), None, None);
        d.set_episodes(Vec::new());
        d.set_extras(extras());
        assert!(d.description.starts_with("A much fuller"));
        assert_eq!(d.focus.len(LANE_ACTIONS), ACTIONS + 1, "Trailer button");
        // No streams yet: extras start right after the actions.
        assert_eq!(d.extras_base(), LANE_STREAMS);
        assert_eq!(d.focus.len(LANE_STREAMS + EXTRA_CAST), 3);

        // Focus the trailers row, then streams arrive: it moves down.
        d.focus.focus_at(LANE_STREAMS + EXTRA_TRAILERS, 0);
        let n = sample_streams(2, None).len();
        d.set_streams(Ok(sample_streams(2, None)));
        assert_eq!(d.extras_base(), LANE_STREAMS + n);
        assert_eq!(d.focus.len(LANE_STREAMS), 1, "stream lane");
        assert_eq!(d.focus.len(d.extras_base() + EXTRA_CAST), 3);
        assert_eq!(d.focus.len(d.extras_base() + EXTRA_SIMILAR), 1);
        assert_eq!(
            d.focused(),
            Focus::new(d.extras_base() + EXTRA_TRAILERS, 0),
            "focus stays on the trailers row"
        );
        assert_eq!(d.command(Command::Activate).1, DetailAction::PlayTrailer(0));
        d.command(Command::Down);
        assert_eq!(d.command(Command::Activate).1, DetailAction::OpenSimilar(0));

        // Trailer button.
        d.focus.focus_at(LANE_ACTIONS, ACT_TRAILER);
        assert_eq!(d.command(Command::Activate).1, DetailAction::PlayTrailer(0));
        // Last stream: Down reaches the cast.
        d.focus.focus_at(LANE_STREAMS + n - 1, 0);
        d.command(Command::Down);
        assert_eq!(d.focused(), Focus::new(d.extras_base() + EXTRA_CAST, 0));
    }

    #[test]
    fn movie_has_no_season_or_episode_lanes() {
        let c = catalog::mock();
        let mut d = Detail::new(c.item(2).unwrap(), None, None);
        d.set_episodes(Vec::new());
        d.set_streams(Ok(sample_streams(2, None)));
        assert_eq!(d.focus.len(LANE_SEASONS), 0);
        assert_eq!(d.focus.len(LANE_EPISODES), 0);
        d.command(Command::Down);
        assert_eq!(
            d.focused(),
            Focus::new(LANE_STREAMS, 0),
            "Down from the actions reaches the streams"
        );
        assert_eq!(d.play_label(), "Play");
    }
}
