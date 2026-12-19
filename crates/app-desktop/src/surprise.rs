//! "Surprise me": one button that picks something to watch.
//!
//! Candidates are the titles on the profile's own Home rows, so a kids
//! profile only ever gets its family catalog. Each candidate is weighted by
//! how well its genres match what the profile has watched, kept or started,
//! plus a little for a good rating, and titles already watched or in
//! progress are left out. A poster reel spins and slows down onto the pick
//! (the animation itself lives in `ui/screens/surprise.slint`).
//!
//! Focus lanes: the filter chips, then the buttons (Watch, Trailer when
//! the pick has one, Spin again, My List).

use crate::catalog::{Item, Kind};
use crate::focus::{FocusModel, Move};
use crate::input::Command;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

pub const CHIP_LANE: usize = 0;
pub const BUTTON_LANE: usize = 1;
pub const CHIPS: [&str; 4] = ["Anything", "A movie", "A series", "Under 2 hours"];
pub const BUTTON_WATCH: usize = 0;
/// Buttons without a trailer; the Trailer button goes second when there is one.
const BUTTONS: usize = 3;

/// A button by what it does (its column depends on the Trailer button).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Button {
    Watch,
    Trailer,
    Spin,
    List,
}
/// The close button (mouse only; Back closes from keys and remotes).
pub const CLOSE_LANE: usize = 9;

/// How long the reel spins. Keep in step with `SurpriseScreen`'s
/// animation (it reads this through `SurpriseView.spin-ms`).
pub const SPIN: Duration = Duration::from_millis(3200);
/// Posters that fly past before the pick.
const REEL_LEN: usize = 26;
/// Posters kept on each side of the pick, so the reel is full to both
/// edges of the window when it stops.
const SIDE: usize = 6;
/// The reel is drawn at its start position for this long before it moves,
/// so the UI has a starting point to animate from (also on first open).
const HOLD: Duration = Duration::from_millis(60);
/// Titles not offered again for a few spins.
const RECENT: usize = 12;
/// Films longer than this are left out of "Under 2 hours".
const SHORT_MAX_MIN: u16 = 120;

/// What the profile seems to like, from its library.
#[derive(Debug, Default, Clone)]
pub struct Taste {
    /// Genre weights (lower-case genre names).
    pub genres: HashMap<String, f32>,
    /// Watched titles with their genres, newest first, to say why a title
    /// was picked ("Because you watched ...").
    pub liked: Vec<(String, Vec<String>)>,
    /// Item ids (on Home) to leave out: watched or in progress.
    pub skip: HashSet<u32>,
    /// Item ids on My List: picked a bit more often.
    pub listed: HashSet<u32>,
}

impl Taste {
    /// Count a title the profile watched, started or saved.
    pub fn add(&mut self, title: &str, genres: &[String], weight: f32) {
        for g in genres {
            *self.genres.entry(g.to_lowercase()).or_default() += weight;
        }
        if weight >= 1.0 && !genres.is_empty() && self.liked.len() < 40 {
            self.liked.push((title.to_owned(), genres.to_vec()));
        }
    }
}

/// The chip filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    Any,
    Movie,
    Series,
    Short,
}

impl Filter {
    fn of(chip: usize) -> Self {
        match chip {
            1 => Self::Movie,
            2 => Self::Series,
            3 => Self::Short,
            _ => Self::Any,
        }
    }

    fn allows(self, it: &Item) -> bool {
        let series = matches!(it.kind, Kind::Series { .. });
        match self {
            Self::Any => true,
            Self::Movie => !series,
            Self::Series => series,
            // An episode always fits; a film when its length is known and short.
            Self::Short => series || (it.runtime_min > 0 && it.runtime_min <= SHORT_MAX_MIN),
        }
    }
}

/// What a press asks the app to do.
#[derive(Debug, Clone)]
pub enum SurpriseAction {
    None,
    /// Draw again (a chip changed or Spin again).
    Spin,
    /// Open the pick to play it.
    Watch(Box<Item>),
    /// Play the pick's trailer.
    Trailer(Box<Item>),
    /// Add the pick to My List, or take it off.
    ToggleList(Box<Item>),
    Close,
}

/// The pick the reel lands on.
#[derive(Debug, Clone)]
pub struct Pick {
    pub item: Item,
    pub reason: String,
}

pub struct Surprise {
    focus: FocusModel,
    pub chip: usize,
    /// Reel titles in order, with a few after the pick.
    pub reel: Vec<u32>,
    /// Index in `reel` of the pick, and of where this spin starts from.
    pub pick_at: usize,
    start_at: usize,
    /// The new reel is shown at its start, waiting to spin.
    held_since: Option<Instant>,
    /// Absolute reel position of `reel[0]`. Positions only ever grow, so a
    /// new spin starts where the last one stopped and the reel never jumps.
    pub base: u64,
    pub pick: Option<Pick>,
    /// Set while the reel spins; buttons wait for it to stop.
    pub spin_started: Option<Instant>,
    /// Nothing fits the filter.
    pub empty: bool,
    /// The pick has a trailer (shows the Trailer button).
    pub has_trailer: bool,
    recent: VecDeque<u32>,
    rng: u64,
}

impl Surprise {
    pub fn new() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9e37_79b9, |d| d.as_nanos() as u64);
        let mut focus = FocusModel::new(vec![CHIPS.len(), BUTTONS]);
        focus.focus_at(BUTTON_LANE, BUTTON_WATCH);
        Self {
            focus,
            chip: 0,
            reel: Vec::new(),
            pick_at: 0,
            start_at: 0,
            held_since: None,
            base: 0,
            pick: None,
            spin_started: None,
            empty: false,
            has_trailer: false,
            recent: VecDeque::new(),
            rng: seed | 1,
        }
    }

    /// Where the reel should be now (absolute position): its start while
    /// held, then the pick.
    pub fn target(&self) -> u64 {
        let at = if self.held_since.is_some() {
            self.start_at
        } else {
            self.pick_at
        };
        self.base + at as u64
    }

    /// How many posters this spin travels (for the reel's sound).
    pub fn travel(&self) -> usize {
        self.pick_at.saturating_sub(self.start_at)
    }

    pub fn spinning(&self) -> bool {
        self.spin_started.is_some() || self.held_since.is_some()
    }

    /// Let a held reel go. True when it just started spinning.
    pub fn release(&mut self) -> bool {
        match self.held_since {
            Some(t) if t.elapsed() >= HOLD => {
                self.held_since = None;
                self.spin_started = Some(Instant::now());
                true
            }
            _ => false,
        }
    }

    /// Stop showing a spin (overlay closed).
    pub fn stop(&mut self) {
        if self.held_since.take().is_some() {
            // Never moved: the reel still stands at its start.
            self.pick_at = self.start_at;
        }
        self.spin_started = None;
    }

    /// Stop the spin once its time is up. True when it just stopped.
    pub fn settle(&mut self) -> bool {
        match self.spin_started {
            Some(t) if t.elapsed() >= SPIN => {
                self.spin_started = None;
                true
            }
            _ => false,
        }
    }

    pub fn focus(&self) -> (usize, usize) {
        self.focus
            .focus()
            .map_or((BUTTON_LANE, 0), |f| (f.lane, f.col))
    }

    fn next(&mut self) -> u64 {
        // xorshift64*: plenty for shuffling posters.
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Draw a title from `items` and build the reel that lands on it.
    /// `has_art` says which titles already have a poster (the reel prefers
    /// those so it doesn't fly past blank tiles).
    pub fn spin(&mut self, items: &[&Item], taste: &Taste, has_art: impl Fn(u32) -> bool) {
        let filter = Filter::of(self.chip);
        let fits: Vec<&Item> = items
            .iter()
            .copied()
            .filter(|it| filter.allows(it) && !taste.skip.contains(&it.id))
            .collect();
        // Everything fresh was shown lately: allow repeats rather than nothing.
        let fresh: Vec<&Item> = fits
            .iter()
            .copied()
            .filter(|it| !self.recent.contains(&it.id))
            .collect();
        let pool = if fresh.is_empty() { fits } else { fresh };
        let Some(pick) = self.choose(&pool, taste) else {
            self.empty = true;
            self.pick = None;
            self.spin_started = None;
            return;
        };
        self.empty = false;

        let mut fillers: Vec<u32> = items
            .iter()
            .filter(|it| it.id != pick.id && has_art(it.id))
            .map(|it| it.id)
            .collect();
        if fillers.len() < 6 {
            fillers = items
                .iter()
                .filter(|it| it.id != pick.id)
                .map(|it| it.id)
                .collect();
        }
        if fillers.is_empty() {
            fillers.push(pick.id);
        }

        // The new reel begins with what is on screen now (the last pick and
        // the posters around it), so nothing changes when it starts moving.
        let mut reel: Vec<u32> = Vec::with_capacity(REEL_LEN + 3 * SIDE);
        if self.reel.is_empty() {
            for _ in 0..=SIDE {
                let f = self.filler(&fillers, reel.last().copied());
                reel.push(f);
            }
            self.start_at = SIDE;
        } else {
            let from = self.pick_at.saturating_sub(SIDE);
            reel.extend_from_slice(&self.reel[from..]);
            self.base += from as u64;
            self.start_at = self.pick_at - from;
        }
        while reel.len() < self.start_at + REEL_LEN + 1 {
            let f = self.filler(&fillers, reel.last().copied());
            reel.push(f);
        }
        self.pick_at = reel.len();
        reel.push(pick.id);
        for _ in 0..SIDE {
            let f = self.filler(&fillers, reel.last().copied());
            reel.push(f);
        }
        self.reel = reel;

        self.recent.push_back(pick.id);
        while self.recent.len() > RECENT {
            self.recent.pop_front();
        }
        let reason = reason(pick, taste);
        self.pick = Some(Pick {
            item: pick.clone(),
            reason,
        });
        self.spin_started = None;
        self.held_since = Some(Instant::now());
        self.set_trailer(false);
        self.focus.focus_at(BUTTON_LANE, BUTTON_WATCH);
    }

    /// Show or hide the Trailer button (the pick's details arrived).
    pub fn set_trailer(&mut self, on: bool) {
        if self.has_trailer == on {
            return;
        }
        let (lane, col) = self.focus();
        let kind = self.button_at(col);
        self.has_trailer = on;
        self.focus.set_len(BUTTON_LANE, BUTTONS + usize::from(on));
        if lane == BUTTON_LANE {
            // Keep focus on the same button as it shifts.
            let col = (0..BUTTONS + 1)
                .find(|&c| self.button_at(c) == kind)
                .unwrap_or(BUTTON_WATCH);
            self.focus.focus_at(BUTTON_LANE, col);
        }
    }

    fn button_at(&self, col: usize) -> Button {
        match (col, self.has_trailer) {
            (0, _) => Button::Watch,
            (1, true) => Button::Trailer,
            (1, false) | (2, true) => Button::Spin,
            _ => Button::List,
        }
    }

    /// A random poster for the reel, not the same as the one before it.
    fn filler(&mut self, fillers: &[u32], last: Option<u32>) -> u32 {
        let mut i = self.next() as usize % fillers.len();
        if Some(fillers[i]) == last && fillers.len() > 1 {
            i = (i + 1) % fillers.len();
        }
        fillers[i]
    }

    /// Weighted draw: genre match counts most, then rating and My List,
    /// with a floor so anything can come up.
    fn choose<'a>(&mut self, pool: &[&'a Item], taste: &Taste) -> Option<&'a Item> {
        if pool.is_empty() {
            return None;
        }
        let total: f32 = taste.genres.values().sum::<f32>().max(1.0);
        let weights: Vec<f32> = pool
            .iter()
            .map(|it| {
                let genre: f32 = it
                    .genres
                    .iter()
                    .filter_map(|g| taste.genres.get(&g.to_lowercase()))
                    .sum::<f32>()
                    / total;
                let rating =
                    rating_of(&it.rating).map_or(0.0, |r| ((r - 6.0) / 3.0).clamp(0.0, 1.0));
                let listed = if taste.listed.contains(&it.id) {
                    0.6
                } else {
                    0.0
                };
                let w = 0.35 + 2.5 * genre.min(1.0) + 0.5 * rating + listed;
                w * w
            })
            .collect();
        let sum: f32 = weights.iter().sum();
        let mut roll = self.unit() * sum;
        for (it, w) in pool.iter().zip(&weights) {
            if roll < *w {
                return Some(it);
            }
            roll -= w;
        }
        pool.last().copied()
    }

    pub fn command(&mut self, cmd: Command) -> (bool, SurpriseAction) {
        let m = match cmd {
            Command::Up => Move::Up,
            Command::Down => Move::Down,
            Command::Left => Move::Left,
            Command::Right => Move::Right,
            Command::Next => Move::Next,
            Command::Prev => Move::Prev,
            Command::Activate => return (true, self.activate()),
            Command::Back => return (true, SurpriseAction::Close),
            // Keys never fall through to the page underneath.
            _ => return (true, SurpriseAction::None),
        };
        _ = self.focus.go(m);
        (true, SurpriseAction::None)
    }

    pub fn hover(&mut self, lane: usize, col: usize) -> bool {
        self.focus.focus_at(lane, col)
    }

    pub fn click(&mut self, lane: usize, col: usize) -> SurpriseAction {
        if lane == CLOSE_LANE {
            return SurpriseAction::Close;
        }
        self.focus.focus_at(lane, col);
        self.activate()
    }

    fn activate(&mut self) -> SurpriseAction {
        let (lane, col) = self.focus();
        if lane == CHIP_LANE {
            if self.spinning() || col == self.chip {
                return SurpriseAction::None;
            }
            self.chip = col;
            return SurpriseAction::Spin;
        }
        if self.spinning() {
            return SurpriseAction::None;
        }
        let Some(p) = self.pick.as_ref() else {
            return SurpriseAction::Spin;
        };
        let it = Box::new(p.item.clone());
        match self.button_at(col) {
            Button::Watch => SurpriseAction::Watch(it),
            Button::Trailer => SurpriseAction::Trailer(it),
            Button::Spin => SurpriseAction::Spin,
            Button::List => SurpriseAction::ToggleList(it),
        }
    }
}

/// "7.8" out of a rating label such as "★ 7.8".
fn rating_of(s: &str) -> Option<f32> {
    let start = s.find(|c: char| c.is_ascii_digit())?;
    let num: String = s[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    num.parse().ok()
}

/// One short line on why this came up.
fn reason(it: &Item, taste: &Taste) -> String {
    let mine: HashSet<String> = it.genres.iter().map(|g| g.to_lowercase()).collect();
    if let Some((title, _)) = taste
        .liked
        .iter()
        .filter(|(t, _)| t != &it.title)
        .max_by_key(|(_, g)| {
            g.iter()
                .filter(|g| mine.contains(&g.to_lowercase()))
                .count()
        })
        .filter(|(_, g)| g.iter().any(|g| mine.contains(&g.to_lowercase())))
    {
        return format!("Because you watched {title}");
    }
    if taste.listed.contains(&it.id) {
        return "From your list".to_owned();
    }
    match (rating_of(&it.rating), it.genres.first()) {
        (Some(r), Some(g)) if r >= 7.5 => format!("A highly rated {}", g.to_lowercase()),
        (_, Some(g)) => format!("A {} pick for tonight", g.to_lowercase()),
        _ => "Something new for tonight".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u32, kind: Kind, runtime: u16, genres: &[&str]) -> Item {
        Item {
            id,
            title: format!("T{id}"),
            year: 2020,
            kind,
            rating: "★ 7.9".into(),
            runtime_min: runtime,
            genres: genres.iter().map(|g| (*g).to_owned()).collect(),
            description: String::new(),
            poster_url: None,
            backdrop_url: None,
            source: None,
        }
    }

    #[test]
    fn respects_filter_and_skip_and_lands_on_pick() {
        let items: Vec<Item> = (1..=20)
            .map(|i| {
                if i % 2 == 0 {
                    item(i, Kind::Movie, 150, &["Drama"])
                } else {
                    item(i, Kind::Series { seasons: 2 }, 0, &["Comedy"])
                }
            })
            .collect();
        let refs: Vec<&Item> = items.iter().collect();
        let mut taste = Taste::default();
        taste.skip.insert(3);
        let mut s = Surprise::new();
        s.chip = 2; // series
        for _ in 0..30 {
            s.spin(&refs, &taste, |_| true);
            let p = s.pick.as_ref().expect("pick");
            assert!(matches!(p.item.kind, Kind::Series { .. }));
            assert_ne!(p.item.id, 3);
            assert_eq!(s.reel[s.pick_at], p.item.id);
            assert_eq!(s.reel.len(), s.pick_at + 1 + SIDE);
        }
        s.chip = 3; // under 2 hours: the long films are out
        s.spin(&refs, &taste, |_| true);
        assert!(matches!(s.pick.unwrap().item.kind, Kind::Series { .. }));
    }

    #[test]
    fn reel_continues_from_last_stop() {
        let items: Vec<Item> = (1..=10).map(|i| item(i, Kind::Movie, 90, &[])).collect();
        let refs: Vec<&Item> = items.iter().collect();
        let mut s = Surprise::new();
        s.spin(&refs, &Taste::default(), |_| true);
        s.release_now();
        let (stop, last) = (s.target(), s.reel[s.pick_at]);
        s.spin(&refs, &Taste::default(), |_| true);
        // Held at the old stop, on the old pick, then off to the new one.
        assert_eq!(s.target(), stop);
        assert_eq!(s.reel[s.start_at], last);
        s.release_now();
        assert!(s.target() > stop);
    }

    impl Surprise {
        fn release_now(&mut self) {
            self.held_since = Some(Instant::now() - HOLD);
            assert!(self.release());
        }
    }

    #[test]
    fn reads_ratings() {
        assert_eq!(rating_of("★ 7.8"), Some(7.8));
        assert_eq!(rating_of(""), None);
    }
}
