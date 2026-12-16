//! The shared focus model.
//!
//! A screen is a vertical stack of *lanes* (the nav bar, a row of buttons, a
//! row of cards...). Each lane holds `len` items laid out left to right.
//! Arrow keys, Tab, the D-pad and the mouse all move this one focus:
//!
//! * Left / Right move within a lane and stop at its ends.
//! * Up / Down move to the nearest non-empty lane and restore the column that
//!   lane had when it was last left (clamped to its length).
//! * Next / Prev (Tab / Shift+Tab) walk every item in reading order and wrap.
//! * [`FocusModel::focus_at`] focuses an item directly (mouse hover / click).

/// A focused item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Focus {
    pub lane: usize,
    pub col: usize,
}

impl Focus {
    pub const fn new(lane: usize, col: usize) -> Self {
        Self { lane, col }
    }
}

/// A focus movement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Up,
    Down,
    Left,
    Right,
    Next,
    Prev,
}

#[derive(Debug, Clone)]
pub struct FocusModel {
    lens: Vec<usize>,
    memory: Vec<usize>,
    focus: Focus,
}

impl FocusModel {
    /// Create a model with the given lane lengths. Focus starts on the first
    /// item of the first non-empty lane.
    pub fn new(lens: Vec<usize>) -> Self {
        let memory = vec![0; lens.len()];
        let mut m = Self {
            lens,
            memory,
            focus: Focus::default(),
        };
        if let Some(lane) = (0..m.lens.len()).find(|&l| m.lens[l] > 0) {
            m.focus = Focus::new(lane, 0);
        }
        m
    }

    /// The focused item, or `None` when every lane is empty.
    pub fn focus(&self) -> Option<Focus> {
        (self.len(self.focus.lane) > 0).then_some(self.focus)
    }

    pub fn len(&self, lane: usize) -> usize {
        self.lens.get(lane).copied().unwrap_or(0)
    }

    #[cfg(test)]
    pub fn lane_count(&self) -> usize {
        self.lens.len()
    }

    #[cfg(test)]
    /// The column a lane will restore when focus moves back into it.
    pub fn remembered(&self, lane: usize) -> usize {
        self.memory.get(lane).copied().unwrap_or(0)
    }

    /// Change a lane's length (items appearing or disappearing). If the
    /// focused lane becomes empty, focus moves to the nearest lane below, or
    /// failing that, above.
    pub fn set_len(&mut self, lane: usize, len: usize) {
        if lane >= self.lens.len() {
            self.lens.resize(lane + 1, 0);
            self.memory.resize(lane + 1, 0);
        }
        self.lens[lane] = len;
        if len > 0 {
            self.memory[lane] = self.memory[lane].min(len - 1);
        }
        if self.focus.lane == lane {
            if len > 0 {
                self.focus.col = self.focus.col.min(len - 1);
            } else if let Some(l) = self
                .nearest(lane, true)
                .or_else(|| self.nearest(lane, false))
            {
                self.enter(l);
            }
        } else if self.len(self.focus.lane) == 0 && len > 0 {
            self.enter(lane);
        }
    }

    /// Set the column a lane restores when focus enters it, without moving
    /// focus. Ignored for columns past the lane's end.
    pub fn remember(&mut self, lane: usize, col: usize) {
        if col < self.len(lane) {
            self.memory[lane] = col;
        }
    }

    /// Forget a lane's column: entering it starts at its first item.
    pub fn reset_memory(&mut self, lane: usize) {
        if let Some(m) = self.memory.get_mut(lane) {
            *m = 0;
        }
    }

    /// Focus `(lane, col)` directly. Returns whether focus changed.
    /// Out-of-range targets are ignored.
    pub fn focus_at(&mut self, lane: usize, col: usize) -> bool {
        if col >= self.len(lane) {
            return false;
        }
        let target = Focus::new(lane, col);
        if self.focus == target {
            return false;
        }
        self.set(target);
        true
    }

    /// Apply a movement. Returns whether focus changed.
    pub fn go(&mut self, m: Move) -> bool {
        let Some(cur) = self.focus() else {
            return false;
        };
        let before = cur;
        match m {
            Move::Left if cur.col > 0 => self.set(Focus::new(cur.lane, cur.col - 1)),
            Move::Right if cur.col + 1 < self.len(cur.lane) => {
                self.set(Focus::new(cur.lane, cur.col + 1))
            }
            Move::Up => {
                if let Some(l) = self.nearest(cur.lane, false) {
                    self.enter(l);
                }
            }
            Move::Down => {
                if let Some(l) = self.nearest(cur.lane, true) {
                    self.enter(l);
                }
            }
            Move::Next => {
                if cur.col + 1 < self.len(cur.lane) {
                    self.set(Focus::new(cur.lane, cur.col + 1));
                } else if let Some(l) = self.nearest_wrapping(cur.lane, true) {
                    self.set(Focus::new(l, 0));
                }
            }
            Move::Prev => {
                if cur.col > 0 {
                    self.set(Focus::new(cur.lane, cur.col - 1));
                } else if let Some(l) = self.nearest_wrapping(cur.lane, false) {
                    self.set(Focus::new(l, self.len(l) - 1));
                }
            }
            Move::Left | Move::Right => {}
        }
        self.focus != before
    }

    fn set(&mut self, f: Focus) {
        self.focus = f;
        self.memory[f.lane] = f.col;
    }

    /// Enter a lane at its remembered column.
    fn enter(&mut self, lane: usize) {
        let col = self.memory[lane].min(self.len(lane).saturating_sub(1));
        self.set(Focus::new(lane, col));
    }

    /// Nearest non-empty lane strictly below (`down`) or above `from`.
    fn nearest(&self, from: usize, down: bool) -> Option<usize> {
        if down {
            (from + 1..self.lens.len()).find(|&l| self.lens[l] > 0)
        } else {
            (0..from.min(self.lens.len()))
                .rev()
                .find(|&l| self.lens[l] > 0)
        }
    }

    fn nearest_wrapping(&self, from: usize, down: bool) -> Option<usize> {
        let n = self.lens.len();
        (1..=n)
            .map(|i| {
                if down {
                    (from + i) % n
                } else {
                    (from + n - i) % n
                }
            })
            .find(|&l| self.lens[l] > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> FocusModel {
        // nav (4), buttons (3), row (10), empty, row (5)
        FocusModel::new(vec![4, 3, 10, 0, 5])
    }

    #[test]
    fn starts_on_first_non_empty_lane() {
        assert_eq!(
            FocusModel::new(vec![0, 0, 3]).focus(),
            Some(Focus::new(2, 0))
        );
        assert_eq!(FocusModel::new(vec![0, 0]).focus(), None);
        assert_eq!(FocusModel::new(vec![]).focus(), None);
    }

    #[test]
    fn left_right_stop_at_lane_ends() {
        let mut m = model();
        assert!(!m.go(Move::Left));
        for _ in 0..10 {
            m.go(Move::Right);
        }
        assert_eq!(m.focus(), Some(Focus::new(0, 3)));
        assert!(!m.go(Move::Right));
    }

    #[test]
    fn vertical_moves_remember_each_lanes_column() {
        let mut m = model();
        m.focus_at(2, 6);
        m.go(Move::Down); // skips the empty lane 3
        assert_eq!(m.focus(), Some(Focus::new(4, 0)));
        m.go(Move::Right);
        m.go(Move::Right);
        m.go(Move::Up);
        assert_eq!(m.focus(), Some(Focus::new(2, 6)), "row 2 restores column 6");
        m.go(Move::Down);
        assert_eq!(m.focus(), Some(Focus::new(4, 2)), "row 4 restores column 2");
    }

    #[test]
    fn remembered_column_is_clamped_to_shorter_lane() {
        let mut m = model();
        m.focus_at(2, 9);
        m.go(Move::Up);
        // Lane 1 has never been visited: column 0.
        assert_eq!(m.focus(), Some(Focus::new(1, 0)));
        m.go(Move::Down);
        assert_eq!(m.focus(), Some(Focus::new(2, 9)));
        m.set_len(2, 4);
        assert_eq!(m.focus(), Some(Focus::new(2, 3)));
    }

    #[test]
    fn up_at_top_and_down_at_bottom_do_nothing() {
        let mut m = model();
        assert!(!m.go(Move::Up));
        m.focus_at(4, 1);
        assert!(!m.go(Move::Down));
    }

    #[test]
    fn tab_walks_reading_order_and_wraps() {
        let mut m = FocusModel::new(vec![2, 0, 1]);
        let mut seen = vec![m.focus().unwrap()];
        for _ in 0..3 {
            m.go(Move::Next);
            seen.push(m.focus().unwrap());
        }
        assert_eq!(
            seen,
            vec![
                Focus::new(0, 0),
                Focus::new(0, 1),
                Focus::new(2, 0),
                Focus::new(0, 0)
            ]
        );
        m.go(Move::Prev);
        assert_eq!(m.focus(), Some(Focus::new(2, 0)));
        m.go(Move::Prev);
        assert_eq!(m.focus(), Some(Focus::new(0, 1)));
    }

    #[test]
    fn focus_at_validates_and_reports_change() {
        let mut m = model();
        assert!(m.focus_at(2, 4));
        assert!(!m.focus_at(2, 4), "same target is not a change");
        assert!(!m.focus_at(3, 0), "empty lane");
        assert!(!m.focus_at(2, 10), "out of range");
        assert!(!m.focus_at(9, 0), "no such lane");
        assert_eq!(m.focus(), Some(Focus::new(2, 4)));
        assert_eq!(m.remembered(2), 4);
    }

    #[test]
    fn emptying_focused_lane_moves_focus() {
        let mut m = FocusModel::new(vec![1, 2, 1]);
        m.focus_at(1, 1);
        m.set_len(1, 0);
        assert_eq!(m.focus(), Some(Focus::new(2, 0)), "prefers the lane below");
        m.set_len(2, 0);
        assert_eq!(m.focus(), Some(Focus::new(0, 0)), "then the lane above");
        // A lane appearing again is reachable and remembers its column.
        m.set_len(1, 2);
        m.go(Move::Down);
        assert_eq!(m.focus(), Some(Focus::new(1, 1)));
    }

    #[test]
    fn set_len_grows_lane_list_and_recovers_from_all_empty() {
        let mut m = FocusModel::new(vec![0]);
        assert_eq!(m.focus(), None);
        m.set_len(2, 3);
        assert_eq!(m.lane_count(), 3);
        assert_eq!(m.focus(), Some(Focus::new(2, 0)));
    }
}
