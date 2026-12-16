//! Seek bar preview frames: bridges the background thumbnailer (mp-thumbs)
//! and the `SeekPreview` global in the UI.
//!
//! Frames arrive as RGBA on the thumbnail thread, are queued here and turned
//! into `slint::Image`s on the UI thread. The tooltip shows the frame of the
//! slot under the pointer, or a neighbouring one while that is being made;
//! with nothing close enough it shows only the time (no placeholder box).

use crate::{AppWindow, SeekPreview};
use mp_thumbs::{Grid, ThumbEvent, Thumbnailer};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

/// How many slots away a stand-in frame may be.
const NEAR_SLOTS: u32 = 2;
/// Frames kept for the current title (each ~330 KB as RGBA).
const MAX_FRAMES: usize = 400;

pub struct SeekPreviews {
    thumbs: Thumbnailer,
    rx: Receiver<ThumbEvent>,
    key: Option<Arc<str>>,
    grid: Option<Grid>,
    frames: HashMap<u32, Image>,
    hover: Option<f64>,
    buffering: bool,
    /// What the UI shows now, to skip redundant property sets.
    shown: Option<u32>,
}

impl SeekPreviews {
    pub fn new(cache_dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let thumbs = Thumbnailer::spawn(cache_dir, move |ev| {
            let _ = tx.send(ev);
        });
        Self {
            thumbs,
            rx,
            key: None,
            grid: None,
            frames: HashMap::new(),
            hover: None,
            buffering: false,
            shown: None,
        }
    }

    /// A stream started playing. `key` identifies title + source for the
    /// disk cache.
    pub fn open(&mut self, ui: &AppWindow, key: &str, url: &str) {
        self.reset(ui);
        self.key = Some(key.into());
        self.thumbs.open(key, url, Vec::new());
    }

    /// Playback ended.
    pub fn close(&mut self, ui: &AppWindow) {
        self.reset(ui);
        self.thumbs.close();
    }

    fn reset(&mut self, ui: &AppWindow) {
        self.key = None;
        self.grid = None;
        self.frames.clear();
        self.hover = None;
        self.shown = None;
        let g = ui.global::<SeekPreview>();
        g.set_available(false);
        g.set_frame(Image::default());
    }

    /// The tooltip points at `t` seconds.
    pub fn want(&mut self, ui: &AppWindow, t: f64) {
        if self.key.is_none() {
            return;
        }
        self.hover = Some(t);
        self.thumbs.want(t);
        self.show(ui);
    }

    /// The main player is (or stopped) waiting for data: previews wait too.
    pub fn set_buffering(&mut self, buffering: bool) {
        if buffering != self.buffering {
            self.buffering = buffering;
            self.thumbs.set_paused(buffering);
        }
    }

    /// Take finished frames from the thumbnail thread.
    pub fn poll(&mut self, ui: &AppWindow) {
        let mut changed = false;
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                ThumbEvent::Ready { key, grid } if self.is_current(&key) => {
                    self.grid = Some(grid);
                }
                ThumbEvent::Frame(t) if self.is_current(&t.key) => {
                    self.grid = Some(t.grid);
                    if self.frames.len() >= MAX_FRAMES {
                        self.frames.clear();
                    }
                    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                        &t.rgba, t.width, t.height,
                    );
                    self.frames.insert(t.slot, Image::from_rgba8(buf));
                    changed = true;
                }
                ThumbEvent::Unavailable { key } if self.is_current(&key) => {
                    self.frames.clear();
                    changed = true;
                }
                _ => {} // for a stream that is no longer playing
            }
        }
        if changed {
            self.shown = None;
            self.show(ui);
        }
    }

    fn is_current(&self, key: &str) -> bool {
        self.key.as_deref() == Some(key)
    }

    fn show(&mut self, ui: &AppWindow) {
        let pick = match (self.grid, self.hover) {
            (Some(grid), Some(t)) => nearest(&grid, t, |s| self.frames.contains_key(&s)),
            _ => None,
        };
        if pick == self.shown {
            return;
        }
        self.shown = pick;
        let g = ui.global::<SeekPreview>();
        match pick.and_then(|s| self.frames.get(&s)) {
            Some(img) => {
                g.set_frame(img.clone());
                g.set_available(true);
            }
            None => g.set_available(false),
        }
    }
}

/// The slot to show for `t`: its own, else the closest within
/// [`NEAR_SLOTS`] (earlier first on ties, as keyframe seeks land early).
fn nearest(grid: &Grid, t: f64, have: impl Fn(u32) -> bool) -> Option<u32> {
    let s = grid.slot(t);
    if have(s) {
        return Some(s);
    }
    (1..=NEAR_SLOTS).find_map(|d| {
        let before = s.checked_sub(d).filter(|b| have(*b));
        let after = Some(s + d).filter(|a| *a < grid.slots && have(*a));
        before.or(after)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_own_slot_then_closest_neighbour() {
        let g = Grid::new(100.0).unwrap(); // 2 s slots
        let have = |set: &'static [u32]| move |s: u32| set.contains(&s);
        assert_eq!(nearest(&g, 20.0, have(&[10, 11])), Some(10));
        assert_eq!(nearest(&g, 20.0, have(&[9, 11])), Some(9));
        assert_eq!(nearest(&g, 20.0, have(&[12])), Some(12));
        // Too far: show no frame rather than a misleading one.
        assert_eq!(nearest(&g, 20.0, have(&[13, 7])), None);
        assert_eq!(nearest(&g, 0.0, have(&[])), None);
    }
}
