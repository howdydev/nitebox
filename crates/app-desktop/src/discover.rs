//! Discover: browse one add-on catalog as an endless poster grid, filtered by
//! type, catalog and genre, with a side panel for the selected title. "See
//! all" on a home row opens the same page preset to that row's catalog.
//!
//! Focus lanes (scope `discover`):
//! * 0: back, then the type, catalog and genre dropdowns.
//! * 1: the grid; `col` is the flat index of the card.
//! * 2: the side panel's buttons.
//! * 3: the open dropdown's options.

use crate::catalog::CatalogSource;
use crate::focus::Focus;
use crate::input::Command;

pub const TOP: usize = 0;
pub const GRID: usize = 1;
pub const PANEL: usize = 2;
pub const DROPDOWN: usize = 3;
/// Back, type, catalog, genre.
pub const TOP_LEN: usize = 4;
/// Titles per page when the add-on does not say (Stremio uses 100, Cinemeta 50).
pub const MOCK_PAGE: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelButton {
    Open,
    Trailer,
    List,
    Watched,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoverAction {
    None,
    Close,
    /// Movies play; series open their page (episodes first).
    Open(u32),
    Menu(u32),
    Trailer(u32),
    ToggleList(u32),
    ToggleWatched(u32),
    /// The filters changed: start over.
    Reload,
    /// Selection changed: the panel wants full meta for this title.
    Select(u32),
}

#[derive(Debug, Clone)]
pub struct Discover {
    pub sources: Vec<CatalogSource>,
    /// Distinct types, in source order.
    pub types: Vec<String>,
    pub type_idx: usize,
    /// Index into `sources`.
    pub source: usize,
    pub genre: Option<String>,
    pub title: String,
    pub items: Vec<u32>,
    /// Bumped on every new query; pages for older queries are dropped.
    pub query: u64,
    pub loading: bool,
    pub done: bool,
    pub error: Option<String>,
    pub focus: Focus,
    pub selected: Option<usize>,
    pub cols: usize,
    /// Which filter's options are open (0 type, 1 catalog, 2 genre).
    pub dropdown: Option<usize>,
    pub option: usize,
    grid_memory: usize,
    /// Trailer known for the selected title.
    pub has_trailer: bool,
    /// Shown instead of the genre value (a person's name when the genre
    /// is their TMDB id).
    pub genre_label: Option<String>,
}

pub fn type_label(t: &str) -> String {
    match t {
        "movie" => "Movies".into(),
        "series" => "Series".into(),
        "tv" => "TV".into(),
        "channel" => "Channels".into(),
        other => {
            let mut c = other.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        }
    }
}

impl Discover {
    /// Open on `source` (See all) or on the first catalog.
    pub fn new(sources: Vec<CatalogSource>, source: Option<usize>, title: Option<String>) -> Self {
        let mut types: Vec<String> = Vec::new();
        for s in &sources {
            if !types.contains(&s.type_) {
                types.push(s.type_.clone());
            }
        }
        let source = source.filter(|&i| i < sources.len()).unwrap_or(0);
        let type_idx = sources
            .get(source)
            .and_then(|s| types.iter().position(|t| *t == s.type_))
            .unwrap_or(0);
        let mut d = Self {
            types,
            type_idx,
            source,
            genre: None,
            title: title.unwrap_or_else(|| "Discover".into()),
            items: Vec::new(),
            query: 0,
            loading: false,
            done: false,
            error: None,
            focus: Focus::new(GRID, 0),
            selected: None,
            cols: 6,
            dropdown: None,
            option: 0,
            grid_memory: 0,
            has_trailer: false,
            genre_label: None,
            sources,
        };
        d.fix_genre();
        d.restart();
        d
    }

    /// Preset the genre filter (a genre row's "See all"); ignored when the
    /// catalog does not offer it.
    pub fn set_genre(&mut self, genre: Option<String>) {
        self.genre = genre;
        self.fix_genre();
        self.restart();
    }

    pub fn current(&self) -> Option<&CatalogSource> {
        self.sources.get(self.source)
    }

    /// Catalogs of the chosen type (indices into `sources`).
    fn catalogs(&self) -> Vec<usize> {
        let t = self.types.get(self.type_idx);
        (0..self.sources.len())
            .filter(|&i| Some(&self.sources[i].type_) == t)
            .collect()
    }

    fn fix_genre(&mut self) {
        let Some(s) = self.current() else { return };
        let keep = self.genre.as_ref().is_some_and(|g| s.genres.contains(g));
        if !keep {
            self.genre = if s.genre_required {
                s.genres.first().cloned()
            } else {
                None
            };
        }
    }

    /// Start a new query: clear the grid and ask for the first page.
    fn restart(&mut self) {
        self.query += 1;
        self.items.clear();
        self.selected = None;
        self.done = self.sources.is_empty();
        self.loading = false;
        self.error = None;
        self.grid_memory = 0;
        self.has_trailer = false;
        if self.focus.lane == GRID || self.focus.lane == PANEL {
            self.focus = Focus::new(GRID, 0);
        }
    }

    /// The labels on the three dropdowns.
    pub fn filter_labels(&self) -> [String; 3] {
        let ty = self
            .types
            .get(self.type_idx)
            .map(|t| type_label(t))
            .unwrap_or_default();
        let cat = self.current().map(|s| s.name.clone()).unwrap_or_default();
        let genre = self
            .genre_label
            .clone()
            .or_else(|| self.genre.clone())
            .unwrap_or_else(|| "All genres".into());
        [ty, cat, genre]
    }

    /// The options of a dropdown and the chosen one.
    pub fn options(&self, which: usize) -> (Vec<String>, usize) {
        match which {
            0 => (
                self.types.iter().map(|t| type_label(t)).collect(),
                self.type_idx,
            ),
            1 => {
                let cats = self.catalogs();
                // The add-on name is added when two catalogs share a name.
                let names: Vec<String> = cats
                    .iter()
                    .map(|&i| {
                        let s = &self.sources[i];
                        let dup = cats
                            .iter()
                            .filter(|&&j| self.sources[j].name == s.name)
                            .count()
                            > 1;
                        if dup {
                            format!("{} · {}", s.name, s.addon_name)
                        } else {
                            s.name.clone()
                        }
                    })
                    .collect();
                let sel = cats.iter().position(|&i| i == self.source).unwrap_or(0);
                (names, sel)
            }
            _ => {
                let Some(s) = self.current() else {
                    return (Vec::new(), 0);
                };
                let mut v = Vec::new();
                if !s.genre_required {
                    v.push("All genres".to_owned());
                }
                v.extend(s.genres.iter().cloned());
                let sel = match &self.genre {
                    Some(g) => v.iter().position(|x| x == g).unwrap_or(0),
                    None => 0,
                };
                if let Some(label) = &self.genre_label {
                    return (vec![label.clone()], 0);
                }
                (v, sel)
            }
        }
    }

    /// Apply a dropdown choice. Returns true when the query changed.
    fn choose(&mut self, which: usize, index: usize) -> bool {
        let before = (self.source, self.genre.clone());
        match which {
            0 => {
                if index >= self.types.len() {
                    return false;
                }
                if index != self.type_idx {
                    self.type_idx = index;
                    // Keep the same kind of catalog (Popular -> Popular) if the
                    // new type has one.
                    let name = self.current().map(|s| s.name.clone());
                    let cats = self.catalogs();
                    self.source = cats
                        .iter()
                        .copied()
                        .find(|&i| Some(&self.sources[i].name) == name.as_ref())
                        .or(cats.first().copied())
                        .unwrap_or(0);
                }
            }
            1 => {
                if let Some(&i) = self.catalogs().get(index) {
                    self.source = i;
                }
            }
            _ => {
                let (opts, _) = self.options(2);
                let Some(o) = opts.get(index) else {
                    return false;
                };
                let all = self.current().is_some_and(|s| !s.genre_required) && index == 0;
                self.genre = (!all).then(|| o.clone());
            }
        }
        self.fix_genre();
        if (self.source, self.genre.clone()) != before {
            self.title = "Discover".into();
            self.restart();
            true
        } else {
            false
        }
    }

    /// The next page to fetch, if the grid wants more: `(query, skip)`.
    /// Marks the page as loading.
    pub fn next_page(&mut self) -> Option<(u64, usize)> {
        if self.loading || self.done || self.error.is_some() {
            return None;
        }
        self.loading = true;
        Some((self.query, self.items.len()))
    }

    /// A page arrived. Titles already shown are skipped; an empty page (or
    /// one with nothing new) ends the catalog.
    pub fn add_page(&mut self, query: u64, result: Result<Vec<u32>, String>) -> bool {
        if query != self.query {
            return false;
        }
        self.loading = false;
        match result {
            Ok(ids) => {
                let before = self.items.len();
                for id in ids {
                    if !self.items.contains(&id) {
                        self.items.push(id);
                    }
                }
                if self.items.len() == before {
                    self.done = true;
                }
            }
            Err(e) if self.items.is_empty() => self.error = Some(e),
            // A later page failed: stop paging quietly.
            Err(_) => self.done = true,
        }
        true
    }

    pub fn selected_item(&self) -> Option<u32> {
        self.selected.and_then(|i| self.items.get(i).copied())
    }

    pub fn panel_buttons(&self) -> Vec<PanelButton> {
        if self.selected_item().is_none() {
            return Vec::new();
        }
        let mut v = vec![PanelButton::Open];
        if self.has_trailer {
            v.push(PanelButton::Trailer);
        }
        v.extend([PanelButton::List, PanelButton::Watched]);
        v
    }

    fn select(&mut self, i: usize) -> DiscoverAction {
        if self.selected == Some(i) {
            return DiscoverAction::None;
        }
        let Some(&id) = self.items.get(i) else {
            return DiscoverAction::None;
        };
        self.selected = Some(i);
        self.has_trailer = false;
        DiscoverAction::Select(id)
    }

    /// Focus a grid card from the keyboard: it is selected too.
    fn grid_to(&mut self, i: usize) -> DiscoverAction {
        let i = i.min(self.items.len().saturating_sub(1));
        self.focus = Focus::new(GRID, i);
        self.grid_memory = i;
        self.select(i)
    }

    /// Near the end of what is loaded (the next rows are the last ones).
    pub fn near_end(&self) -> bool {
        self.focus.lane == GRID && self.focus.col + self.cols * 2 >= self.items.len()
    }

    pub fn command(&mut self, cmd: Command) -> (bool, DiscoverAction) {
        use Command as C;
        if let Some(which) = self.dropdown {
            let (opts, _) = self.options(which);
            match cmd {
                C::Up | C::Prev => self.option = self.option.saturating_sub(1),
                C::Down | C::Next => {
                    self.option = (self.option + 1).min(opts.len().saturating_sub(1))
                }
                C::Activate => {
                    self.dropdown = None;
                    self.focus = Focus::new(TOP, which + 1);
                    if self.choose(which, self.option) {
                        return (true, DiscoverAction::Reload);
                    }
                }
                C::Back | C::Menu | C::Left | C::Right => {
                    self.dropdown = None;
                    self.focus = Focus::new(TOP, which + 1);
                }
                _ => {}
            }
            return (true, DiscoverAction::None);
        }
        let n = self.items.len();
        let cols = self.cols.max(1);
        let f = self.focus;
        let action = match (f.lane, cmd) {
            (_, C::Back) if f.lane == PANEL => {
                let i = self.selected.unwrap_or(self.grid_memory);
                self.focus = Focus::new(GRID, i);
                DiscoverAction::None
            }
            (_, C::Back) => DiscoverAction::Close,
            (TOP, C::Left | C::Prev) => {
                self.focus.col = f.col.saturating_sub(1);
                DiscoverAction::None
            }
            (TOP, C::Right | C::Next) => {
                self.focus.col = (f.col + 1).min(TOP_LEN - 1);
                DiscoverAction::None
            }
            (TOP, C::Down) if n > 0 => self.grid_to(self.grid_memory),
            (TOP, C::Activate) => return (true, self.activate_top(f.col)),
            (GRID, C::Left) if !f.col.is_multiple_of(cols) => self.grid_to(f.col - 1),
            (GRID, C::Right | C::Next) if f.col % cols < cols - 1 && f.col + 1 < n => {
                self.grid_to(f.col + 1)
            }
            (GRID, C::Right) if self.selected.is_some() => {
                self.focus = Focus::new(PANEL, 0);
                DiscoverAction::None
            }
            (GRID, C::Prev) if f.col > 0 => self.grid_to(f.col - 1),
            (GRID, C::Up) if f.col >= cols => self.grid_to(f.col - cols),
            (GRID, C::Up) => {
                self.grid_memory = f.col;
                self.focus = Focus::new(TOP, 1);
                DiscoverAction::None
            }
            (GRID, C::Down) if f.col + cols < n => self.grid_to(f.col + cols),
            // Down from the row above a shorter last row: its last card.
            (GRID, C::Down) if (f.col / cols + 1) * cols < n => self.grid_to(n - 1),
            (GRID, C::Activate | C::PlayPause) => match self.items.get(f.col) {
                Some(&id) => DiscoverAction::Open(id),
                None => DiscoverAction::None,
            },
            (GRID, C::Menu) => match self.items.get(f.col) {
                Some(&id) => DiscoverAction::Menu(id),
                None => DiscoverAction::None,
            },
            (PANEL, C::Left) if f.col == 0 => {
                let i = self.selected.unwrap_or(self.grid_memory);
                self.focus = Focus::new(GRID, i);
                DiscoverAction::None
            }
            (PANEL, C::Left | C::Prev) => {
                self.focus.col -= 1;
                DiscoverAction::None
            }
            (PANEL, C::Right | C::Next) => {
                self.focus.col = (f.col + 1).min(self.panel_buttons().len().saturating_sub(1));
                DiscoverAction::None
            }
            (PANEL, C::Activate) => self.press_panel(f.col),
            (PANEL, C::Menu) => match self.selected_item() {
                Some(id) => DiscoverAction::Menu(id),
                None => DiscoverAction::None,
            },
            (_, C::Up | C::Down | C::Left | C::Right | C::Next | C::Prev) => DiscoverAction::None,
            _ => return (false, DiscoverAction::None),
        };
        (true, action)
    }

    fn activate_top(&mut self, col: usize) -> DiscoverAction {
        match col {
            0 => DiscoverAction::Close,
            c => {
                let which = c - 1;
                let (opts, sel) = self.options(which);
                if opts.is_empty() {
                    return DiscoverAction::None;
                }
                self.dropdown = Some(which);
                self.option = sel;
                DiscoverAction::None
            }
        }
    }

    fn press_panel(&mut self, col: usize) -> DiscoverAction {
        let Some(id) = self.selected_item() else {
            return DiscoverAction::None;
        };
        match self.panel_buttons().get(col) {
            Some(PanelButton::Open) => DiscoverAction::Open(id),
            Some(PanelButton::Trailer) => DiscoverAction::Trailer(id),
            Some(PanelButton::List) => DiscoverAction::ToggleList(id),
            Some(PanelButton::Watched) => DiscoverAction::ToggleWatched(id),
            None => DiscoverAction::None,
        }
    }

    /// Pointer over an element: focus follows, the selection does not.
    pub fn hover(&mut self, lane: usize, col: usize) {
        match lane {
            DROPDOWN if self.dropdown.is_some() => self.option = col,
            _ if self.dropdown.is_some() => {}
            TOP if col < TOP_LEN => self.focus = Focus::new(TOP, col),
            GRID if col < self.items.len() => self.focus = Focus::new(GRID, col),
            PANEL if col < self.panel_buttons().len() => self.focus = Focus::new(PANEL, col),
            _ => {}
        }
    }

    /// A click: cards are selected (a double click opens them).
    pub fn click(&mut self, lane: usize, col: usize) -> DiscoverAction {
        if let Some(which) = self.dropdown {
            self.dropdown = None;
            self.focus = Focus::new(TOP, which + 1);
            if lane == DROPDOWN && self.choose(which, col) {
                return DiscoverAction::Reload;
            }
            return DiscoverAction::None;
        }
        match lane {
            TOP => {
                self.focus = Focus::new(TOP, col);
                self.activate_top(col)
            }
            GRID if col < self.items.len() => {
                self.focus = Focus::new(GRID, col);
                self.grid_memory = col;
                self.select(col)
            }
            PANEL => {
                self.focus = Focus::new(PANEL, col);
                self.press_panel(col)
            }
            _ => DiscoverAction::None,
        }
    }

    pub fn double_click(&mut self, col: usize) -> DiscoverAction {
        match self.items.get(col) {
            Some(&id) => {
                self.focus = Focus::new(GRID, col);
                self.selected = Some(col);
                DiscoverAction::Open(id)
            }
            None => DiscoverAction::None,
        }
    }

    /// Where the shared focus state should point.
    pub fn ui_focus(&self) -> Focus {
        match self.dropdown {
            Some(_) => Focus::new(DROPDOWN, self.option),
            None => self.focus,
        }
    }

    /// The first page arrived and nothing is focused yet: select the first card.
    pub fn after_first_page(&mut self) -> Option<DiscoverAction> {
        if self.selected.is_none() && !self.items.is_empty() {
            let a = self.select(0);
            return Some(a);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(type_: &str, id: &str, name: &str, genres: &[&str], required: bool) -> CatalogSource {
        CatalogSource {
            addon_id: "a".into(),
            addon_name: "A".into(),
            type_: type_.into(),
            id: id.into(),
            name: name.into(),
            genres: genres.iter().map(|g| g.to_string()).collect(),
            genre_required: required,
            paged: true,
        }
    }

    fn discover() -> Discover {
        Discover::new(
            vec![
                src("movie", "top", "Popular", &["Action", "Drama"], false),
                src("movie", "year", "By year", &["2025", "2024"], true),
                src("series", "top", "Popular", &["Drama"], false),
            ],
            None,
            None,
        )
    }

    #[test]
    fn pages_append_and_end() {
        let mut d = discover();
        let (q, skip) = d.next_page().unwrap();
        assert_eq!(skip, 0);
        assert!(d.next_page().is_none(), "one page at a time");
        d.add_page(q, Ok((1..=10).collect()));
        let (q, skip) = d.next_page().unwrap();
        assert_eq!(skip, 10);
        // Stale answers are ignored.
        assert!(!d.add_page(q - 1, Ok(vec![99])));
        d.add_page(q, Ok(vec![9, 10]));
        assert!(d.done, "nothing new ends the catalog");
        assert_eq!(d.items.len(), 10);
    }

    #[test]
    fn filters_restart_and_keep_catalog_kind() {
        let mut d = discover();
        let (q, _) = d.next_page().unwrap();
        d.add_page(q, Ok(vec![1, 2, 3]));
        // Required genre picks the first option.
        assert!(d.choose(1, 1));
        assert_eq!(d.genre.as_deref(), Some("2025"));
        assert!(d.items.is_empty());
        // Series keeps "Popular"... via name; the genre is dropped.
        assert!(d.choose(1, 0));
        assert!(d.choose(0, 1));
        assert_eq!(d.current().unwrap().type_, "series");
        assert_eq!(d.filter_labels()[1], "Popular");
        assert_eq!(d.genre, None);
        assert!(!d.choose(2, 0), "All genres again: no change");
        assert!(d.choose(2, 1));
        assert_eq!(d.genre.as_deref(), Some("Drama"));
    }

    #[test]
    fn grid_navigation() {
        let mut d = discover();
        d.cols = 4;
        let (q, _) = d.next_page().unwrap();
        d.add_page(q, Ok((1..=10).collect()));
        d.grid_to(0);
        assert_eq!(d.command(Command::Down).1, DiscoverAction::Select(5));
        assert_eq!(d.focus, Focus::new(GRID, 4));
        d.command(Command::Right);
        d.command(Command::Right);
        d.command(Command::Right);
        assert_eq!(d.focus, Focus::new(GRID, 7));
        // Row end: into the panel, and back.
        d.command(Command::Right);
        assert_eq!(d.focus.lane, PANEL);
        d.command(Command::Left);
        assert_eq!(d.focus, Focus::new(GRID, 7));
        // Down onto the shorter last row.
        d.command(Command::Down);
        assert_eq!(d.focus, Focus::new(GRID, 9));
        // Up from the first row: the filters.
        d.grid_to(1);
        d.command(Command::Up);
        assert_eq!(d.focus.lane, TOP);
        assert_eq!(d.command(Command::Activate).1, DiscoverAction::None);
        assert_eq!(d.dropdown, Some(0));
        d.command(Command::Down);
        assert_eq!(d.command(Command::Activate).1, DiscoverAction::Reload);
        assert_eq!(d.current().unwrap().type_, "series");
    }

    #[test]
    fn clicks_select_and_double_click_opens() {
        let mut d = discover();
        let (q, _) = d.next_page().unwrap();
        d.add_page(q, Ok(vec![7, 8]));
        assert_eq!(d.click(GRID, 1), DiscoverAction::Select(8));
        assert_eq!(d.click(GRID, 1), DiscoverAction::None);
        assert_eq!(d.double_click(0), DiscoverAction::Open(7));
        d.hover(GRID, 1);
        assert_eq!(d.selected, Some(0), "hover does not select");
    }
}
