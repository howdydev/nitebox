//! Home screen state: catalog, artwork, focus and hero / backdrop updates.

use crate::art::{self, Framing};
use crate::catalog::{Catalog, Entry, Item, Kind, RowStyle};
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
pub const TABS: [&str; 4] = ["Home", "Movies", "Series", "Library"];
/// Nav lane: the tabs, then search and settings.
pub const NAV_LEN: usize = TABS.len() + 2;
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
type TitleRef = (u32, Option<(u8, u8)>, Option<f32>);

/// What activating a home element asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub enum HomeAction {
    None,
    Play {
        item: u32,
        episode: Option<(u8, u8)>,
    },
    /// Open the detail page.
    Details {
        item: u32,
        episode: Option<(u8, u8)>,
        progress: Option<f32>,
    },
    /// Open the context menu for a title (at the pointer, or centred).
    Menu {
        item: u32,
        episode: Option<(u8, u8)>,
        progress: Option<f32>,
        at_pointer: bool,
    },
    /// Install the add-on whose manifest URL is in the field.
    Install,
    /// Open the search screen.
    Search,
}

pub struct Home {
    pub catalog: Catalog,
    pub art: ArtSet,
    pub focus: FocusModel,
    pub mode: Mode,
    hero_item: u32,
    hero_episode: Option<(u8, u8)>,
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
}

pub const EXTRA_ID_BASE: u32 = 1_000_000;

impl Home {
    pub fn new(catalog: Catalog, art: ArtSet) -> Self {
        let mut h = Self {
            catalog: Catalog {
                items: Vec::new(),
                rows: Vec::new(),
            },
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
        };
        h.reset(catalog, Mode::Ready);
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
                lens.extend(catalog.rows.iter().map(|r| r.entries.len()));
            }
            Mode::Loading => lens.push(0),
            Mode::Empty => lens.extend([0, 2]),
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
        if self.requests.is_none() {
            // Mock catalog: a few titles start on the list.
            self.in_list = HashSet::from([6, 22]);
        }
    }

    /// Show real rows from the add-ons. Artwork arrives later.
    pub fn set_catalog(&mut self, ui: &AppWindow, catalog: Catalog) {
        self.art = ArtSet::empty();
        self.reset(catalog, Mode::Ready);
        self.install(ui);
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

    /// Watch progress of a title on the home rows, if it is being watched.
    pub fn progress_of(&self, id: u32, episode: Option<(u8, u8)>) -> Option<f32> {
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
    pub fn toggle_list(&mut self, ui: &AppWindow, id: u32) {
        if !self.in_list.remove(&id) {
            self.in_list.insert(id);
        }
        self.sync_hero(ui);
    }

    pub fn toggle_watched(&mut self, id: u32) {
        if !self.watched.remove(&id) {
            self.watched.insert(id);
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

    fn card(&self, e: &Entry, landscape: bool) -> Option<CardData> {
        let item = self.item(e.item)?;
        let art = if landscape {
            &self.art.thumb
        } else {
            &self.art.poster
        };
        let subtitle = if landscape {
            let left = e.progress.map(|p| {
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
        let badge = if !landscape && item.year >= 2026 {
            "NEW"
        } else {
            ""
        };
        Some(CardData {
            title: item.title.as_str().into(),
            subtitle: subtitle.into(),
            badge: badge.into(),
            art: art.get(&item.id).cloned().unwrap_or_default(),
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

    pub fn hover(&mut self, ui: &AppWindow, lane: usize, col: usize) {
        if self.focus.focus_at(lane, col) {
            self.sync(ui);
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
            NAV_LANE if f.col < TABS.len() => {
                self.active_tab = f.col;
                ui.set_active_tab(f.col as i32);
                HomeAction::None
            }
            NAV_LANE if f.col == TABS.len() => HomeAction::Search,
            NAV_LANE => {
                tracing::info!("settings is not implemented yet");
                HomeAction::None
            }
            EMPTY_LANE if self.mode == Mode::Empty => {
                if f.col == 1 {
                    HomeAction::Install
                } else {
                    HomeAction::None
                }
            }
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
                None => HomeAction::None,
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
        if self.requested_backdrops.insert(id) {
            let _ = tx.send(Request::Backdrop { item: id, url });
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

    /// A poster finished downloading: swap it into every card showing it.
    pub fn add_poster(&mut self, id: u32, buf: SharedPixelBuffer<Rgba8Pixel>) {
        let img = Image::from_rgba8(buf);
        self.art.poster.insert(id, img.clone());
        for &(r, c) in self.cells.get(&id).map(Vec::as_slice).unwrap_or_default() {
            let Some(model) = self.row_cards.get(r) else {
                continue;
            };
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
            assert_eq!(h.focus.len(FIRST_ROW_LANE + i), row.entries.len());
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

/// Turns wheel and trackpad deltas into row steps.
///
/// A mouse wheel notch is about 60 px, a trackpad sends many small deltas.
/// Deltas accumulate until they reach [`WHEEL_STEP`]; each event moves at
/// most one row and steps are at least [`WHEEL_MIN_GAP`] apart, so a fast
/// trackpad fling glides row by row instead of jumping to the bottom.
#[derive(Debug, Default)]
pub struct WheelSteps {
    acc: f32,
    last_event: Option<std::time::Instant>,
    last_step: Option<std::time::Instant>,
}

pub const WHEEL_STEP: f32 = 48.0;
pub const WHEEL_MIN_GAP: std::time::Duration = std::time::Duration::from_millis(90);
const WHEEL_IDLE_RESET: std::time::Duration = std::time::Duration::from_millis(350);

impl WheelSteps {
    /// Feed a vertical delta (pixels, positive = down). Returns -1, 0 or 1.
    pub fn push(&mut self, delta: f32, now: std::time::Instant) -> i32 {
        let idle = self
            .last_event
            .is_none_or(|t| now.duration_since(t) > WHEEL_IDLE_RESET);
        if idle || (self.acc != 0.0 && self.acc.signum() != delta.signum()) {
            self.acc = 0.0;
        }
        self.last_event = Some(now);
        self.acc += delta;
        if self.acc.abs() < WHEEL_STEP {
            return 0;
        }
        if self
            .last_step
            .is_some_and(|t| now.duration_since(t) < WHEEL_MIN_GAP)
        {
            // Too soon: keep at most one pending step.
            self.acc = self.acc.clamp(-WHEEL_STEP, WHEEL_STEP);
            return 0;
        }
        self.last_step = Some(now);
        let dir = self.acc.signum() as i32;
        self.acc = 0.0;
        dir
    }
}

#[cfg(test)]
mod wheel_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn one_notch_is_one_row() {
        let mut w = WheelSteps::default();
        let t = Instant::now();
        assert_eq!(w.push(60.0, t), 1);
        assert_eq!(w.push(-60.0, t + Duration::from_millis(500)), -1);
    }

    #[test]
    fn trackpad_deltas_accumulate_and_are_rate_limited() {
        let mut w = WheelSteps::default();
        let t = Instant::now();
        let mut steps = 0;
        // 40 events of 8 px over 400 ms = 320 px.
        for i in 0..40 {
            steps += w.push(8.0, t + Duration::from_millis(i * 10));
        }
        assert!((2..=5).contains(&steps), "{steps} steps");
    }

    #[test]
    fn direction_change_and_idle_reset() {
        let mut w = WheelSteps::default();
        let t = Instant::now();
        assert_eq!(w.push(30.0, t), 0);
        assert_eq!(
            w.push(-30.0, t + Duration::from_millis(10)),
            0,
            "reversal drops the partial step"
        );
        assert_eq!(
            w.push(30.0, t + Duration::from_millis(1000)),
            0,
            "idle resets"
        );
    }
}
