//! Home screen state: catalog, artwork, focus and hero / backdrop updates.

use crate::art::{self, Framing};
use crate::catalog::{Catalog, CatalogSource, Entry, Item, Kind, Row, RowStyle};
use crate::focus::{Focus, FocusModel, Move};
use crate::input::Command;
use crate::sources::Request;
use crate::{AppWindow, CardData, HeroData, RowData};
use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::mpsc;

pub const NAV_LANE: usize = 0;
pub const HERO_LANE: usize = 1;
pub const FIRST_ROW_LANE: usize = 2;
pub const TABS: [&str; 7] = [
    "Home",
    "Discover",
    "Movies",
    "Series",
    "Calendar",
    "Watchlist",
    "Library",
];
pub const TAB_DISCOVER: usize = 1;
pub const TAB_MOVIES: usize = 2;
pub const TAB_SERIES: usize = 3;
pub const TAB_CALENDAR: usize = 4;
pub const TAB_WATCHLIST: usize = 5;
pub const TAB_LIBRARY: usize = 6;
/// Nav bar buttons after the tabs: search, Surprise me, fullscreen (not on
/// Android, which is always fullscreen), settings.
const TV: bool = cfg!(target_os = "android");
const SURPRISE_COL: usize = TABS.len() + 1;
const FULLSCREEN_COL: usize = if TV { usize::MAX } else { TABS.len() + 2 };
const SETTINGS_COL: usize = TABS.len() + if TV { 2 } else { 3 };
/// The profile button ("Who's watching?"), last.
const PROFILE_COL: usize = SETTINGS_COL + 1;
pub const NAV_LEN: usize = PROFILE_COL + 1;
pub const HERO_BUTTONS: usize = 3;
/// In the empty state: the manifest URL field (col 0) and Install (col 1).
pub const EMPTY_LANE: usize = FIRST_ROW_LANE;

/// What the home screen is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Rows from the catalog (add-ons or the mock).
    Ready,
    /// Waiting for the add-on catalogs.
    Loading,
    /// No add-ons installed: "Add add-on by URL".
    Empty,
}

impl Mode {
    fn ui_state(self) -> i32 {
        match self {
            Mode::Ready => 0,
            Mode::Loading => 1,
            Mode::Empty => 2,
        }
    }
}

/// Generated artwork for every item.
pub struct ArtSet {
    pub poster: HashMap<u32, Image>,
    pub thumb: HashMap<u32, Image>,
    /// Filled in the background as backdrops finish rendering.
    pub backdrop: HashMap<u32, Image>,
}

pub const BACKDROP_SIZE: (u32, u32) = (960, 540);

impl ArtSet {
    pub fn empty() -> Self {
        Self {
            poster: HashMap::new(),
            thumb: HashMap::new(),
            backdrop: HashMap::new(),
        }
    }

    /// Render posters and thumbnails in parallel (a fraction of a second,
    /// even in debug builds).
    pub fn generate(catalog: &Catalog) -> Self {
        let ids: Vec<u32> = catalog.items.iter().map(|i| i.id).collect();
        let threads = std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .clamp(1, 16);
        let chunk = ids.len().div_ceil(threads).max(1);
        let buffers: Vec<_> = std::thread::scope(|s| {
            let handles: Vec<_> = ids
                .chunks(chunk)
                .map(|part| {
                    s.spawn(move || {
                        part.iter()
                            .map(|&id| {
                                let seed = u64::from(id);
                                (
                                    id,
                                    art::render(seed, 240, 360, Framing::Poster),
                                    art::render(seed, 400, 225, Framing::Thumb),
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().expect("art thread"))
                .collect()
        });
        let mut set = Self {
            poster: HashMap::new(),
            thumb: HashMap::new(),
            backdrop: HashMap::new(),
        };
        for (id, p, t) in buffers {
            set.poster.insert(id, Image::from_rgba8(p));
            set.thumb.insert(id, Image::from_rgba8(t));
        }
        set
    }

    /// Render full-size backdrops on worker threads, roughly in `order`.
    /// Results arrive on the returned channel; the UI thread polls it.
    pub fn spawn_backdrops(
        order: Vec<u32>,
    ) -> mpsc::Receiver<(u32, SharedPixelBuffer<Rgba8Pixel>)> {
        let (tx, rx) = mpsc::channel();
        let threads = std::thread::available_parallelism()
            .map_or(2, |n| n.get())
            .clamp(1, 4);
        for t in 0..threads {
            let ids: Vec<u32> = order.iter().copied().skip(t).step_by(threads).collect();
            let tx = tx.clone();
            std::thread::spawn(move || {
                for id in ids {
                    let (w, h) = BACKDROP_SIZE;
                    if tx
                        .send((id, art::render(u64::from(id), w, h, Framing::Backdrop)))
                        .is_err()
                    {
                        return;
                    }
                }
            });
        }
        rx
    }
}

/// A title with the episode and progress it is shown with: (item, episode, progress).
type TitleRef = (u32, Option<(u32, u32)>, Option<f32>);

/// What activating a home element asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub enum HomeAction {
    None,
    Play {
        item: u32,
        episode: Option<(u32, u32)>,
    },
    /// Open the detail page.
    Details {
        item: u32,
        episode: Option<(u32, u32)>,
        progress: Option<f32>,
    },
    /// Open the context menu for a title (at the pointer, or centred).
    Menu {
        item: u32,
        episode: Option<(u32, u32)>,
        progress: Option<f32>,
        at_pointer: bool,
    },
    /// Open the search screen.
    Search,
    /// "Surprise me": spin for something to watch.
    Surprise,
    /// Open Discover, on a row's catalog ("See all") or the first one.
    Discover {
        source: Option<usize>,
        title: Option<String>,
        /// Genre filter preset (genre rows).
        genre: Option<String>,
    },
    Settings,
    /// The profile menu ("Who's watching?").
    Profiles,
    /// Enter or leave fullscreen.
    Fullscreen,
}

pub struct Home {
    /// What the page shows: every item, and the rows of the active tab.
    pub catalog: Catalog,
    /// Rows from the add-ons (or the mock), for the Home tab and to derive
    /// the other tabs from.
    full_rows: Vec<Row>,
    pub art: ArtSet,
    pub focus: FocusModel,
    pub mode: Mode,
    hero_item: u32,
    hero_episode: Option<(u32, u32)>,
    hero_progress: Option<f32>,
    backdrop_item: u32,
    backdrop_b: bool,
    in_list: HashSet<u32>,
    watched: HashSet<u32>,
    active_tab: usize,
    /// Card models per row, kept so artwork can be swapped in place.
    row_cards: Vec<Rc<VecModel<CardData>>>,
    /// Where each item appears: (row, col).
    cells: HashMap<u32, Vec<(usize, usize)>>,
    /// Network worker, for backdrops (none for the mock catalog).
    requests: Option<mpsc::Sender<Request>>,
    requested_backdrops: HashSet<u32>,
    /// Titles opened from outside the rows (search results), kept across
    /// catalog reloads. Ids start at [`EXTRA_ID_BASE`].
    extra_items: Vec<Item>,
    /// Every browsable add-on catalog (Discover, See all).
    pub sources: Vec<CatalogSource>,
    /// Genre preset for each shown row's "See all" (genre rows on Movies
    /// and Series).
    row_genres: Vec<Option<String>>,
    /// The Calendar tab: episodes of followed shows by air day.
    calendar_rows: Vec<Row>,
}

pub const EXTRA_ID_BASE: u32 = 1_000_000;

/// Titles shown per row on Home, Movies and Series. Every card in a row is
/// a live UI element (rows are not virtualised), so long rows made switching
/// tabs slow. "See all" pages through the rest of the catalog on demand.
pub const ROW_PREVIEW: usize = 8;

fn preview(mut rows: Vec<Row>) -> Vec<Row> {
    // Continue watching (landscape, no catalog) keeps every entry: it is
    // short already and has no "See all".
    for r in rows
        .iter_mut()
        .filter(|r| r.source.is_some() || r.style == RowStyle::Poster)
    {
        r.entries.truncate(ROW_PREVIEW);
    }
    rows
}

impl Home {
    pub fn new(catalog: Catalog, art: ArtSet) -> Self {
        let mut h = Self {
            catalog: Catalog {
                items: Vec::new(),
                rows: Vec::new(),
            },
            full_rows: Vec::new(),
            art,
            focus: FocusModel::new(vec![NAV_LEN]),
            mode: Mode::Ready,
            hero_item: 0,
            hero_episode: None,
            hero_progress: None,
            backdrop_item: u32::MAX,
            backdrop_b: true,
            in_list: HashSet::new(),
            watched: HashSet::new(),
            active_tab: 0,
            row_cards: Vec::new(),
            cells: HashMap::new(),
            requests: None,
            requested_backdrops: HashSet::new(),
            extra_items: Vec::new(),
            sources: Vec::new(),
            row_genres: Vec::new(),
            calendar_rows: Vec::new(),
        };
        h.full_rows = catalog.rows.clone();
        let catalog = Catalog {
            rows: preview(catalog.rows),
            ..catalog
        };
        h.reset(catalog, Mode::Ready);
        if !h.catalog.items.is_empty() {
            // Mock catalog: a few titles start on the list.
            h.in_list = HashSet::from([6, 22]);
        }
        h
    }

    /// A home screen without rows yet (loading, or no add-ons installed).
    pub fn placeholder(mode: Mode, requests: mpsc::Sender<Request>) -> Self {
        let mut h = Self::new(
            Catalog {
                items: Vec::new(),
                rows: Vec::new(),
            },
            ArtSet::empty(),
        );
        h.requests = Some(requests);
        h.reset(
            Catalog {
                items: Vec::new(),
                rows: Vec::new(),
            },
            mode,
        );
        h
    }

    /// Replace the catalog (or switch to loading / empty) and rebuild focus.
    fn reset(&mut self, catalog: Catalog, mode: Mode) {
        let mut lens = vec![NAV_LEN];
        match mode {
            Mode::Ready => {
                lens.push(if catalog.rows.is_empty() {
                    0
                } else {
                    HERO_BUTTONS
                });
                // Rows with a catalog end with a "See all" tile.
                lens.extend(
                    catalog
                        .rows
                        .iter()
                        .map(|r| r.entries.len() + usize::from(r.source.is_some())),
                );
            }
            Mode::Loading => lens.push(0),
            Mode::Empty => lens.extend([0, 1]),
        }
        self.focus = FocusModel::new(lens);
        match mode {
            Mode::Ready => self.focus.focus_at(FIRST_ROW_LANE, 0),
            Mode::Empty => self.focus.focus_at(EMPTY_LANE, 0),
            Mode::Loading => false,
        };
        let first = catalog
            .rows
            .first()
            .and_then(|r| r.entries.first())
            .cloned();
        self.hero_item = first.as_ref().map_or(0, |e| e.item);
        self.hero_episode = first.as_ref().and_then(|e| e.episode);
        self.hero_progress = first.as_ref().and_then(|e| e.progress);
        self.mode = mode;
        self.catalog = catalog;
        self.cells.clear();
        for (r, row) in self.catalog.rows.iter().enumerate() {
            for (c, e) in row.entries.iter().enumerate() {
                self.cells.entry(e.item).or_default().push((r, c));
            }
        }
        self.row_cards.clear();
        self.requested_backdrops.clear();
        self.backdrop_item = u32::MAX;
    }

    /// Rows for a nav tab: Home shows the add-on rows; Movies and Series
    /// show that type's catalogs plus genre rows built from them; Library
    /// shows continue watching, My List and watched titles.
    /// Rows are cut to [`ROW_PREVIEW`] except on Library; the second value
    /// is each row's genre preset for "See all".
    fn tab_rows(&self, tab: usize) -> (Vec<Row>, Vec<Option<String>>) {
        let is_series = |id: u32| {
            matches!(
                self.catalog.item(id).map(|i| i.kind),
                Some(Kind::Series { .. })
            )
        };
        match tab {
            TAB_MOVIES | TAB_SERIES => {
                let want_series = tab == TAB_SERIES;
                // This type's titles from each add-on row (mixed rows are
                // filtered down to it).
                let mut rows: Vec<Row> = self
                    .full_rows
                    .iter()
                    .filter(|r| r.style == RowStyle::Poster)
                    .map(|r| Row {
                        title: r.title.clone(),
                        style: r.style,
                        source: r.source,
                        entries: r
                            .entries
                            .iter()
                            .filter(|e| is_series(e.item) == want_series)
                            .cloned()
                            .collect(),
                    })
                    .filter(|r| r.entries.len() >= 3)
                    .collect();
                // Genre rows from every title of this type on the page.
                let mut seen = HashSet::new();
                let mut by_genre: Vec<(String, Vec<u32>)> = Vec::new();
                for row in &self.full_rows {
                    for e in &row.entries {
                        if is_series(e.item) != want_series || !seen.insert(e.item) {
                            continue;
                        }
                        let Some(item) = self.catalog.item(e.item) else {
                            continue;
                        };
                        for g in &item.genres {
                            match by_genre.iter_mut().find(|(name, _)| name == g) {
                                Some((_, ids)) => ids.push(e.item),
                                None => by_genre.push((g.clone(), vec![e.item])),
                            }
                        }
                    }
                }
                by_genre.retain(|(_, ids)| ids.len() >= 3);
                by_genre.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
                let mut genres = vec![None; rows.len()];
                let type_ = if want_series { "series" } else { "movie" };
                for (genre, ids) in by_genre.into_iter().take(8) {
                    // "See all" browses a catalog of this type filtered to
                    // the genre, when one offers it.
                    let source = self
                        .sources
                        .iter()
                        .position(|s| s.type_ == type_ && s.genres.contains(&genre));
                    rows.push(Row {
                        title: genre.clone(),
                        source,
                        style: RowStyle::Poster,
                        entries: ids
                            .into_iter()
                            .map(|item| Entry {
                                item,
                                progress: None,
                                episode: None,
                                ..Default::default()
                            })
                            .collect(),
                    });
                    genres.push(source.map(|_| genre));
                }
                (preview(rows), genres)
            }
            TAB_CALENDAR => {
                let rows = self.calendar_rows.clone();
                let n = rows.len();
                (rows, vec![None; n])
            }
            TAB_WATCHLIST => {
                // Watchlist page: series and movies saved by the user,
                // newest id order is good enough (ids follow load order).
                let mut ids: Vec<u32> = self
                    .in_list
                    .iter()
                    .copied()
                    .filter(|id| self.catalog.item(*id).is_some())
                    .collect();
                ids.sort_unstable();
                let entries = |series: bool| -> Vec<Entry> {
                    ids.iter()
                        .filter(|&&id| is_series(id) == series)
                        .map(|&item| Entry {
                            item,
                            progress: None,
                            episode: None,
                            ..Default::default()
                        })
                        .collect()
                };
                let mut rows = Vec::new();
                for (title, series) in [("Series", true), ("Movies", false)] {
                    let e = entries(series);
                    if !e.is_empty() {
                        rows.push(Row {
                            title: title.into(),
                            source: None,
                            style: RowStyle::Poster,
                            entries: e,
                        });
                    }
                }
                let n = rows.len();
                (rows, vec![None; n])
            }
            TAB_LIBRARY => {
                let mut rows = Vec::new();
                let resume: Vec<Entry> = self
                    .full_rows
                    .iter()
                    .flat_map(|r| r.entries.iter())
                    .filter(|e| e.progress.is_some())
                    .cloned()
                    .collect();
                if !resume.is_empty() {
                    rows.push(Row {
                        title: "Continue watching".into(),
                        source: None,
                        style: RowStyle::Landscape,
                        entries: resume,
                    });
                }
                // The local library ("My movies", "My series"), with See all.
                rows.extend(preview(
                    self.full_rows
                        .iter()
                        .filter(|r| {
                            r.source
                                .and_then(|i| self.sources.get(i))
                                .is_some_and(|s| s.addon_id == crate::local::ADDON_ID)
                        })
                        .cloned()
                        .collect(),
                ));
                let ordered = |set: &HashSet<u32>| {
                    let mut ids: Vec<u32> = set
                        .iter()
                        .copied()
                        .filter(|id| self.catalog.item(*id).is_some())
                        .collect();
                    ids.sort_unstable();
                    ids.into_iter()
                        .map(|item| Entry {
                            item,
                            progress: None,
                            episode: None,
                            ..Default::default()
                        })
                        .collect::<Vec<_>>()
                };
                let list = ordered(&self.in_list);
                if !list.is_empty() {
                    rows.push(Row {
                        title: "Watchlist".into(),
                        source: None,
                        style: RowStyle::Poster,
                        entries: list,
                    });
                }
                let watched = ordered(&self.watched);
                if !watched.is_empty() {
                    rows.push(Row {
                        title: "Watched".into(),
                        source: None,
                        style: RowStyle::Poster,
                        entries: watched,
                    });
                }
                let n = rows.len();
                (rows, vec![None; n])
            }
            _ => (preview(self.full_rows.clone()), Vec::new()),
        }
    }

    /// Switch nav tab (or refresh the current one). Focus stays on the tab
    /// when `from_nav`, otherwise it is kept where it was, clamped.
    pub fn show_tab(&mut self, ui: &AppWindow, tab: usize, from_nav: bool) {
        if self.mode != Mode::Ready {
            return;
        }
        let before = self.focus.focus();
        self.active_tab = tab;
        ui.set_active_tab(tab as i32);
        let (rows, genres) = self.tab_rows(tab);
        self.row_genres = genres;
        let catalog = Catalog {
            items: std::mem::take(&mut self.catalog.items),
            rows,
        };
        let empty = catalog.rows.is_empty();
        self.reset(catalog, Mode::Ready);
        match (from_nav, before) {
            (false, Some(f)) if self.focus.len(f.lane) > 0 => {
                self.focus
                    .focus_at(f.lane, f.col.min(self.focus.len(f.lane) - 1));
            }
            _ => {
                self.focus.focus_at(NAV_LANE, tab);
            }
        }
        ui.set_rows(self.row_models());
        ui.set_home_state(if empty { 3 } else { 0 });
        ui.set_page_message(
            if empty && tab == TAB_WATCHLIST {
                if cfg!(target_os = "android") {
                    "Your watchlist is empty. Add titles from a poster's menu or a title's page."
                } else {
                    "Your watchlist is empty. Add titles from a poster's ⋯ menu or a title's page."
                }
            } else if empty && tab == TAB_CALENDAR {
                "No upcoming episodes. Watch a series or add one to your Watchlist, and its new episodes will show up here."
            } else if empty && tab == TAB_LIBRARY {
                "Your library is empty. Add titles to your Watchlist from a poster's menu or a title's page, and what you start watching will show up here."
            } else if empty {
                "Nothing here yet. Your add-ons don't list any titles of this type."
            } else {
                ""
            }
            .into(),
        );
        self.sync(ui);
    }

    /// Show real rows from the add-ons. Artwork arrives later.
    pub fn set_catalog(&mut self, ui: &AppWindow, catalog: Catalog, sources: Vec<CatalogSource>) {
        self.art = ArtSet::empty();
        self.sources = sources;
        self.full_rows = catalog.rows.clone();
        self.row_genres.clear();
        // Card ids change with every catalog: the calendar follows shortly.
        self.calendar_rows.clear();
        let catalog = Catalog {
            rows: preview(catalog.rows),
            ..catalog
        };
        self.reset(catalog, Mode::Ready);
        self.install(ui);
        if self.active_tab != 0 {
            self.show_tab(ui, self.active_tab, true);
        }
    }

    pub fn set_mode(&mut self, ui: &AppWindow, mode: Mode) {
        self.art = ArtSet::empty();
        self.reset(
            Catalog {
                items: Vec::new(),
                rows: Vec::new(),
            },
            mode,
        );
        self.install(ui);
    }

    pub fn item(&self, id: u32) -> Option<&Item> {
        self.catalog
            .item(id)
            .or_else(|| self.extra_items.iter().find(|i| i.id == id))
    }

    /// Make a title from elsewhere (a search result) openable like a card.
    /// A title already known by its add-on id keeps its existing id.
    pub fn add_extra(&mut self, mut item: Item) -> u32 {
        let known = |i: &&Item| i.source.is_some() && i.source == item.source;
        if let Some(i) = self.catalog.items.iter().find(known) {
            return i.id;
        }
        if let Some(i) = self.extra_items.iter_mut().find(|i| known(&&**i)) {
            return i.id;
        }
        item.id = EXTRA_ID_BASE + self.extra_items.len() as u32;
        let id = item.id;
        self.extra_items.push(item);
        id
    }

    /// Add a title that is not in any row (opened from "More like this"),
    /// or find it if it is already known. Returns its id.
    pub fn add_item(&mut self, mut item: Item) -> u32 {
        if let Some(existing) = self
            .catalog
            .items
            .iter()
            .find(|i| i.source.is_some() && i.source == item.source)
        {
            return existing.id;
        }
        item.id = self.catalog.items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        let id = item.id;
        self.catalog.items.push(item);
        id
    }

    /// Titles on the add-on rows (not Continue watching), once each: what
    /// "Surprise me" picks from. A kids profile's rows are its family
    /// catalog, so a pick never leaves it.
    pub fn row_titles(&self) -> Vec<&Item> {
        let mut seen = HashSet::new();
        self.full_rows
            .iter()
            .filter(|r| r.style == RowStyle::Poster)
            .flat_map(|r| &r.entries)
            .filter(|e| seen.insert(e.item))
            .filter_map(|e| self.catalog.item(e.item))
            .collect()
    }

    /// The id a title is known by on Home now (rows can reload while an
    /// overlay holds on to a title), adding it if it is gone.
    pub fn resolve(&mut self, item: &Item) -> u32 {
        match self.item(item.id) {
            Some(it) if it.title == item.title && it.source == item.source => item.id,
            _ => self.add_extra(item.clone()),
        }
    }

    /// Watch progress of a title on the home rows, if it is being watched.
    pub fn progress_of(&self, id: u32, episode: Option<(u32, u32)>) -> Option<f32> {
        self.catalog
            .rows
            .iter()
            .flat_map(|r| &r.entries)
            .find(|e| e.item == id && e.episode == episode)
            .and_then(|e| e.progress)
    }

    pub fn in_list(&self, id: u32) -> bool {
        self.in_list.contains(&id)
    }

    pub fn watched(&self, id: u32) -> bool {
        self.watched.contains(&id)
    }

    /// Add to or remove from My List. (Kept in memory until the library
    /// store is wired in.)
    /// My List as saved in the library.
    pub fn set_my_list(&mut self, ui: &AppWindow, ids: Vec<u32>) {
        self.in_list = ids.into_iter().collect();
        if matches!(self.active_tab, TAB_LIBRARY | TAB_WATCHLIST) {
            self.show_tab(ui, self.active_tab, false);
        }
        self.sync_hero(ui);
    }

    /// The Calendar tab's rows (sent after each catalog).
    pub fn set_calendar(&mut self, ui: &AppWindow, rows: Vec<Row>) {
        self.calendar_rows = rows;
        if self.active_tab == TAB_CALENDAR {
            self.show_tab(ui, TAB_CALENDAR, false);
        }
    }

    pub fn toggle_list(&mut self, ui: &AppWindow, id: u32) {
        if !self.in_list.remove(&id) {
            self.in_list.insert(id);
        }
        if matches!(self.active_tab, TAB_LIBRARY | TAB_WATCHLIST) {
            self.show_tab(ui, self.active_tab, false);
        }
        self.sync_hero(ui);
    }

    /// Whether a title is on the Continue watching row (resume points and
    /// "next episode" entries alike).
    pub fn in_continue(&self, id: u32) -> bool {
        self.full_rows
            .iter()
            .filter(|r| r.style == RowStyle::Landscape)
            .any(|r| r.entries.iter().any(|e| e.item == id))
    }

    /// Drop a title from Continue watching. `reset` also forgets its
    /// progress. (In memory until the library store is wired in.)
    pub fn remove_from_continue(&mut self, ui: &AppWindow, id: u32, reset: bool) {
        for row in &mut self.full_rows {
            if reset {
                for e in row.entries.iter_mut().filter(|e| e.item == id) {
                    e.progress = None;
                }
            }
            if row.style == RowStyle::Landscape {
                row.entries.retain(|e| e.item != id);
            }
        }
        self.full_rows.retain(|r| !r.entries.is_empty());
        let tab = self.active_tab;
        self.show_tab(ui, tab, false);
    }

    pub fn toggle_watched(&mut self, ui: &AppWindow, id: u32) {
        if !self.watched.remove(&id) {
            self.watched.insert(id);
        }
        if matches!(self.active_tab, TAB_LIBRARY | TAB_WATCHLIST) {
            self.show_tab(ui, self.active_tab, false);
        }
    }

    /// The title under focus (a card, or the hero's title on its buttons).
    fn focused_title(&self) -> Option<TitleRef> {
        let f = self.focus.focus()?;
        if let Some(e) = self.entry_at(f) {
            return Some((e.item, e.episode, e.progress));
        }
        (f.lane == HERO_LANE && self.item(self.hero_item).is_some()).then_some((
            self.hero_item,
            self.hero_episode,
            self.hero_progress,
        ))
    }

    /// Right-click on a card: focus it and open its menu at the pointer.
    pub fn context(&mut self, ui: &AppWindow, lane: usize, col: usize) -> HomeAction {
        self.focus.focus_at(lane, col);
        self.sync(ui);
        match self.entry_at(Focus::new(lane, col)) {
            Some(e) => HomeAction::Menu {
                item: e.item,
                episode: e.episode,
                progress: e.progress,
                at_pointer: true,
            },
            None => HomeAction::None,
        }
    }

    fn entry_at(&self, f: Focus) -> Option<&Entry> {
        if self.mode != Mode::Ready {
            return None;
        }
        let row = f.lane.checked_sub(FIRST_ROW_LANE)?;
        self.catalog.rows.get(row)?.entries.get(f.col)
    }

    /// Build the row models (once per catalog).
    pub fn row_models(&mut self) -> ModelRc<RowData> {
        let mut posters = 0;
        let mut landscapes = 0;
        let mut row_cards = Vec::new();
        let rows: Vec<RowData> = self
            .catalog
            .rows
            .iter()
            .map(|row| {
                let landscape = row.style == RowStyle::Landscape;
                let cards: Vec<CardData> = row
                    .entries
                    .iter()
                    .filter_map(|e| self.card(e, landscape))
                    .collect();
                let model = Rc::new(VecModel::from(cards));
                row_cards.push(model.clone());
                let data = RowData {
                    title: row.title.as_str().into(),
                    landscape,
                    items: ModelRc::from(model),
                    posters_before: posters,
                    landscapes_before: landscapes,
                    see_all: row.source.is_some(),
                };
                if landscape {
                    landscapes += 1;
                } else {
                    posters += 1;
                }
                data
            })
            .collect();
        self.row_cards = row_cards;
        ModelRc::new(VecModel::from(rows))
    }

    /// A poster card for a title (Discover's grid).
    pub fn poster_card(&self, id: u32) -> Option<CardData> {
        self.card(
            &Entry {
                item: id,
                progress: None,
                episode: None,
                ..Default::default()
            },
            false,
        )
    }

    /// "See all" for the row in a focus lane: its catalog and title.
    pub fn see_all_at(&self, lane: usize) -> HomeAction {
        let row = lane
            .checked_sub(FIRST_ROW_LANE)
            .and_then(|r| self.catalog.rows.get(r));
        match row {
            Some(r) if r.source.is_some() && self.mode == Mode::Ready => HomeAction::Discover {
                source: r.source,
                title: Some(r.title.clone()),
                genre: self
                    .row_genres
                    .get(lane - FIRST_ROW_LANE)
                    .cloned()
                    .flatten(),
            },
            _ => HomeAction::None,
        }
    }

    fn card(&self, e: &Entry, landscape: bool) -> Option<CardData> {
        let item = self.item(e.item)?;
        let art = if landscape {
            &self.art.thumb
        } else {
            &self.art.poster
        };
        let subtitle = if let Some(l) = &e.label {
            l.clone()
        } else if landscape {
            let left = e.progress.map(|p| {
                if item.runtime_min == 0 {
                    return format!("{}% watched", (p * 100.0).round());
                }
                let min = ((1.0 - p) * f32::from(item.runtime_min)).round().max(1.0) as u16;
                format!("{} left", crate::catalog::fmt_runtime(min))
            });
            match (e.episode, left) {
                (Some((s, n)), Some(l)) => format!("S{s} · E{n} · {l}"),
                (None, Some(l)) => l,
                (Some((s, n)), None) => format!("S{s} · E{n}"),
                (None, None) => item.year.to_string(),
            }
        } else {
            let year = (item.year > 0).then(|| item.year.to_string());
            [year, item.genres.first().cloned()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let badge = if let Some(b) = e.badge {
            b
        } else if !landscape && item.year >= 2026 {
            "NEW"
        } else {
            ""
        };
        Some(CardData {
            title: item.title.as_str().into(),
            subtitle: subtitle.into(),
            badge: badge.into(),
            // A landscape card shows the poster until its 16:9 art arrives.
            art: art
                .get(&item.id)
                .or_else(|| self.art.poster.get(&item.id))
                .cloned()
                .unwrap_or_default(),
            progress: e.progress.unwrap_or(-1.0),
        })
    }

    /// Initial push of everything to the window.
    pub fn install(&mut self, ui: &AppWindow) {
        ui.set_tabs(ModelRc::new(VecModel::from(
            TABS.iter()
                .map(|&t| t.into())
                .collect::<Vec<slint::SharedString>>(),
        )));
        ui.set_rows(self.row_models());
        ui.set_home_state(self.mode.ui_state());
        self.sync(ui);
    }

    /// Handle a command. Returns `(handled, action)`.
    pub fn command(&mut self, ui: &AppWindow, cmd: Command) -> (bool, HomeAction) {
        let mv = |m| (true, m);
        let (handled, moved) = match cmd {
            Command::Up => mv(self.focus.go(Move::Up)),
            Command::Down => mv(self.focus.go(Move::Down)),
            Command::Left => mv(self.focus.go(Move::Left)),
            Command::Right => mv(self.focus.go(Move::Right)),
            Command::Next => mv(self.focus.go(Move::Next)),
            Command::Prev => mv(self.focus.go(Move::Prev)),
            Command::Back => mv(self.back()),
            Command::Activate => {
                let action = self.activate(ui);
                return (true, action);
            }
            Command::PlayPause => {
                // Play straight from a card or the hero.
                let action = match self.focused_title() {
                    Some((item, episode, _)) => HomeAction::Play { item, episode },
                    None => self.activate(ui),
                };
                return (true, action);
            }
            Command::Menu => {
                let action = match self.focused_title() {
                    Some((item, episode, progress)) => HomeAction::Menu {
                        item,
                        episode,
                        progress,
                        at_pointer: false,
                    },
                    None => HomeAction::None,
                };
                return (true, action);
            }
            _ => (false, false),
        };
        if moved {
            self.sync(ui);
        }
        (handled, HomeAction::None)
    }

    /// Focus is on the nav bar: Back has nowhere further to go.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn at_top(&self) -> bool {
        self.focus.focus().is_none_or(|f| f.lane == NAV_LANE)
    }

    /// Back: first to the start of the row, then up to the nav bar.
    fn back(&mut self) -> bool {
        let Some(f) = self.focus.focus() else {
            return false;
        };
        if f.lane >= FIRST_ROW_LANE && f.col > 0 {
            self.focus.focus_at(f.lane, 0)
        } else if f.lane != NAV_LANE {
            self.focus.focus_at(NAV_LANE, self.active_tab)
        } else {
            false
        }
    }

    /// Pointer over an element: it takes focus (so keys continue from it),
    /// but the hero and the scroll position stay as they are.
    pub fn hover(&mut self, ui: &AppWindow, lane: usize, col: usize) {
        if self.focus.focus_at(lane, col) {
            crate::set_focus(
                ui,
                crate::FocusScopeId::Home,
                self.focus.focus().unwrap_or_default(),
                true,
            );
        }
    }

    pub fn click(&mut self, ui: &AppWindow, lane: usize, col: usize) -> HomeAction {
        self.focus.focus_at(lane, col);
        self.sync(ui);
        self.activate(ui)
    }

    fn activate(&mut self, ui: &AppWindow) -> HomeAction {
        let Some(f) = self.focus.focus() else {
            return HomeAction::None;
        };
        match f.lane {
            NAV_LANE if f.col == TAB_DISCOVER => HomeAction::Discover {
                source: None,
                title: None,
                genre: None,
            },
            NAV_LANE if f.col < TABS.len() => {
                self.show_tab(ui, f.col, true);
                HomeAction::None
            }
            NAV_LANE if f.col == TABS.len() => HomeAction::Search,
            NAV_LANE if f.col == SURPRISE_COL => HomeAction::Surprise,
            NAV_LANE if f.col == FULLSCREEN_COL => HomeAction::Fullscreen,
            NAV_LANE if f.col == SETTINGS_COL => HomeAction::Settings,
            NAV_LANE if f.col == PROFILE_COL => HomeAction::Profiles,
            NAV_LANE => {
                tracing::info!("this tab is not implemented yet");
                HomeAction::None
            }
            EMPTY_LANE if self.mode == Mode::Empty => HomeAction::Settings,
            HERO_LANE => match f.col {
                0 => HomeAction::Play {
                    item: self.hero_item,
                    episode: self.hero_episode,
                },
                1 => HomeAction::Details {
                    item: self.hero_item,
                    episode: self.hero_episode,
                    progress: self.hero_progress,
                },
                _ => {
                    self.toggle_list(ui, self.hero_item);
                    HomeAction::None
                }
            },
            // Continue watching resumes; any other card opens its details.
            _ => match self.entry_at(f) {
                Some(e) if e.progress.is_some() => HomeAction::Play {
                    item: e.item,
                    episode: e.episode,
                },
                Some(e) => HomeAction::Details {
                    item: e.item,
                    episode: e.episode,
                    progress: e.progress,
                },
                None => self.see_all_at(f.lane),
            },
        }
    }

    /// Push focus, hero and backdrop to the window.
    pub fn sync(&mut self, ui: &AppWindow) {
        let f = self.focus.focus().unwrap_or_default();
        crate::set_focus(ui, crate::FocusScopeId::Home, f, true);

        if let Some(e) = self.entry_at(f).cloned() {
            self.hero_item = e.item;
            self.hero_episode = e.episode;
            self.hero_progress = e.progress;
        }
        if !self.sync_hero(ui) {
            return;
        }
        self.sync_backdrop(ui);
        self.prefetch_neighbours();
    }

    /// Push the hero text. Returns false when there is no hero item.
    fn sync_hero(&self, ui: &AppWindow) -> bool {
        let Some(item) = self.item(self.hero_item).cloned() else {
            ui.set_hero(HeroData::default());
            return false;
        };

        let eyebrow = match (item.kind, self.hero_episode, self.hero_progress) {
            (_, Some((s, n)), Some(_)) => format!("CONTINUE  ·  SEASON {s}, EPISODE {n}"),
            (_, None, Some(p)) => format!("CONTINUE  ·  {}% WATCHED", (p * 100.0).round()),
            (Kind::Series { .. }, _, _) => "SERIES".to_owned(),
            (Kind::Movie, _, _) => "FILM".to_owned(),
        };
        ui.set_hero(HeroData {
            eyebrow: eyebrow.into(),
            title: item.title.as_str().into(),
            meta: item.meta_line().into(),
            rating: item.rating.as_str().into(),
            description: item.description.as_str().into(),
            in_list: self.in_list.contains(&item.id),
        });
        true
    }

    /// Crossfade to the hero item's backdrop, if it has been rendered yet
    /// (otherwise the previous one stays until it arrives).
    fn sync_backdrop(&mut self, ui: &AppWindow) {
        if self.backdrop_item == self.hero_item {
            return;
        }
        let Some(img) = self.art.backdrop.get(&self.hero_item).cloned() else {
            self.request_backdrop(self.hero_item);
            return;
        };
        self.backdrop_item = self.hero_item;
        // Load the new art into the hidden layer, then flip to crossfade.
        self.backdrop_b = !self.backdrop_b;
        if self.backdrop_b {
            ui.set_backdrop_b(img);
        } else {
            ui.set_backdrop_a(img);
        }
        ui.set_backdrop_show_b(self.backdrop_b);
    }

    /// Ask the network worker for an item's backdrop (real items only).
    pub fn request_backdrop(&mut self, id: u32) {
        let Some(tx) = &self.requests else { return };
        let Some(url) = self.item(id).and_then(|i| i.backdrop_url.clone()) else {
            return;
        };
        let key = self.item(id).and_then(|i| i.source.clone());
        if self.requested_backdrops.insert(id) {
            let _ = tx.send(Request::Backdrop { item: id, key, url });
        }
    }

    /// Prefetch backdrops for the items next to the focused one.
    fn prefetch_neighbours(&mut self) {
        let Some(f) = self.focus.focus() else { return };
        let Some(row) = f
            .lane
            .checked_sub(FIRST_ROW_LANE)
            .and_then(|r| self.catalog.rows.get(r))
        else {
            return;
        };
        let ids: Vec<u32> = [f.col.wrapping_sub(1), f.col + 1]
            .iter()
            .filter_map(|&c| row.entries.get(c))
            .map(|e| e.item)
            .collect();
        for id in ids {
            self.request_backdrop(id);
        }
    }

    /// Whether card id `id` still means the title art was fetched for.
    /// Ids are reassigned when the home rows rebuild (after playback, a
    /// sync, a profile switch), and art still downloading for the old rows
    /// would otherwise land on a different title.
    pub fn same_title(&self, id: u32, key: &crate::sources::ItemKey) -> bool {
        self.item(id).is_some_and(|i| &i.source == key)
    }

    /// A poster finished downloading: swap it into every card showing it.
    pub fn add_poster(&mut self, id: u32, buf: SharedPixelBuffer<Rgba8Pixel>) {
        let img = Image::from_rgba8(buf);
        self.art.poster.insert(id, img.clone());
        self.set_cell_art(id, &img, false);
    }

    /// 16:9 art arrived for a Continue watching card.
    pub fn add_thumb(&mut self, id: u32, buf: SharedPixelBuffer<Rgba8Pixel>) {
        let img = Image::from_rgba8(buf);
        self.art.thumb.insert(id, img.clone());
        self.set_cell_art(id, &img, true);
    }

    /// Put `img` on the shown cards of `id`: poster rows, or landscape rows
    /// (which take a poster only until their 16:9 art arrives).
    fn set_cell_art(&mut self, id: u32, img: &Image, landscape: bool) {
        let has_thumb = self.art.thumb.contains_key(&id);
        for &(r, c) in self.cells.get(&id).map(Vec::as_slice).unwrap_or_default() {
            let Some(model) = self.row_cards.get(r) else {
                continue;
            };
            let row_landscape = self
                .catalog
                .rows
                .get(r)
                .is_some_and(|row| row.style == RowStyle::Landscape);
            if row_landscape != landscape && !(row_landscape && !has_thumb) {
                continue;
            }
            if let Some(mut card) = model.row_data(c) {
                card.art = img.clone();
                model.set_row_data(c, card);
            }
        }
    }

    /// A backdrop finished rendering in the background.
    pub fn add_backdrop(&mut self, ui: &AppWindow, id: u32, buf: SharedPixelBuffer<Rgba8Pixel>) {
        self.art.backdrop.insert(id, Image::from_rgba8(buf));
        if id == self.hero_item {
            self.sync_backdrop(ui);
        }
    }

    /// Item ids in the order their backdrops are likely needed.
    pub fn backdrop_order(&self) -> Vec<u32> {
        let mut seen = HashSet::new();
        let rows = self
            .catalog
            .rows
            .iter()
            .flat_map(|r| r.entries.iter().map(|e| e.item));
        let rest = self.catalog.items.iter().map(|i| i.id);
        std::iter::once(self.hero_item)
            .chain(rows)
            .chain(rest)
            .filter(|id| seen.insert(*id))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;

    fn home() -> Home {
        let art = ArtSet {
            poster: HashMap::new(),
            thumb: HashMap::new(),
            backdrop: HashMap::new(),
        };
        Home::new(catalog::mock(), art)
    }

    #[test]
    fn starts_on_first_card_and_back_climbs_to_nav() {
        let mut h = home();
        assert_eq!(h.focus.focus(), Some(Focus::new(FIRST_ROW_LANE, 0)));
        h.focus.focus_at(FIRST_ROW_LANE + 1, 4);
        assert!(h.back(), "back goes to the start of the row");
        assert_eq!(h.focus.focus(), Some(Focus::new(FIRST_ROW_LANE + 1, 0)));
        assert!(h.back(), "then to the nav bar, on the active tab");
        assert_eq!(h.focus.focus(), Some(Focus::new(NAV_LANE, 0)));
        assert!(!h.back(), "nothing above the nav bar");
    }

    #[test]
    fn lanes_match_layout() {
        let h = home();
        assert_eq!(h.focus.len(NAV_LANE), NAV_LEN);
        assert_eq!(h.focus.len(HERO_LANE), HERO_BUTTONS);
        for (i, row) in h.catalog.rows.iter().enumerate() {
            // Rows with a catalog end with a "See all" tile.
            assert_eq!(
                h.focus.len(FIRST_ROW_LANE + i),
                row.entries.len() + usize::from(row.source.is_some())
            );
        }
    }

    #[test]
    fn backdrop_order_starts_with_hero_and_has_no_duplicates() {
        let h = home();
        let order = h.backdrop_order();
        assert_eq!(order[0], h.hero_item);
        assert_eq!(order.len(), h.catalog.items.len());
    }
}
