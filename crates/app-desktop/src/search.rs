//! Search screen state: the query, an on-screen keyboard for remotes and
//! gamepads, recent searches, and the results grid. Pure logic, no Slint
//! types, so it is unit tested; `main.rs` renders it.
//!
//! Layout: the keyboard on the left, results (or recent searches while the
//! query is empty) on the right. Results are one grid, best match first
//! whatever the type, with an All / Movies / Series filter row above it. Typing on a real keyboard always edits the
//! query, wherever focus is.

use crate::focus::{FocusModel, Move};
use crate::input::Command;
use mp_search::{Group, RecentSearches, SearchHit, SearchResults};

/// Posters per line in the results grid until the UI reports how many fit
/// (see [`Search::set_columns`]).
pub const COLUMNS: usize = 5;
/// Longest query kept (characters).
pub const MAX_QUERY: usize = 80;

/// Focus lanes reported by the UI: keyboard rows from 0, recent searches
/// from [`RECENT_LANE`], the filter row at [`FILTER_LANE`], result lines
/// from [`RESULT_LANE`].
pub const RECENT_LANE: usize = 20;
pub const FILTER_LANE: usize = 30;
pub const RESULT_LANE: usize = 40;

/// Which titles the results grid shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Movies,
    Series,
}

/// The filter row, left to right.
pub const FILTERS: [Filter; 3] = [Filter::All, Filter::Movies, Filter::Series];

impl Filter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Movies => "Movies",
            Self::Series => "Series",
        }
    }

    pub fn matches(self, hit: &SearchHit) -> bool {
        match self {
            Self::All => true,
            Self::Movies => hit.group() == Group::Movies,
            Self::Series => hit.group() == Group::Series,
        }
    }
}

/// The on-screen keyboard: six letter/digit rows and a row of wide keys.
pub const KEY_ROWS: [&[&str]; 6] = [
    &["a", "b", "c", "d", "e", "f"],
    &["g", "h", "i", "j", "k", "l"],
    &["m", "n", "o", "p", "q", "r"],
    &["s", "t", "u", "v", "w", "x"],
    &["y", "z", "1", "2", "3", "4"],
    &["5", "6", "7", "8", "9", "0"],
];
pub const KEY_COLS: usize = 6;
/// Wide keys on the last row, each two columns wide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WideKey {
    Space,
    Delete,
    Clear,
}
pub const WIDE_KEYS: [WideKey; 3] = [WideKey::Space, WideKey::Delete, WideKey::Clear];
pub const WIDE_ROW: usize = KEY_ROWS.len();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Keyboard,
    /// The All / Movies / Series row above the results.
    Filters,
    /// Recent searches (query empty) or results.
    List,
}

/// What the app should do after an input.
#[derive(Debug, Clone, PartialEq)]
pub enum SearchAction {
    None,
    /// The query changed: (re)start the debounce timer.
    QueryChanged,
    /// Search now, without waiting (Enter, or a recent search picked).
    SearchNow,
    /// Open the detail page for a hit.
    Open(SearchHit),
    /// Context menu for a hit.
    Menu {
        hit: SearchHit,
        at_pointer: bool,
    },
    Close,
}

/// One line of the results grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Index of the line's first hit in [`Search::hits`].
    pub start: usize,
    pub len: usize,
}

pub struct Search {
    pub query: String,
    pub zone: Zone,
    keys: FocusModel,
    list: FocusModel,
    /// Every hit, best first, whatever the filter.
    all: Vec<SearchHit>,
    pub filter: Filter,
    /// Focused chip in the filter row.
    filter_focus: usize,
    /// Hits the filter lets through, best first, and their grid lines.
    pub hits: Vec<SearchHit>,
    pub lines: Vec<Line>,
    /// Posters that fit on one grid line at the current window size.
    columns: usize,
    pub recents: RecentSearches,
    /// The query the results are for.
    pub results_for: String,
    pub searching: bool,
    pub sources: usize,
    pub pending: usize,
    pub errors: Vec<String>,
    /// Grid line scrolled to. Follows keyboard, remote and wheel moves
    /// only: the pointer never scrolls the page.
    pub scroll: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Nothing typed: recent searches.
    Idle,
    /// Too short to search.
    TooShort,
    /// Waiting for the first results.
    Searching,
    /// Results (some sources may still be answering).
    Results,
    /// Search finished with no hits.
    NoResults,
    /// No add-on can search and no TMDB key.
    NoSources,
}

impl Search {
    pub fn new(recents: RecentSearches) -> Self {
        let mut keys = FocusModel::new(key_lens());
        keys.focus_at(0, 0);
        let mut s = Self {
            query: String::new(),
            zone: Zone::Keyboard,
            keys,
            list: FocusModel::new(vec![]),
            all: Vec::new(),
            filter: Filter::All,
            filter_focus: 0,
            hits: Vec::new(),
            lines: Vec::new(),
            columns: COLUMNS,
            recents,
            results_for: String::new(),
            searching: false,
            sources: 0,
            pending: 0,
            errors: Vec::new(),
            scroll: 0,
        };
        s.rebuild_list();
        s
    }

    pub fn status(&self) -> Status {
        let chars = self.query.trim().chars().count();
        if chars == 0 {
            Status::Idle
        } else if chars < mp_search::MIN_QUERY_CHARS {
            Status::TooShort
        } else if !self.all.is_empty() {
            Status::Results
        } else if self.searching || self.results_for != normalise(&self.query) {
            Status::Searching
        } else if self.sources == 0 {
            Status::NoSources
        } else {
            Status::NoResults
        }
    }

    /// Whether the list zone shows recent searches.
    pub fn showing_recents(&self) -> bool {
        self.query.trim().is_empty()
    }

    /// How many results `filter` would show.
    pub fn filter_count(&self, filter: Filter) -> usize {
        self.all.iter().filter(|h| filter.matches(h)).count()
    }

    /// Whether the filter row is shown (there are results to filter).
    pub fn has_filters(&self) -> bool {
        !self.showing_recents() && !self.all.is_empty()
    }

    /// Focused keyboard key: (row, col); col counts wide keys on the last row.
    pub fn key_focus(&self) -> (usize, usize) {
        self.keys.focus().map_or((0, 0), |f| (f.lane, f.col))
    }

    /// Focus as the UI sees it: (lane, col) with the lane offsets above.
    pub fn focus(&self) -> (usize, usize) {
        match self.zone {
            Zone::Keyboard => self.key_focus(),
            Zone::Filters => (FILTER_LANE, self.filter_focus),
            Zone::List => match self.list.focus() {
                Some(f) if self.showing_recents() => (RECENT_LANE + f.lane, 0),
                Some(f) => (RESULT_LANE + f.lane, f.col),
                None => self.key_focus(),
            },
        }
    }

    /// The focused hit, if focus is on a result.
    pub fn focused_hit(&self) -> Option<&SearchHit> {
        if self.zone != Zone::List || self.showing_recents() {
            return None;
        }
        let f = self.list.focus()?;
        let line = self.lines.get(f.lane)?;
        self.hits.get(line.start + f.col)
    }

    // ---- query editing -----------------------------------------------------

    /// Text typed on a physical keyboard. Returns whether it was used.
    pub fn type_text(&mut self, text: &str) -> (bool, SearchAction) {
        if text == "\u{8}" {
            // Backspace: always consumed while searching, so holding it
            // down never falls through to "back" and closes the screen.
            return (true, self.delete());
        }
        if text == "\n" || text == "\r" {
            // The TV remote's OK arrives as Return: there it presses the
            // focused on-screen key (navigation), not "search now".
            if cfg!(target_os = "android") {
                return (false, SearchAction::None);
            }
            return (true, self.submit());
        }
        if text == "\u{7f}" {
            return (true, self.clear());
        }
        let printable: String = text
            .chars()
            .filter(|c| !c.is_control() && !('\u{e000}'..='\u{f8ff}').contains(c))
            .collect();
        if printable.is_empty() {
            return (false, SearchAction::None);
        }
        (true, self.insert(&printable))
    }

    fn insert(&mut self, s: &str) -> SearchAction {
        let room = MAX_QUERY.saturating_sub(self.query.chars().count());
        if room == 0 || (s == " " && (self.query.is_empty() || self.query.ends_with(' '))) {
            return SearchAction::None;
        }
        self.query.extend(s.chars().take(room));
        self.query_changed()
    }

    fn delete(&mut self) -> SearchAction {
        if self.query.pop().is_none() {
            return SearchAction::None;
        }
        self.query_changed()
    }

    fn clear(&mut self) -> SearchAction {
        if self.query.is_empty() {
            return SearchAction::None;
        }
        self.query.clear();
        self.query_changed()
    }

    /// Phone: the text field's whole query after an edit.
    pub fn edit_query(&mut self, q: &str) -> SearchAction {
        let q: String = q.chars().take(MAX_QUERY).collect();
        if q == self.query {
            return SearchAction::None;
        }
        self.query = q;
        self.query_changed()
    }

    /// Replace the query (a recent search was picked).
    pub fn set_query(&mut self, q: &str) -> SearchAction {
        self.query = q.chars().take(MAX_QUERY).collect();
        self.query_changed();
        SearchAction::SearchNow
    }

    fn query_changed(&mut self) -> SearchAction {
        let was_recents = self.zone == Zone::List && self.lines.is_empty();
        self.rebuild_list();
        if was_recents && !self.showing_recents() {
            self.zone = Zone::Keyboard;
        }
        SearchAction::QueryChanged
    }

    // ---- results -----------------------------------------------------------

    /// A search started for `query`.
    pub fn started(&mut self, query: &str) {
        self.searching = true;
        self.results_for = normalise(query);
    }

    /// Results (partial or final) for `query`. Ignored when the query has
    /// changed since.
    pub fn set_results(&mut self, query: &str, r: &SearchResults) {
        if normalise(query) != normalise(&self.query) {
            return;
        }
        // Keep the focused title focused as results reshuffle.
        let keep = self.focused_hit().map(|h| h.id.clone());
        self.results_for = normalise(query);
        self.searching = !r.is_complete();
        self.sources = r.sources;
        self.pending = r.pending;
        self.errors = r.errors.clone();
        self.all = r.hits.clone();
        self.apply_filter();
        if let Some(id) = keep
            && let Some(i) = self.hits.iter().position(|h| h.id == id)
            && let Some(line) = self
                .lines
                .iter()
                .position(|l| (l.start..l.start + l.len).contains(&i))
        {
            self.list.focus_at(line, i - self.lines[line].start);
        }
    }

    /// How many posters fit on one line of the grid, as laid out by the UI.
    /// Returns whether the grid changed.
    pub fn set_columns(&mut self, columns: usize) -> bool {
        let columns = columns.clamp(1, 12);
        if columns == self.columns {
            return false;
        }
        // Keep the focused title focused across the new line breaks.
        let keep = self.focused_hit().map(|h| h.id.clone());
        self.columns = columns;
        self.rebuild_list();
        if let Some(id) = keep
            && let Some(i) = self.hits.iter().position(|h| h.id == id)
        {
            self.list.focus_at(i / columns, i % columns);
            self.scroll = i / columns;
        }
        true
    }

    /// Show only the hits the current filter lets through.
    fn apply_filter(&mut self) {
        let f = self.filter;
        self.hits = self.all.iter().filter(|h| f.matches(h)).cloned().collect();
        self.rebuild_list();
    }

    /// Pick a filter (OK or click on its chip). Focus stays on the chip and
    /// the grid goes back to the top.
    pub fn set_filter(&mut self, filter: Filter) {
        if let Some(i) = FILTERS.iter().position(|&f| f == filter) {
            self.filter_focus = i;
        }
        if self.filter == filter {
            return;
        }
        self.filter = filter;
        self.scroll = 0;
        self.list = FocusModel::new(vec![]);
        self.apply_filter();
    }

    fn rebuild_list(&mut self) {
        let prev = self.list.focus();
        if self.showing_recents() {
            self.lines.clear();
            self.list = FocusModel::new(vec![1; self.recents.items().len()]);
        } else {
            self.lines = lines(&self.hits, self.columns);
            self.list = FocusModel::new(self.lines.iter().map(|l| l.len).collect());
        }
        self.scroll = self.scroll.min(self.list_lanes().saturating_sub(1));
        if let Some(f) = prev {
            let lane = f.lane.min(self.list_lanes().saturating_sub(1));
            if !self.list.focus_at(lane, f.col) {
                self.list
                    .focus_at(lane, self.list.len(lane).saturating_sub(1));
            }
        }
        if self.zone == Zone::List && self.list.focus().is_none() {
            self.zone = if self.has_filters() {
                Zone::Filters
            } else {
                Zone::Keyboard
            };
        }
        if self.zone == Zone::Filters && !self.has_filters() {
            self.zone = Zone::Keyboard;
        }
    }

    fn list_lanes(&self) -> usize {
        if self.showing_recents() {
            self.recents.items().len()
        } else {
            self.lines.len()
        }
    }

    // ---- input -------------------------------------------------------------

    pub fn command(&mut self, cmd: Command) -> (bool, SearchAction) {
        let out = self.command_inner(cmd);
        match self.zone {
            Zone::List => {
                if let Some(f) = self.list.focus() {
                    self.scroll = f.lane;
                }
            }
            Zone::Filters => self.scroll = 0,
            Zone::Keyboard => {}
        }
        out
    }

    fn command_inner(&mut self, cmd: Command) -> (bool, SearchAction) {
        match cmd {
            Command::Up | Command::Down | Command::Left | Command::Right => {
                (true, self.navigate(cmd))
            }
            Command::Next | Command::Prev => {
                let mv = if cmd == Command::Next {
                    Move::Next
                } else {
                    Move::Prev
                };
                match self.zone {
                    Zone::Keyboard => self.keys.go(mv),
                    Zone::List => self.list.go(mv),
                    Zone::Filters => {
                        self.filter_focus = if cmd == Command::Next {
                            (self.filter_focus + 1).min(FILTERS.len() - 1)
                        } else {
                            self.filter_focus.saturating_sub(1)
                        };
                        true
                    }
                };
                (true, SearchAction::None)
            }
            Command::Activate => (true, self.activate()),
            Command::Back => (true, self.back()),
            // Gamepad X / Y: delete and space, like most TV keyboards.
            Command::Subtitles => (true, self.delete()),
            Command::Audio => (true, self.insert(" ")),
            // Menu on a recent search removes it.
            Command::Menu if self.zone == Zone::List && self.showing_recents() => {
                if let Some(f) = self.list.focus() {
                    self.remove_recent(f.lane);
                }
                (true, SearchAction::None)
            }
            Command::Menu | Command::PlayPause => match self.focused_hit() {
                Some(h) if cmd == Command::Menu => (
                    true,
                    SearchAction::Menu {
                        hit: h.clone(),
                        at_pointer: false,
                    },
                ),
                Some(h) => (true, SearchAction::Open(h.clone())),
                None => (true, SearchAction::None),
            },
            _ => (false, SearchAction::None),
        }
    }

    fn navigate(&mut self, cmd: Command) -> SearchAction {
        match self.zone {
            Zone::Keyboard => {
                let (row, col) = self.key_focus();
                match cmd {
                    Command::Right if self.key_at_right_edge(row, col) => self.enter_list(),
                    Command::Down if row + 1 == WIDE_ROW => {
                        self.keys.focus_at(WIDE_ROW, col / 2);
                    }
                    Command::Down if row < WIDE_ROW => {
                        self.keys.focus_at(row + 1, col);
                    }
                    Command::Up if row == WIDE_ROW => {
                        self.keys.focus_at(WIDE_ROW - 1, col * 2);
                    }
                    Command::Up if row > 0 => {
                        self.keys.focus_at(row - 1, col);
                    }
                    Command::Left => {
                        self.keys.go(Move::Left);
                    }
                    Command::Right => {
                        self.keys.go(Move::Right);
                    }
                    _ => {}
                }
            }
            Zone::Filters => match cmd {
                Command::Left if self.filter_focus == 0 => self.zone = Zone::Keyboard,
                Command::Left => self.filter_focus -= 1,
                Command::Right => {
                    self.filter_focus = (self.filter_focus + 1).min(FILTERS.len() - 1);
                }
                Command::Down if self.list.focus().is_some() => {
                    self.list.focus_at(0, 0);
                    self.zone = Zone::List;
                }
                _ => {}
            },
            Zone::List => {
                let col = self.list.focus().map_or(0, |f| f.col);
                let lane = self.list.focus().map_or(0, |f| f.lane);
                match cmd {
                    Command::Left if col == 0 => self.zone = Zone::Keyboard,
                    // Up from the first line reaches the filter row.
                    Command::Up if lane == 0 && self.has_filters() => {
                        self.filter_focus =
                            FILTERS.iter().position(|&f| f == self.filter).unwrap_or(0);
                        self.zone = Zone::Filters;
                    }
                    Command::Left => {
                        self.list.go(Move::Left);
                    }
                    Command::Right => {
                        self.list.go(Move::Right);
                    }
                    // Straight up and down the grid, not to a remembered column.
                    Command::Up | Command::Down => {
                        let lane = self.list.focus().map_or(0, |f| f.lane);
                        let target = if cmd == Command::Up {
                            lane.checked_sub(1)
                        } else {
                            Some(lane + 1)
                        };
                        if let Some(t) = target.filter(|&t| self.list.len(t) > 0) {
                            self.list.focus_at(t, col.min(self.list.len(t) - 1));
                        }
                    }
                    _ => {}
                }
            }
        }
        SearchAction::None
    }

    fn key_at_right_edge(&self, row: usize, col: usize) -> bool {
        if row == WIDE_ROW {
            col + 1 == WIDE_KEYS.len()
        } else {
            col + 1 == KEY_COLS
        }
    }

    fn enter_list(&mut self) {
        if let Some(f) = self.list.focus() {
            // From the keyboard, land on the first card of the line in
            // view, not on a column remembered from earlier.
            if !self.showing_recents() {
                self.list.focus_at(f.lane, 0);
            }
            self.zone = Zone::List;
        } else if self.has_filters() {
            // The filter shows nothing: let the user change it.
            self.zone = Zone::Filters;
        }
    }

    fn activate(&mut self) -> SearchAction {
        match self.zone {
            Zone::Keyboard => {
                let (row, col) = self.key_focus();
                if row == WIDE_ROW {
                    match WIDE_KEYS[col.min(WIDE_KEYS.len() - 1)] {
                        WideKey::Space => self.insert(" "),
                        WideKey::Delete => self.delete(),
                        WideKey::Clear => self.clear(),
                    }
                } else {
                    let key = KEY_ROWS[row][col];
                    self.insert(key)
                }
            }
            Zone::Filters => {
                let f = FILTERS[self.filter_focus.min(FILTERS.len() - 1)];
                self.set_filter(f);
                SearchAction::None
            }
            Zone::List if self.showing_recents() => {
                let Some(f) = self.list.focus() else {
                    return SearchAction::None;
                };
                let Some(q) = self.recents.items().get(f.lane).cloned() else {
                    return SearchAction::None;
                };
                self.zone = Zone::Keyboard;
                self.set_query(&q)
            }
            Zone::List => match self.focused_hit() {
                Some(h) => {
                    let hit = h.clone();
                    self.remember_query();
                    SearchAction::Open(hit)
                }
                None => SearchAction::None,
            },
        }
    }

    /// Enter on a physical keyboard: search now and jump to the results.
    pub fn submit(&mut self) -> SearchAction {
        if self.zone != Zone::Keyboard {
            return self.activate();
        }
        if self.query.trim().chars().count() < mp_search::MIN_QUERY_CHARS {
            return SearchAction::None;
        }
        self.remember_query();
        self.enter_list();
        SearchAction::SearchNow
    }

    /// Back: results -> keyboard -> clear the query -> close.
    fn back(&mut self) -> SearchAction {
        if self.zone != Zone::Keyboard {
            self.zone = Zone::Keyboard;
            return SearchAction::None;
        }
        SearchAction::Close
    }

    pub fn remember_query(&mut self) {
        let q = self.query.trim().to_owned();
        if q.chars().count() >= mp_search::MIN_QUERY_CHARS {
            self.recents.push(&q);
        }
    }

    pub fn remove_recent(&mut self, index: usize) {
        if let Some(q) = self.recents.items().get(index).cloned() {
            self.recents.remove(&q);
            self.rebuild_list();
        }
    }

    pub fn clear_recents(&mut self) {
        self.recents.clear();
        self.rebuild_list();
    }

    // ---- pointer -----------------------------------------------------------

    /// Map a UI lane to (zone, model lane).
    fn locate(&self, lane: usize) -> (Zone, usize) {
        if lane >= RESULT_LANE {
            (Zone::List, lane - RESULT_LANE)
        } else if lane >= FILTER_LANE {
            (Zone::Filters, lane - FILTER_LANE)
        } else if lane >= RECENT_LANE {
            (Zone::List, lane - RECENT_LANE)
        } else {
            (Zone::Keyboard, lane)
        }
    }

    /// Returns whether focus changed.
    pub fn hover(&mut self, lane: usize, col: usize) -> bool {
        let before = (self.zone, self.focus());
        let (zone, l) = self.locate(lane);
        let ok = match zone {
            Zone::Keyboard => {
                self.keys.focus_at(l, col);
                self.keys
                    .focus()
                    .is_some_and(|f| f.lane == l && f.col == col)
            }
            Zone::Filters => {
                let ok = l == 0 && col < FILTERS.len() && self.has_filters();
                if ok {
                    self.filter_focus = col;
                }
                ok
            }
            Zone::List => {
                self.list.focus_at(l, col);
                self.list
                    .focus()
                    .is_some_and(|f| f.lane == l && f.col == col)
            }
        };
        if ok {
            self.zone = zone;
        }
        (self.zone, self.focus()) != before
    }

    pub fn click(&mut self, lane: usize, col: usize) -> SearchAction {
        self.hover(lane, col);
        let (zone, _) = self.locate(lane);
        if self.zone != zone {
            return SearchAction::None;
        }
        self.activate()
    }

    pub fn context(&mut self, lane: usize, col: usize) -> SearchAction {
        self.hover(lane, col);
        match self.focused_hit() {
            Some(h) => SearchAction::Menu {
                hit: h.clone(),
                at_pointer: true,
            },
            None => SearchAction::None,
        }
    }

    /// Mouse wheel over the results: one line per notch.
    pub fn wheel(&mut self, down: bool) -> bool {
        if self.list.focus().is_none() {
            return false;
        }
        self.zone = Zone::List;
        let moved = self.list.go(if down { Move::Down } else { Move::Up });
        if let Some(f) = self.list.focus() {
            self.scroll = f.lane;
        }
        moved
    }
}

fn key_lens() -> Vec<usize> {
    let mut v: Vec<usize> = KEY_ROWS.iter().map(|r| r.len()).collect();
    v.push(WIDE_KEYS.len());
    v
}

fn normalise(q: &str) -> String {
    mp_search::Query::parse(q)
        .map(|q| q.key())
        .unwrap_or_default()
}

/// Split hits into grid lines of `columns`.
fn lines(hits: &[SearchHit], columns: usize) -> Vec<Line> {
    let columns = columns.max(1);
    (0..hits.len())
        .step_by(columns)
        .map(|start| Line {
            start,
            len: (hits.len() - start).min(columns),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(id: &str, type_: &str) -> SearchHit {
        SearchHit {
            id: id.into(),
            type_: type_.into(),
            name: id.into(),
            poster: None,
            background: None,
            description: None,
            release_info: None,
            imdb_rating: None,
            sources: vec!["A".into()],
            score: 0,
        }
    }

    fn results(q: &str, movies: usize, series: usize, pending: usize) -> SearchResults {
        let mut hits = Vec::new();
        for i in 0..movies {
            hits.push(hit(&format!("m{i}"), "movie"));
        }
        for i in 0..series {
            hits.push(hit(&format!("s{i}"), "series"));
        }
        SearchResults {
            query: q.into(),
            hits,
            pending,
            sources: 2,
            errors: vec![],
            cached: false,
        }
    }

    fn search() -> Search {
        Search::new(RecentSearches::in_memory())
    }

    #[test]
    fn typing_and_keyboard_edit_the_query() {
        let mut s = search();
        assert_eq!(s.type_text("D").1, SearchAction::QueryChanged);
        s.type_text("u");
        // Arrow keys arrive as private-use characters: not text.
        assert!(!s.type_text("\u{f700}").0);
        assert!(!s.type_text("\u{1b}").0, "escape is not text");
        assert_eq!(s.query, "Du");
        s.type_text("\u{8}");
        assert_eq!(s.query, "D");
        s.type_text("\u{8}");
        assert_eq!(
            s.type_text("\u{8}"),
            (true, SearchAction::None),
            "backspace on empty is swallowed"
        );

        // On-screen keys: "a" is (0,0); down to the wide row and pick Space.
        s.command(Command::Activate);
        assert_eq!(s.query, "a");
        for _ in 0..6 {
            s.command(Command::Down);
        }
        assert_eq!(s.key_focus(), (WIDE_ROW, 0));
        s.command(Command::Activate);
        s.command(Command::Activate);
        assert_eq!(s.query, "a ", "double spaces are collapsed");
        s.command(Command::Right);
        s.command(Command::Activate);
        assert_eq!(s.query, "a");
        s.command(Command::Up);
        assert_eq!(s.key_focus(), (WIDE_ROW - 1, 2));
        // Gamepad X deletes, Y types a space.
        s.command(Command::Subtitles);
        assert_eq!(s.query, "");
    }

    #[test]
    fn query_is_capped() {
        let mut s = search();
        s.type_text(&"x".repeat(200));
        assert_eq!(s.query.chars().count(), MAX_QUERY);
    }

    #[test]
    fn results_form_one_ranked_grid() {
        let mut s = search();
        s.type_text("dune");
        assert_eq!(s.status(), Status::Searching);
        s.started("dune");
        let mut r = results("dune", 7, 3, 1);
        // Best match first, whatever the type: no grouping by type.
        r.hits.rotate_right(3);
        s.set_results("dune", &r);
        assert_eq!(s.status(), Status::Results);
        assert_eq!(s.hits[0].id, "s0");
        let l: Vec<_> = s.lines.iter().map(|l| (l.start, l.len)).collect();
        assert_eq!(l, vec![(0, 5), (5, 5)]);
        assert!(s.searching, "one source still pending");
        s.set_results("dune", &results("dune", 0, 0, 0));
        assert_eq!(s.status(), Status::NoResults);
    }

    #[test]
    fn stale_results_are_ignored() {
        let mut s = search();
        s.type_text("dune");
        s.set_results("dun", &results("dun", 3, 0, 0));
        assert!(s.hits.is_empty());
        s.set_results(" DUNE ", &results("dune", 3, 0, 0));
        assert_eq!(s.hits.len(), 3);
    }

    #[test]
    fn moving_between_keyboard_and_results() {
        let mut s = search();
        s.type_text("dune");
        s.set_results("dune", &results("dune", 7, 3, 0));
        // Right from the last key column enters the grid.
        for _ in 0..5 {
            s.command(Command::Right);
        }
        assert_eq!(s.zone, Zone::Keyboard);
        s.command(Command::Right);
        assert_eq!(s.zone, Zone::List);
        assert_eq!(s.focus(), (RESULT_LANE, 0));
        s.command(Command::Down);
        s.command(Command::Down);
        assert_eq!(s.focused_hit().unwrap().id, "m5");
        assert_eq!(s.focus(), (RESULT_LANE + 1, 0));
        s.command(Command::Up);
        // Left from the first column returns to the keyboard where it was.
        s.command(Command::Left);
        assert_eq!(s.zone, Zone::Keyboard);
        assert_eq!(s.key_focus(), (0, 5));
        // Back from results goes to the keyboard, then closes.
        s.command(Command::Right);
        assert_eq!(s.command(Command::Back).1, SearchAction::None);
        assert_eq!(s.zone, Zone::Keyboard);
        assert_eq!(s.command(Command::Back).1, SearchAction::Close);
    }

    #[test]
    fn focused_title_survives_reshuffles() {
        let mut s = search();
        s.type_text("dune");
        s.set_results("dune", &results("dune", 3, 0, 2));
        s.hover(RESULT_LANE, 2);
        assert_eq!(s.focused_hit().unwrap().id, "m2");
        let mut r = results("dune", 3, 0, 1);
        r.hits.insert(0, hit("new", "movie"));
        s.set_results("dune", &r);
        assert_eq!(s.focused_hit().unwrap().id, "m2");
        assert_eq!(s.focus(), (RESULT_LANE, 3));
    }

    #[test]
    fn opening_a_result_remembers_the_query() {
        let mut s = search();
        s.type_text("dune");
        s.set_results("dune", &results("dune", 2, 0, 0));
        let act = s.click(RESULT_LANE, 1);
        assert_eq!(act, SearchAction::Open(hit("m1", "movie")));
        assert_eq!(s.recents.items(), ["dune"]);
        assert!(matches!(
            s.context(RESULT_LANE, 0),
            SearchAction::Menu {
                at_pointer: true,
                ..
            }
        ));
    }

    #[test]
    fn recents_show_when_empty_and_can_be_picked() {
        let mut r = RecentSearches::in_memory();
        r.push("matrix");
        r.push("dune");
        let mut s = Search::new(r);
        assert!(s.showing_recents());
        assert_eq!(s.status(), Status::Idle);
        s.hover(RECENT_LANE + 1, 0);
        assert_eq!(s.focus(), (RECENT_LANE + 1, 0));
        assert_eq!(s.command(Command::Activate).1, SearchAction::SearchNow);
        assert_eq!(s.query, "matrix");
        assert_eq!(s.zone, Zone::Keyboard);

        // Typing while a recent is focused moves focus back to the keys.
        let mut s = Search::new(s.recents.clone());
        s.hover(RECENT_LANE, 0);
        s.type_text("x");
        assert_eq!(s.zone, Zone::Keyboard);

        s.remove_recent(0);
        assert_eq!(s.recents.items(), ["matrix"]);
    }

    #[test]
    fn enter_submits_and_jumps_to_results() {
        let mut s = search();
        s.type_text("d");
        assert_eq!(s.submit(), SearchAction::None, "too short");
        s.type_text("une");
        s.set_results("dune", &results("dune", 2, 0, 0));
        assert_eq!(s.submit(), SearchAction::SearchNow);
        assert_eq!(s.zone, Zone::List);
        assert_eq!(s.submit(), SearchAction::Open(hit("m0", "movie")));
    }

    #[test]
    fn filter_row_with_the_dpad() {
        let mut s = search();
        s.type_text("dune");
        s.set_results("dune", &results("dune", 7, 3, 0));
        assert_eq!(s.filter_count(Filter::All), 10);
        assert_eq!(s.filter_count(Filter::Series), 3);
        for _ in 0..6 {
            s.command(Command::Right);
        }
        assert_eq!(s.zone, Zone::List);
        // Up from the first line reaches the filter row, on the current chip.
        s.command(Command::Up);
        assert_eq!(s.zone, Zone::Filters);
        assert_eq!(s.focus(), (FILTER_LANE, 0));
        s.command(Command::Right);
        s.command(Command::Right);
        assert_eq!(s.focus(), (FILTER_LANE, 2));
        s.command(Command::Activate);
        assert_eq!(s.filter, Filter::Series);
        assert_eq!(s.hits.len(), 3);
        assert!(s.hits.iter().all(|h| h.type_ == "series"));
        assert_eq!(s.zone, Zone::Filters, "OK keeps focus on the chip");
        s.command(Command::Down);
        assert_eq!(s.focused_hit().unwrap().id, "s0");
        s.command(Command::Up);
        assert_eq!(s.focus(), (FILTER_LANE, 2));
        // Left from the first chip goes back to the keyboard.
        s.command(Command::Left);
        s.command(Command::Left);
        s.command(Command::Left);
        assert_eq!(s.zone, Zone::Keyboard);
        // The filter sticks for the next results.
        s.set_results("dune", &results("dune", 2, 1, 0));
        assert_eq!(s.hits.len(), 1);
        // Mouse: click a chip.
        s.click(FILTER_LANE, 1);
        assert_eq!(s.filter, Filter::Movies);
        assert_eq!(s.hits.len(), 2);
    }

    #[test]
    fn empty_filter_keeps_the_filter_row_reachable() {
        let mut s = search();
        s.type_text("dune");
        s.set_results("dune", &results("dune", 2, 0, 0));
        s.set_filter(Filter::Series);
        assert!(s.hits.is_empty());
        assert_eq!(s.status(), Status::Results);
        for _ in 0..6 {
            s.command(Command::Right);
        }
        assert_eq!(s.zone, Zone::Filters);
        s.command(Command::Left);
        s.command(Command::Activate);
        assert_eq!(s.filter, Filter::Movies);
        s.command(Command::Down);
        assert_eq!(s.focused_hit().unwrap().id, "m0");
    }

    #[test]
    fn grid_follows_the_visible_columns() {
        let mut s = search();
        s.type_text("dune");
        s.set_results("dune", &results("dune", 7, 3, 0));
        assert!(s.set_columns(3));
        let l: Vec<_> = s.lines.iter().map(|l| (l.start, l.len)).collect();
        assert_eq!(l, vec![(0, 3), (3, 3), (6, 3), (9, 1)]);
        // Right from the keyboard lands on the first card of the top line.
        for _ in 0..6 {
            s.command(Command::Right);
        }
        assert_eq!(s.focus(), (RESULT_LANE, 0));
        s.command(Command::Right);
        s.command(Command::Right);
        s.command(Command::Right);
        assert_eq!(s.focus(), (RESULT_LANE, 2), "no hidden fourth column");
        // Resizing keeps the focused title.
        s.set_columns(5);
        assert_eq!(s.focused_hit().unwrap().id, "m2");
        s.command(Command::Left);
        s.command(Command::Left);
        s.command(Command::Left);
        assert_eq!(s.zone, Zone::Keyboard);
        s.command(Command::Right);
        assert_eq!(s.focus(), (RESULT_LANE, 0));
    }

    #[test]
    fn no_sources_status() {
        let mut s = search();
        s.type_text("dune");
        let mut r = results("dune", 0, 0, 0);
        r.sources = 0;
        s.set_results("dune", &r);
        assert_eq!(s.status(), Status::NoSources);
    }
}
