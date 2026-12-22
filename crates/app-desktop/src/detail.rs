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
//! * After the episodes ([`Detail::extras_base`]): cast, trailers and "More
//!   like this", from the optional metadata providers (mp-meta), then
//!   community reviews. Activating a review opens it in a reader over the
//!   page: Up / Down scroll it, Back or Activate closes it.
//!
//! Sources are not on the page: Play (or picking an episode) opens the
//! source picker, a modal over the page. While it is open, Up / Down move
//! through the sources, Activate plays one and Back closes it. Its rows use
//! lanes [`LANE_PICKER`]` + i` in the detail focus scope (for the pointer).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::catalog::{Episode, Item, Kind};
use crate::focus::{Focus, FocusModel, Move};
use crate::input::Command;

pub const LANE_TOP: usize = 0;
pub const LANE_ACTIONS: usize = 1;
pub const LANE_SEASONS: usize = 2;
pub const LANE_EPISODES: usize = 3;
pub const LANE_STREAMS: usize = 4;
/// Source picker rows (lane `LANE_PICKER + i`); clicking
/// [`LANE_PICKER_CLOSE`] (the scrim or the close button) closes it.
pub const LANE_PICKER: usize = 1000;
pub const LANE_PICKER_CLOSE: usize = 999;
/// Filter chips above the picker's rows (lane `LANE_CHIPS + i`).
pub const LANE_CHIPS: usize = 2000;

/// A filter chip in the source picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chip {
    /// "4K", "1080p", "720p", "SD": one at a time.
    Quality(&'static str),
    Hdr,
    DolbyVision,
    Hevc,
    Av1,
    Cached,
    /// Sources of one add-on (index into the add-on names).
    Addon(usize),
    /// On: also show sources in languages other than the user's audio
    /// languages (hidden by default).
    AllLanguages,
}

const QUALITIES: [&str; 4] = ["4K", "1080p", "720p", "SD"];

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
/// Last, so reviews arriving late don't move anything.
pub const EXTRA_REVIEWS: usize = 3;
pub const EXTRA_ROWS: usize = 4;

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
#[derive(Debug, Clone, PartialEq, Default)]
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
    /// Structured details for the source picker.
    pub info: StreamInfo,
}

/// What the source picker shows for one stream, already split up.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StreamInfo {
    /// "4K", "1080p"... empty when unknown.
    pub resolution: String,
    /// Release or file name (first line of the add-on's text).
    pub release: String,
    /// Video format: HDR flavours, then the codec.
    pub video: Vec<String>,
    /// Audio format and channels.
    pub audio: Vec<String>,
    /// "12.3 GB", empty when unknown.
    pub size: String,
    pub seeders: Option<u32>,
    /// Where the add-on found it (e.g. a tracker name), when it says.
    pub origin: String,
    /// How it plays: the debrid service name, "P2P" or "Direct".
    pub route: String,
    pub cached: bool,
    pub last_used: bool,
    /// Clearly in none of the user's audio languages (hidden unless
    /// "All languages" is on).
    pub other_language: bool,
}

impl StreamInfo {
    /// Seeders and origin from add-on text like
    /// "Name.mkv\n👤 45 💾 2.1 GB ⚙️ ThePirateBay".
    pub fn parse_text(&mut self, text: &str) {
        if let Some(rest) = text.split('👤').nth(1) {
            let digits: String = rest
                .trim_start()
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            self.seeders = digits.parse().ok();
        }
        if let Some(rest) = text.split('⚙').nth(1) {
            let origin = rest
                .trim_start_matches(['\u{fe0f}', ' ', ':'])
                .lines()
                .next()
                .unwrap_or("")
                .trim();
            self.origin = origin.to_owned();
        }
    }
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
    /// Mark the selected episode watched or not.
    ToggleEpisodeWatched,
    /// Mark every episode of the season shown watched (`true`) or not.
    SetSeasonWatched(bool),
    /// Ask for the streams of the selected episode (or the movie).
    LoadStreams,
    /// Play trailer `n` of [`Detail::extras`].
    PlayTrailer(usize),
    /// Open "More like this" title `n`.
    OpenSimilar(usize),
    /// Cast member `n`: their films and series in Discover.
    OpenPerson(usize),
    /// The ⋯ menu of episode `index` (into [`Detail::episodes`]): the card's
    /// button or right-click (`at_pointer`), or the Menu key.
    EpisodeMenu {
        index: usize,
        at_pointer: bool,
    },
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
    /// Community reviews (empty until they arrive, or when there are none).
    pub reviews: Vec<crate::reviews::Review>,
    /// The review open in the reader.
    review_open: Option<usize>,
    /// Counts Down (+1) and Up (-1) presses in the reader; the page scrolls
    /// the text by each change.
    pub review_nudge: i32,
    /// Source picker: open, and the highlighted source.
    pub picker_open: bool,
    pub picker_sel: usize,
    /// How many sources the picker shows so far (more load on scroll).
    pub picker_limit: usize,
    /// Indexes into `streams` that pass the filters, in order.
    pub visible: Vec<usize>,
    /// Filter chips offered (only ones that match some source) and which
    /// are on.
    pub chips: Vec<Chip>,
    pub chips_on: Vec<Chip>,
    /// Add-on names, for `Chip::Addon`.
    pub chip_addons: Vec<String>,
    /// How many sources are hidden for being in another language.
    lang_hidden: usize,
    /// Keyboard focus is on chip `i` (instead of a source row).
    pub picker_chip: Option<usize>,
    /// The picker was opened for an episode of a series: once its sources
    /// are in, play the one used last for this series (skip the picker).
    auto_pick: bool,
    /// The episode just played here: Play on it again opens the picker
    /// (its source may have been the bad one).
    just_played: Option<(u32, u32)>,
    /// Bumped whenever `streams` changes, so the UI rebuilds rows only then.
    pub streams_version: u64,
    /// Watched episodes (season, number), from the library.
    pub ep_watched: HashSet<(u32, u32)>,
    /// Resume points of episodes, 0..1.
    pub ep_progress: HashMap<(u32, u32), f32>,
    /// The page shows a skeleton until its details, logo and backdrop are
    /// in (or `REVEAL_TIMEOUT` passes), then everything at once, so nothing
    /// jumps around as late art lands.
    pub revealed: bool,
    pub opened: Instant,
    /// The metadata providers answered (or there are none).
    pub extras_done: bool,
    /// A backdrop is on its way (the catalog or add-on named one).
    pub backdrop_expected: bool,
}

/// Longest the page waits for its art before showing anyway.
pub const REVEAL_TIMEOUT: Duration = Duration::from_millis(2500);

/// Sources the picker shows at first, and how many more load at a time.
pub const PICKER_BATCH: usize = 24;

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
            reviews: Vec::new(),
            review_open: None,
            review_nudge: 0,
            picker_open: false,
            picker_sel: 0,
            picker_limit: PICKER_BATCH,
            streams_version: 0,
            visible: Vec::new(),
            chips: Vec::new(),
            chips_on: Vec::new(),
            chip_addons: Vec::new(),
            lang_hidden: 0,
            picker_chip: None,
            auto_pick: false,
            just_played: None,
            ep_watched: HashSet::new(),
            ep_progress: HashMap::new(),
            revealed: false,
            opened: Instant::now(),
            extras_done: item.source.is_none(),
            backdrop_expected: item.backdrop_url.is_some(),
        }
    }

    /// Whether the page can be shown: the add-on meta and the extras have
    /// answered, and the logo and backdrop they name are loaded. Once true
    /// it stays true.
    pub fn check_ready(&mut self, has_backdrop: bool, has_logo: bool) -> bool {
        if !self.revealed {
            let meta = self.meta != Load::Loading;
            let logo = has_logo || !self.extras.as_ref().is_some_and(|e| e.logo.is_some());
            let backdrop = has_backdrop || !self.backdrop_expected;
            self.revealed = (meta && self.extras_done && logo && backdrop)
                || self.opened.elapsed() >= REVEAL_TIMEOUT;
        }
        self.revealed
    }

    /// Whether every episode of the season shown is watched.
    pub fn season_all_watched(&self) -> bool {
        let eps = self.season_episodes();
        !eps.is_empty()
            && eps.iter().all(|&i| {
                let e = &self.episodes[i];
                self.ep_watched.contains(&(e.season, e.number))
            })
    }

    /// Whether the selected episode is watched.
    pub fn episode_watched(&self) -> Option<bool> {
        self.selected_episode()
            .map(|e| self.ep_watched.contains(&(e.season, e.number)))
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
        // Season chips, then "Mark season watched".
        self.focus.set_len(
            LANE_SEASONS,
            if self.seasons.is_empty() {
                0
            } else {
                self.seasons.len() + 1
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
        self.picker_sel = 0;
        self.picker_limit = PICKER_BATCH;
        self.streams_version += 1;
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
        self.build_chips();
        self.apply_filters();
    }

    fn quality_of(r: &StreamRow) -> &'static str {
        match r.info.resolution.as_str() {
            "4K" | "2160p" => "4K",
            "1080p" => "1080p",
            "720p" => "720p",
            _ => "SD",
        }
    }

    fn chip_matches(&self, c: Chip, r: &StreamRow) -> bool {
        let video = |l: &str| r.info.video.iter().any(|v| v.eq_ignore_ascii_case(l));
        match c {
            Chip::Quality(q) => Self::quality_of(r) == q,
            Chip::Hdr => r
                .info
                .video
                .iter()
                .any(|v| v.starts_with("HDR") || v == "DV"),
            Chip::DolbyVision => video("DV"),
            Chip::Hevc => video("HEVC"),
            Chip::Av1 => video("AV1"),
            Chip::Cached => r.info.cached,
            Chip::Addon(i) => self.chip_addons.get(i).is_some_and(|a| *a == r.addon),
            Chip::AllLanguages => true,
        }
    }

    /// Chips that match at least one source (and not all of them, except
    /// qualities, which read as a summary).
    fn build_chips(&mut self) {
        let mut addons: Vec<String> = Vec::new();
        for r in &self.streams {
            if !addons.contains(&r.addon) {
                addons.push(r.addon.clone());
            }
        }
        self.chip_addons = addons;
        let mut all: Vec<Chip> = QUALITIES.iter().map(|q| Chip::Quality(q)).collect();
        all.extend([
            Chip::Hdr,
            Chip::DolbyVision,
            Chip::Hevc,
            Chip::Av1,
            Chip::Cached,
        ]);
        if self.chip_addons.len() > 1 {
            all.extend((0..self.chip_addons.len()).map(Chip::Addon));
        }
        let n = self.streams.len();
        self.chips = all
            .into_iter()
            .filter(|&c| {
                let m = self
                    .streams
                    .iter()
                    .filter(|r| self.chip_matches(c, r))
                    .count();
                m > 0 && (m < n || matches!(c, Chip::Quality(_)))
            })
            .collect();
        // Other-language sources are hidden, unless that would hide all.
        let other = self
            .streams
            .iter()
            .filter(|r| r.info.other_language)
            .count();
        self.lang_hidden = if other < n { other } else { 0 };
        if self.lang_hidden > 0 {
            self.chips.push(Chip::AllLanguages);
        }
        self.chips_on.retain(|c| self.chips.contains(c));
        self.picker_chip = None;
    }

    fn apply_filters(&mut self) {
        let hide_langs = self.lang_hidden > 0 && !self.chips_on.contains(&Chip::AllLanguages);
        self.visible = (0..self.streams.len())
            .filter(|&i| {
                let r = &self.streams[i];
                !(hide_langs && r.info.other_language)
                    && self.chips_on.iter().all(|&c| self.chip_matches(c, r))
            })
            .collect();
        self.picker_sel = 0;
        self.picker_limit = PICKER_BATCH;
        self.streams_version += 1;
    }

    /// Turn a filter chip on or off (one quality at a time).
    pub fn toggle_chip(&mut self, i: usize) {
        let Some(&c) = self.chips.get(i) else {
            return;
        };
        if let Some(pos) = self.chips_on.iter().position(|&x| x == c) {
            self.chips_on.remove(pos);
        } else {
            if matches!(c, Chip::Quality(_)) {
                self.chips_on.retain(|x| !matches!(x, Chip::Quality(_)));
            }
            self.chips_on.push(c);
        }
        self.apply_filters();
    }

    /// A chip's label.
    pub fn chip_label(&self, c: Chip) -> String {
        match c {
            Chip::Quality(q) => q.to_owned(),
            Chip::Hdr => "HDR".into(),
            Chip::DolbyVision => "Dolby Vision".into(),
            Chip::Hevc => "HEVC".into(),
            Chip::Av1 => "AV1".into(),
            Chip::Cached => "Cached".into(),
            Chip::Addon(i) => self.chip_addons.get(i).cloned().unwrap_or_default(),
            Chip::AllLanguages => format!("All languages (+{})", self.lang_hidden),
        }
    }

    /// Load the streams again (after playback: "Last used" moved).
    pub fn reload_streams(&mut self) {
        self.clear_streams();
    }

    fn clear_streams(&mut self) {
        self.streams.clear();
        self.streams_load = Load::Loading;
        self.visible.clear();
        self.chips.clear();
        self.picker_chip = None;
        self.picker_sel = 0;
        self.picker_limit = PICKER_BATCH;
        self.streams_version += 1;
    }

    /// Show the next batch of sources (scrolled near the end).
    pub fn picker_more(&mut self) -> bool {
        if self.picker_limit >= self.visible.len() {
            return false;
        }
        self.picker_limit += PICKER_BATCH;
        true
    }

    /// The sources the picker shows now.
    pub fn picker_rows(&self) -> impl Iterator<Item = &StreamRow> {
        self.visible
            .iter()
            .take(self.picker_limit)
            .map(|&i| &self.streams[i])
    }

    /// How many sources pass the filters.
    pub fn picker_count(&self) -> usize {
        self.visible.len()
    }

    /// First lane after the episodes: the cast row.
    pub fn extras_base(&self) -> usize {
        LANE_STREAMS
    }

    /// Open the source picker for the selected episode (or the movie).
    fn open_picker(&mut self) {
        self.picker_open = true;
        self.picker_sel = 0;
        self.picker_chip = None;
        // Series: the next episode plays from the same source as last time
        // when there is one (the player's Sources panel can still switch).
        let ep = self.selected_episode().map(|e| (e.season, e.number));
        self.auto_pick = self.kind_series && ep.is_some() && ep != self.just_played;
    }

    /// Back from the player, which was on episode `ep`: select it (autoplay
    /// may have moved on) and don't auto-play its source again.
    pub fn after_playback(&mut self, ep: Option<(u32, u32)>) {
        self.just_played = ep;
        let Some((season, number)) = ep else { return };
        if let Some(i) = self
            .episodes
            .iter()
            .position(|e| e.season == season && e.number == number)
        {
            self.selected = Some(i);
            if let Some(si) = self.seasons.iter().position(|&x| x == season) {
                self.season = si;
            }
            self.refresh_episode_lane();
        }
    }

    /// "Change source" in the player: the picker, never an automatic pick.
    pub fn change_source(&mut self) {
        self.open_picker();
        self.auto_pick = false;
    }

    pub fn close_picker(&mut self) {
        self.picker_open = false;
        self.auto_pick = false;
    }

    /// Once the sources of an episode are in: play the source marked
    /// "Last used" right away. `None` (the picker stays open) while
    /// loading, or when no source matches the one used last.
    pub fn take_auto_pick(&mut self) -> Option<DetailAction> {
        if !self.auto_pick || !self.picker_open || self.streams_load == Load::Loading {
            return None;
        }
        self.auto_pick = false;
        let i = self.streams.iter().position(|r| r.info.last_used)?;
        Some(DetailAction::Play {
            episode: self.play_episode(),
            stream: Some(i),
        })
    }

    fn picker_command(&mut self, cmd: Command) -> DetailAction {
        let n = self.visible.len();
        if let Some(c) = self.picker_chip {
            match cmd {
                Command::Left | Command::Prev => self.picker_chip = Some(c.saturating_sub(1)),
                Command::Right | Command::Next => {
                    self.picker_chip = Some((c + 1).min(self.chips.len().saturating_sub(1)))
                }
                Command::Down if n > 0 => self.picker_chip = None,
                Command::Activate => self.toggle_chip(c),
                Command::Back => self.close_picker(),
                _ => {}
            }
            return DetailAction::None;
        }
        match cmd {
            Command::Up | Command::Prev => {
                if self.picker_sel == 0 && !self.chips.is_empty() {
                    self.picker_chip = Some(0);
                }
                self.picker_sel = self.picker_sel.saturating_sub(1);
                DetailAction::None
            }
            Command::Down | Command::Next => {
                if self.picker_sel + 1 < n {
                    self.picker_sel += 1;
                }
                // Keep a few loaded rows below the highlight.
                if self.picker_sel + 4 >= self.picker_limit {
                    self.picker_more();
                }
                DetailAction::None
            }
            Command::Back => {
                self.close_picker();
                DetailAction::None
            }
            Command::Activate | Command::PlayPause if self.picker_sel < n => DetailAction::Play {
                episode: self.play_episode(),
                stream: Some(self.visible[self.picker_sel]),
            },
            _ => DetailAction::None,
        }
    }

    fn extra_len(&self, row: usize) -> usize {
        if row == EXTRA_REVIEWS {
            return self.reviews.len();
        }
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
    pub fn set_extras(&mut self, mut e: mp_meta::Enrichment) {
        self.extras_done = true;
        // No trailers on Android TV: YouTube won't serve them to the app.
        if cfg!(target_os = "android") {
            e.trailers.clear();
        }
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

    /// Community reviews arrived.
    pub fn set_reviews(&mut self, reviews: Vec<crate::reviews::Review>) {
        self.reviews = reviews;
        self.review_open = None;
        let lane = self.extras_base() + EXTRA_REVIEWS;
        self.focus.set_len(lane, self.reviews.len());
    }

    /// The review shown in the reader, if it is open.
    pub fn open_review(&self) -> Option<&crate::reviews::Review> {
        self.review_open.and_then(|i| self.reviews.get(i))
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
        if self.picker_open {
            return match cmd {
                Command::Up
                | Command::Down
                | Command::Left
                | Command::Right
                | Command::Next
                | Command::Prev
                | Command::Back
                | Command::Activate
                | Command::PlayPause => (true, self.picker_command(cmd)),
                _ => (false, DetailAction::None),
            };
        }
        if self.review_open.is_some() {
            match cmd {
                Command::Up => self.review_nudge -= 1,
                Command::Down => self.review_nudge += 1,
                Command::Back | Command::Activate => self.review_open = None,
                // Nothing on the page under the reader reacts.
                Command::Left
                | Command::Right
                | Command::Next
                | Command::Prev
                | Command::PlayPause
                | Command::Menu => {}
                _ => return (false, DetailAction::None),
            }
            return (true, DetailAction::None);
        }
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
            Command::PlayPause => self.play_pressed(),
            Command::Menu => match self.focused_episode() {
                Some(index) => DetailAction::EpisodeMenu {
                    index,
                    at_pointer: false,
                },
                None => return (false, DetailAction::None),
            },
            _ => return (false, DetailAction::None),
        };
        (true, action)
    }

    /// Index into `episodes` of the focused episode card.
    fn focused_episode(&self) -> Option<usize> {
        let f = self.focus.focus()?;
        if f.lane != LANE_EPISODES {
            return None;
        }
        self.season_episodes().get(f.col).copied()
    }

    /// Right-click or the ⋯ button on a card of the page.
    pub fn context(&mut self, lane: usize, col: usize) -> DetailAction {
        if self.picker_open || self.review_open.is_some() || lane != LANE_EPISODES {
            return DetailAction::None;
        }
        self.hover(lane, col);
        match self.focused_episode() {
            Some(index) => DetailAction::EpisodeMenu {
                index,
                at_pointer: true,
            },
            None => DetailAction::None,
        }
    }

    /// The episode menu's Play: like activating its card (the source used
    /// last plays straight away when it matches).
    pub fn play_episode_at(&mut self, index: usize) -> DetailAction {
        if index >= self.episodes.len() {
            return DetailAction::None;
        }
        let load = self.select(index);
        self.open_picker();
        if load {
            DetailAction::LoadStreams
        } else {
            DetailAction::None
        }
    }

    /// The episode menu's Choose source: the picker, never an automatic pick.
    pub fn choose_source_at(&mut self, index: usize) -> DetailAction {
        if index >= self.episodes.len() {
            return DetailAction::None;
        }
        let load = self.select(index);
        self.change_source();
        if load {
            DetailAction::LoadStreams
        } else {
            DetailAction::None
        }
    }

    /// Episodes up to and including `index`, in watch order: earlier
    /// seasons and this season's earlier episodes. Specials (season 0) only
    /// count when the episode is itself a special.
    pub fn episodes_up_to(&self, index: usize) -> Vec<DetailEpisode> {
        let Some(e) = self.episodes.get(index) else {
            return Vec::new();
        };
        let (season, number) = (e.season, e.number);
        self.episodes
            .iter()
            .filter(|x| {
                if season == 0 {
                    x.season == 0 && x.number <= number
                } else {
                    x.season != 0
                        && (x.season < season || (x.season == season && x.number <= number))
                }
            })
            .cloned()
            .collect()
    }

    fn go(&mut self, m: Move) -> DetailAction {
        self.focus.go(m);
        DetailAction::None
    }

    /// Season chips switch the episode list only when clicked or
    /// activated, never on focus or hover.
    fn show_season(&mut self, i: usize) {
        if i != self.season && i < self.seasons.len() {
            self.season = i;
            self.focus.reset_memory(LANE_EPISODES);
            self.refresh_episode_lane();
        }
    }

    pub fn hover(&mut self, lane: usize, col: usize) {
        if self.picker_open {
            if let Some(i) = lane.checked_sub(LANE_CHIPS) {
                if i < self.chips.len() {
                    self.picker_chip = Some(i);
                }
            } else if let Some(i) = lane
                .checked_sub(LANE_PICKER)
                .filter(|&i| i < self.visible.len())
            {
                self.picker_chip = None;
                self.picker_sel = i;
            }
            return;
        }
        if lane >= LANE_PICKER_CLOSE || self.review_open.is_some() {
            return;
        }
        self.focus.focus_at(lane, col);
    }

    pub fn click(&mut self, lane: usize, col: usize) -> DetailAction {
        if self.picker_open {
            if let Some(i) = lane.checked_sub(LANE_CHIPS) {
                self.toggle_chip(i);
                return DetailAction::None;
            }
            return match lane.checked_sub(LANE_PICKER) {
                Some(i) if i < self.visible.len() => {
                    self.picker_chip = None;
                    self.picker_sel = i;
                    self.picker_command(Command::Activate)
                }
                Some(_) => DetailAction::None,
                // The scrim, the close button or the page: close.
                None => {
                    self.close_picker();
                    DetailAction::None
                }
            };
        }
        // The reader's scrim or close button.
        if self.review_open.take().is_some() || lane >= LANE_PICKER_CLOSE {
            return DetailAction::None;
        }
        self.hover(lane, col);
        self.activate()
    }

    /// Play / Resume: a series without an episode yet goes to the episodes;
    /// otherwise the source picker opens (sources are never auto-picked).
    fn play_pressed(&mut self) -> DetailAction {
        if self.kind_series && self.selected.is_none() {
            if self.focus.len(LANE_EPISODES) > 0 {
                self.focus.focus_at(LANE_EPISODES, 0);
            }
            return DetailAction::None;
        }
        self.open_picker();
        DetailAction::None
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
                ACT_PLAY => self.play_pressed(),
                ACT_LIST => DetailAction::ToggleList,
                ACT_WATCHED if self.kind_series && self.selected.is_some() => {
                    DetailAction::ToggleEpisodeWatched
                }
                ACT_WATCHED => DetailAction::ToggleWatched,
                ACT_TRAILER => DetailAction::PlayTrailer(0),
                _ => DetailAction::None,
            },
            LANE_SEASONS if f.col == self.seasons.len() => {
                DetailAction::SetSeasonWatched(!self.season_all_watched())
            }
            LANE_SEASONS => {
                self.show_season(f.col);
                DetailAction::None
            }
            LANE_EPISODES => {
                let Some(&i) = self.season_episodes().get(f.col) else {
                    return DetailAction::None;
                };
                // Picking an episode opens its sources right away.
                let load = self.select(i);
                self.open_picker();
                if load {
                    DetailAction::LoadStreams
                } else {
                    DetailAction::None
                }
            }
            lane => match self.extra_row(lane) {
                Some(EXTRA_CAST) => DetailAction::OpenPerson(f.col),
                Some(EXTRA_TRAILERS) => DetailAction::PlayTrailer(f.col),
                Some(EXTRA_SIMILAR) => DetailAction::OpenSimilar(f.col),
                Some(EXTRA_REVIEWS) => {
                    self.review_open = Some(f.col);
                    DetailAction::None
                }
                _ => DetailAction::None,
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

    /// Focus for rendering: the highlighted source while the picker is open.
    pub fn focused(&self) -> Focus {
        if self.picker_open {
            if let Some(c) = self.picker_chip {
                return Focus::new(LANE_CHIPS + c, 0);
            }
            return Focus::new(LANE_PICKER + self.picker_sel, 0);
        }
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
    // Dev aid: MP_MANY_SOURCES=1 gives 60, to test the picker's lazy loading.
    let n = if std::env::var("MP_MANY_SOURCES").is_ok() {
        60
    } else {
        4 + seed % 3
    };
    (0..n)
        .map(|i| {
            let (name, badges, gb) = variants[(i + seed % 2) % variants.len()];
            let size = gb * (0.85 + ((seed + i * 13) % 30) as f32 / 100.0);
            let mut badges: Vec<String> = badges.iter().map(|b| (*b).to_owned()).collect();
            badges.insert(badges.len().min(3), format!("{size:.1} GB"));
            let info = StreamInfo {
                resolution: badges[0].clone(),
                release: format!("Sample stream {} · for layout only", i + 1),
                video: badges[1..]
                    .iter()
                    .filter(|b| {
                        !b.ends_with("GB")
                            && !matches!(
                                b.as_str(),
                                "Atmos" | "DD+" | "AAC" | "7.1" | "5.1" | "2.0"
                            )
                    })
                    .cloned()
                    .collect(),
                audio: badges
                    .iter()
                    .filter(|b| {
                        matches!(b.as_str(), "Atmos" | "DD+" | "AAC" | "7.1" | "5.1" | "2.0")
                    })
                    .cloned()
                    .collect(),
                size: format!("{size:.1} GB"),
                seeders: Some(((seed + i * 37) % 400) as u32),
                origin: String::new(),
                route: "Sample".into(),
                cached: i % 2 == 0,
                last_used: false,
                other_language: false,
            };
            StreamRow {
                addon: addons[(seed + i) % 2].to_owned(),
                name: name.to_owned(),
                detail: format!("Sample stream {} · for layout only", i + 1),
                badges,
                url: None,
                info,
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
        assert_eq!(d.focus.len(LANE_SEASONS), 4, "3 seasons + mark watched");
        assert_eq!(d.focus.len(LANE_EPISODES), 8);
    }

    #[test]
    fn episode_menu_from_remote_and_mouse() {
        let mut d = series();
        assert_eq!(d.command(Command::Menu), (false, DetailAction::None));
        d.focus.focus_at(LANE_EPISODES, 2);
        let (handled, a) = d.command(Command::Menu);
        assert!(handled);
        let DetailAction::EpisodeMenu { index, at_pointer } = a else {
            panic!("{a:?}");
        };
        assert!(!at_pointer);
        assert_eq!((d.episodes[index].season, d.episodes[index].number), (2, 3));
        assert!(matches!(
            d.context(LANE_EPISODES, 0),
            DetailAction::EpisodeMenu {
                at_pointer: true,
                ..
            }
        ));
        assert_eq!(d.focused(), Focus::new(LANE_EPISODES, 0));
        assert_eq!(d.context(LANE_SEASONS, 0), DetailAction::None);
        // Everything up to S2 E3: all of season 1 and three of season 2.
        let up = d.episodes_up_to(index);
        let s1 = d.episodes.iter().filter(|e| e.season == 1).count();
        assert_eq!(up.len(), s1 + 3);
        assert!(
            up.iter()
                .all(|e| e.season == 1 || (e.season == 2 && e.number <= 3))
        );
        // Choose source opens the picker without an automatic pick.
        d.choose_source_at(index);
        assert!(d.picker_open);
        assert_eq!(d.take_auto_pick(), None);
    }

    #[test]
    fn activating_a_season_chip_switches_episodes() {
        let mut d = series();
        d.command(Command::Down); // seasons, remembered on season 2
        assert_eq!(d.focused(), Focus::new(LANE_SEASONS, 1));
        d.command(Command::Right);
        assert_eq!(d.season, 1, "focus alone does not switch");
        d.hover(LANE_SEASONS, 0);
        assert_eq!(d.season, 1, "hover does not switch");
        d.command(Command::Right);
        d.command(Command::Right);
        d.command(Command::Activate);
        assert_eq!(d.season, 2);
        d.command(Command::Down);
        assert_eq!(
            d.focused(),
            Focus::new(LANE_EPISODES, 0),
            "new season starts at its first episode"
        );
    }

    #[test]
    fn activating_an_episode_opens_its_sources() {
        let mut d = series();
        d.set_streams(Ok(sample_streams(4, Some((2, 5)))));
        d.focus.focus_at(LANE_EPISODES, 2);
        assert_eq!(d.command(Command::Activate).1, DetailAction::LoadStreams);
        assert!(d.picker_open, "picker opens while loading");
        assert_eq!(d.streams_load, Load::Loading);
        d.set_streams(Ok(sample_streams(4, Some((2, 3)))));
        assert_eq!(d.focused(), Focus::new(LANE_PICKER, 0));
        d.command(Command::Down);
        d.command(Command::Down);
        assert_eq!(d.picker_sel, 2);
        assert_eq!(
            d.command(Command::Activate).1,
            DetailAction::Play {
                episode: Some((2, 3)),
                stream: Some(2)
            }
        );
        // Back closes the picker, focus is back on the episode.
        d.command(Command::Back);
        assert!(!d.picker_open);
        assert_eq!(d.focused(), Focus::new(LANE_EPISODES, 2));
    }

    #[test]
    fn play_opens_the_picker_and_pointer_works_in_it() {
        let c = catalog::mock();
        let mut d = Detail::new(c.item(2).unwrap(), None, None);
        d.set_episodes(Vec::new());
        d.set_streams(Ok(sample_streams(2, None)));
        assert_eq!(d.command(Command::Activate).1, DetailAction::None);
        assert!(d.picker_open);
        d.hover(LANE_PICKER + 1, 0);
        assert_eq!(d.picker_sel, 1);
        // Hovering the page under the modal does nothing.
        d.hover(LANE_ACTIONS, ACT_LIST);
        assert_eq!(d.focused(), Focus::new(LANE_PICKER + 1, 0));
        assert_eq!(
            d.click(LANE_PICKER + 3, 0),
            DetailAction::Play {
                episode: None,
                stream: Some(3)
            }
        );
        assert_eq!(d.click(LANE_PICKER_CLOSE, 0), DetailAction::None);
        assert!(!d.picker_open);
    }

    #[test]
    fn picker_loads_sources_in_batches() {
        let c = catalog::mock();
        let mut d = Detail::new(c.item(2).unwrap(), None, None);
        d.set_episodes(Vec::new());
        let many: Vec<StreamRow> = (0..60)
            .map(|_| sample_streams(2, None)[0].clone())
            .collect();
        d.set_streams(Ok(many));
        assert_eq!(d.picker_rows().count(), PICKER_BATCH);
        d.command(Command::Activate);
        for _ in 0..PICKER_BATCH - 4 {
            d.command(Command::Down);
        }
        assert_eq!(
            d.picker_rows().count(),
            PICKER_BATCH * 2,
            "more load near the end"
        );
        assert!(d.picker_more());
        assert_eq!(d.picker_rows().count(), 60);
        assert!(!d.picker_more());
    }

    #[test]
    fn parses_seeders_and_origin() {
        let mut i = StreamInfo::default();
        i.parse_text("Show.S01E01.1080p.mkv\n👤 45 💾 2.1 GB ⚙️ ThePirateBay");
        assert_eq!(i.seeders, Some(45));
        assert_eq!(i.origin, "ThePirateBay");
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

        // Streams arriving do not move the extras.
        d.focus.focus_at(LANE_STREAMS + EXTRA_TRAILERS, 0);
        d.set_streams(Ok(sample_streams(2, None)));
        assert_eq!(d.extras_base(), LANE_STREAMS);
        assert_eq!(d.focus.len(d.extras_base() + EXTRA_SIMILAR), 1);
        assert_eq!(d.command(Command::Activate).1, DetailAction::PlayTrailer(0));
        d.command(Command::Down);
        assert_eq!(d.command(Command::Activate).1, DetailAction::OpenSimilar(0));

        // Trailer button.
        d.focus.focus_at(LANE_ACTIONS, ACT_TRAILER);
        assert_eq!(d.command(Command::Activate).1, DetailAction::PlayTrailer(0));
        // Down from the actions reaches the cast.
        d.focus.focus_at(LANE_ACTIONS, ACT_PLAY);
        d.command(Command::Down);
        assert_eq!(d.focused(), Focus::new(d.extras_base() + EXTRA_CAST, 0));
    }

    #[test]
    fn reviews_open_in_a_reader() {
        let c = catalog::mock();
        let mut d = Detail::new(c.item(2).unwrap(), None, None);
        d.set_episodes(Vec::new());
        // Reviews need no metadata provider, and survive one answering later.
        d.set_reviews(crate::reviews::samples());
        d.command(Command::Down);
        let lane = d.extras_base() + EXTRA_REVIEWS;
        assert_eq!(d.focused(), Focus::new(lane, 0));
        d.set_extras(extras());
        assert_eq!(d.focused(), Focus::new(lane, 0));
        d.command(Command::Right);
        d.command(Command::Activate);
        assert_eq!(d.open_review(), Some(&d.reviews[1]));
        d.command(Command::Down);
        d.command(Command::Down);
        d.command(Command::Up);
        assert_eq!(d.review_nudge, 1);
        d.hover(LANE_ACTIONS, ACT_LIST);
        assert_eq!(d.command(Command::Back).1, DetailAction::None);
        assert!(d.open_review().is_none());
        assert_eq!(d.focused(), Focus::new(lane, 1), "back on its card");
        // Mouse: a click on the scrim closes it and presses nothing.
        d.click(lane, 2);
        assert!(d.open_review().is_some());
        assert_eq!(d.click(LANE_PICKER_CLOSE, 0), DetailAction::None);
        assert!(d.open_review().is_none());
    }

    #[test]
    fn movie_has_no_season_or_episode_lanes() {
        let c = catalog::mock();
        let mut d = Detail::new(c.item(2).unwrap(), None, None);
        d.set_episodes(Vec::new());
        d.set_streams(Ok(sample_streams(2, None)));
        assert_eq!(d.focus.len(LANE_SEASONS), 0);
        assert_eq!(d.focus.len(LANE_EPISODES), 0);
        assert_eq!(d.play_label(), "Play");
    }
}
