//! Home screen state: catalog, artwork, focus and hero / backdrop updates.

use crate::art::{self, Framing};
use crate::catalog::{Catalog, Entry, Item, Kind, RowStyle};
use crate::focus::{Focus, FocusModel, Move};
use crate::input::Command;
use crate::{AppWindow, CardData, HeroData, RowData};
use slint::{Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc;

pub const NAV_LANE: usize = 0;
pub const HERO_LANE: usize = 1;
pub const FIRST_ROW_LANE: usize = 2;
pub const TABS: [&str; 4] = ["Home", "Movies", "Series", "Library"];
/// Nav lane: the tabs, then search and settings.
pub const NAV_LEN: usize = TABS.len() + 2;
pub const HERO_BUTTONS: usize = 3;

/// Generated artwork for every item.
pub struct ArtSet {
    pub poster: HashMap<u32, Image>,
    pub thumb: HashMap<u32, Image>,
    /// Filled in the background as backdrops finish rendering.
    pub backdrop: HashMap<u32, Image>,
}

pub const BACKDROP_SIZE: (u32, u32) = (960, 540);

impl ArtSet {
    /// Render posters and thumbnails in parallel (a fraction of a second,
    /// even in debug builds).
    pub fn generate(catalog: &Catalog) -> Self {
        let ids: Vec<u32> = catalog.items.iter().map(|i| i.id).collect();
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
        let chunk = ids.len().div_ceil(threads).max(1);
        let buffers: Vec<_> = std::thread::scope(|s| {
            let handles: Vec<_> = ids
                .chunks(chunk)
                .map(|part| {
                    s.spawn(move || {
                        part.iter()
                            .map(|&id| {
                                let seed = u64::from(id);
                                (id, art::render(seed, 240, 360, Framing::Poster), art::render(seed, 400, 225, Framing::Thumb))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().expect("art thread")).collect()
        });
        let mut set = Self { poster: HashMap::new(), thumb: HashMap::new(), backdrop: HashMap::new() };
        for (id, p, t) in buffers {
            set.poster.insert(id, Image::from_rgba8(p));
            set.thumb.insert(id, Image::from_rgba8(t));
        }
        set
    }

    /// Render full-size backdrops on worker threads, roughly in `order`.
    /// Results arrive on the returned channel; the UI thread polls it.
    pub fn spawn_backdrops(order: Vec<u32>) -> mpsc::Receiver<(u32, SharedPixelBuffer<Rgba8Pixel>)> {
        let (tx, rx) = mpsc::channel();
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 4);
        for t in 0..threads {
            let ids: Vec<u32> = order.iter().copied().skip(t).step_by(threads).collect();
            let tx = tx.clone();
            std::thread::spawn(move || {
                for id in ids {
                    let (w, h) = BACKDROP_SIZE;
                    if tx.send((id, art::render(u64::from(id), w, h, Framing::Backdrop))).is_err() {
                        return;
                    }
                }
            });
        }
        rx
    }
}

/// What activating a home element asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeAction {
    None,
    Play { item: u32, episode: Option<(u8, u8)> },
}

pub struct Home {
    pub catalog: Catalog,
    pub art: ArtSet,
    pub focus: FocusModel,
    hero_item: u32,
    hero_episode: Option<(u8, u8)>,
    hero_progress: Option<f32>,
    backdrop_item: u32,
    backdrop_b: bool,
    in_list: HashSet<u32>,
    active_tab: usize,
}

impl Home {
    pub fn new(catalog: Catalog, art: ArtSet) -> Self {
        let mut lens = vec![NAV_LEN, HERO_BUTTONS];
        lens.extend(catalog.rows.iter().map(|r| r.entries.len()));
        let mut focus = FocusModel::new(lens);
        // Start on the first card of the first row.
        focus.focus_at(FIRST_ROW_LANE, 0);
        let first = catalog.rows.first().and_then(|r| r.entries.first()).cloned();
        let hero_item = first.as_ref().map_or(1, |e| e.item);
        Self {
            catalog,
            art,
            focus,
            hero_item,
            hero_episode: first.as_ref().and_then(|e| e.episode),
            hero_progress: first.as_ref().and_then(|e| e.progress),
            backdrop_item: u32::MAX,
            backdrop_b: true,
            in_list: HashSet::from([6, 22]),
            active_tab: 0,
        }
    }

    pub fn item(&self, id: u32) -> Option<&Item> {
        self.catalog.item(id)
    }

    fn entry_at(&self, f: Focus) -> Option<&Entry> {
        let row = f.lane.checked_sub(FIRST_ROW_LANE)?;
        self.catalog.rows.get(row)?.entries.get(f.col)
    }

    /// Build the static row models once.
    pub fn row_models(&self) -> ModelRc<RowData> {
        let mut posters = 0;
        let mut landscapes = 0;
        let rows: Vec<RowData> = self
            .catalog
            .rows
            .iter()
            .map(|row| {
                let landscape = row.style == RowStyle::Landscape;
                let cards: Vec<CardData> = row.entries.iter().filter_map(|e| self.card(e, landscape)).collect();
                let data = RowData {
                    title: row.title.into(),
                    landscape,
                    items: ModelRc::new(VecModel::from(cards)),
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
        ModelRc::new(VecModel::from(rows))
    }

    fn card(&self, e: &Entry, landscape: bool) -> Option<CardData> {
        let item = self.item(e.item)?;
        let art = if landscape { &self.art.thumb } else { &self.art.poster };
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
            format!("{} · {}", item.year, item.genres.first().copied().unwrap_or(""))
        };
        let badge = if !landscape && item.year >= 2026 { "NEW" } else { "" };
        Some(CardData {
            title: item.title.into(),
            subtitle: subtitle.into(),
            badge: badge.into(),
            art: art.get(&item.id).cloned().unwrap_or_default(),
            progress: e.progress.unwrap_or(-1.0),
        })
    }

    /// Initial push of everything to the window.
    pub fn install(&mut self, ui: &AppWindow) {
        ui.set_tabs(ModelRc::new(VecModel::from(TABS.iter().map(|&t| t.into()).collect::<Vec<slint::SharedString>>())));
        ui.set_rows(self.row_models());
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
            Command::Activate | Command::PlayPause => {
                let action = self.activate(ui);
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
        let Some(f) = self.focus.focus() else { return false };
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
        let Some(f) = self.focus.focus() else { return HomeAction::None };
        match f.lane {
            NAV_LANE if f.col < TABS.len() => {
                self.active_tab = f.col;
                ui.set_active_tab(f.col as i32);
                HomeAction::None
            }
            NAV_LANE => {
                tracing::info!("{} is not implemented yet", if f.col == TABS.len() { "search" } else { "settings" });
                HomeAction::None
            }
            HERO_LANE => match f.col {
                0 => HomeAction::Play { item: self.hero_item, episode: self.hero_episode },
                1 => {
                    tracing::info!("details page is not implemented yet");
                    HomeAction::None
                }
                _ => {
                    if !self.in_list.remove(&self.hero_item) {
                        self.in_list.insert(self.hero_item);
                    }
                    self.sync(ui);
                    HomeAction::None
                }
            },
            _ => match self.entry_at(f) {
                Some(e) => HomeAction::Play { item: e.item, episode: e.episode },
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
        let Some(item) = self.item(self.hero_item).cloned() else { return };

        let eyebrow = match (item.kind, self.hero_episode, self.hero_progress) {
            (_, Some((s, n)), Some(_)) => format!("CONTINUE  ·  SEASON {s}, EPISODE {n}"),
            (_, None, Some(p)) => format!("CONTINUE  ·  {}% WATCHED", (p * 100.0).round()),
            (Kind::Series { .. }, _, _) => "SERIES".to_owned(),
            (Kind::Movie, _, _) => "FILM".to_owned(),
        };
        ui.set_hero(HeroData {
            eyebrow: eyebrow.into(),
            title: item.title.into(),
            meta: item.meta_line().into(),
            rating: item.rating.into(),
            description: item.description.into(),
            in_list: self.in_list.contains(&item.id),
        });

        self.sync_backdrop(ui);
    }

    /// Crossfade to the hero item's backdrop, if it has been rendered yet
    /// (otherwise the previous one stays until it arrives).
    fn sync_backdrop(&mut self, ui: &AppWindow) {
        if self.backdrop_item == self.hero_item {
            return;
        }
        let Some(img) = self.art.backdrop.get(&self.hero_item).cloned() else { return };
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
        let rows = self.catalog.rows.iter().flat_map(|r| r.entries.iter().map(|e| e.item));
        let rest = self.catalog.items.iter().map(|i| i.id);
        std::iter::once(self.hero_item).chain(rows).chain(rest).filter(|id| seen.insert(*id)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;

    fn home() -> Home {
        let art = ArtSet { poster: HashMap::new(), thumb: HashMap::new(), backdrop: HashMap::new() };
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
