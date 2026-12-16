//! Where thumbnails are taken: a fixed grid of time slots per title.
//!
//! The grid is coarse enough that a whole film needs at most a few hundred
//! frames, and fine enough that the preview tracks the pointer. Seeks are
//! keyframe-only, so the frame shown for a slot is the keyframe at or
//! before the slot time; the grid only has to be about as fine as the
//! stream's keyframe spacing (typically 2–10 s).

/// Smallest gap between two thumbnails, in seconds.
pub const MIN_INTERVAL: f64 = 2.0;
/// Most slots for one title.
pub const MAX_SLOTS: f64 = 300.0;

/// The slot grid for a title of `duration` seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    pub interval: f64,
    pub slots: u32,
}

impl Grid {
    /// `None` when the duration is unknown or too short to preview.
    pub fn new(duration: f64) -> Option<Self> {
        if !duration.is_finite() || duration < MIN_INTERVAL * 2.0 {
            return None;
        }
        // Round to 0.1 s so the grid (and its cache files) are stable when
        // two players report the duration a few milliseconds apart.
        let interval = ((duration / MAX_SLOTS).max(MIN_INTERVAL) * 10.0).ceil() / 10.0;
        let slots = (duration / interval).floor() as u32 + 1;
        Some(Self { interval, slots })
    }

    /// The slot nearest to `t` seconds.
    pub fn slot(&self, t: f64) -> u32 {
        let s = (t.max(0.0) / self.interval).round();
        (s as u32).min(self.slots - 1)
    }

    /// When slot `s` is taken.
    pub fn time(&self, s: u32) -> f64 {
        f64::from(s) * self.interval
    }

    /// Slots to generate after `centre`, nearest first, within `radius`.
    pub fn around(&self, centre: u32, radius: u32) -> impl Iterator<Item = u32> + '_ {
        (1..=radius).flat_map(move |d| {
            let after = centre.checked_add(d).filter(|s| *s < self.slots);
            let before = centre.checked_sub(d);
            after.into_iter().chain(before)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_or_unknown_titles_have_no_grid() {
        assert_eq!(Grid::new(0.0), None);
        assert_eq!(Grid::new(f64::NAN), None);
        assert_eq!(Grid::new(3.0), None);
    }

    #[test]
    fn interval_scales_with_duration() {
        // 22 min episode: 2 s floor is too fine for 300 slots -> 4.4 s.
        assert_eq!(Grid::new(22.0 * 60.0).unwrap().interval, 4.4);
        // 2 h film: 24 s.
        assert_eq!(Grid::new(7200.0).unwrap().interval, 24.0);
        // 5 min clip: 2 s floor.
        let g = Grid::new(300.0).unwrap();
        assert_eq!(g.interval, 2.0);
        assert_eq!(g.slots, 151);
    }

    #[test]
    fn slots_round_and_clamp() {
        let g = Grid::new(100.0).unwrap();
        assert_eq!(g.slot(0.0), 0);
        assert_eq!(g.slot(-5.0), 0);
        assert_eq!(g.slot(2.9), 1);
        assert_eq!(g.slot(3.1), 2);
        assert_eq!(g.slot(1e9), g.slots - 1);
        assert_eq!(g.time(3), 6.0);
    }

    #[test]
    fn neighbours_nearest_first_within_bounds() {
        let g = Grid::new(20.0).unwrap(); // slots 0..=10
        assert_eq!(g.around(1, 3).collect::<Vec<_>>(), vec![2, 0, 3, 4]);
        assert_eq!(g.around(10, 2).collect::<Vec<_>>(), vec![9, 8]);
    }
}
