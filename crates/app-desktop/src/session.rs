//! Player overlay state machine.
//!
//! Pure logic (no Slint, no mpv): commands in, [`Effect`]s out, so the key
//! rules are unit-tested. `main.rs` applies effects to mp-player and renders
//! [`Session`] into the `PlayerView` struct.
//!
//! # Key handling rules
//!
//! The overlay is either *hidden*, *visible and passive* (shown, but no
//! control focused), or *visible with a focused control*. Any key or pointer
//! movement shows the overlay; it auto-hides after [`HIDE_AFTER`] seconds of
//! inactivity while playing (never while paused, while a panel is open or
//! while the seek bar is being dragged), and hiding drops control focus.
//!
//! Always, in every state:
//! * Space: play / pause.
//! * F fullscreen, M mute, I stats, N next episode.
//! * C toggles the subtitles panel, A the audio panel (switching if the
//!   other one is open).
//!
//! No control focused (overlay hidden or passive):
//! * Left / Right: seek -10 s / +10 s.
//! * Up / Down: volume +5 / -5.
//! * Enter: play / pause, and focus the play button (so a remote's OK key
//!   gets into the controls; a second OK then hits the focused button,
//!   which is play / pause again).
//! * Tab / Shift+Tab: focus the play button.
//! * Esc: hide the overlay if it is visible, otherwise leave the player.
//!
//! A control focused:
//! * Arrows and Tab move focus through the shared focus model (lanes: back;
//!   skip intro or the next-episode buttons; seek bar; control row).
//!   Exceptions: on the seek bar Left / Right seek -10 / +10 s; on the volume
//!   slider Up / Down change the volume.
//! * Enter activates the focused control.
//! * Esc hides the overlay and drops focus.
//!
//! A panel (audio, subtitles, speed) open:
//! * Up / Down / Tab move through its items, Enter picks one and closes the
//!   panel, Esc closes it. Left / Right do nothing. Focus returns to where it
//!   was before the panel opened.

use crate::catalog::Episode;
use crate::focus::{Focus, FocusModel, Move};
use crate::input::Command;

pub const SEEK_STEP: f64 = 10.0;
pub const VOLUME_STEP: f64 = 5.0;
pub const HIDE_AFTER: f64 = 4.0;
pub const NEXT_COUNTDOWN: f64 = 12.0;
/// How long a seek target overrides stale positions reported by mpv.
pub const SEEK_HOLD: f64 = 1.0;
pub const SPEEDS: [f64; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

pub const LANE_TOP: usize = 0;
pub const LANE_PROMPT: usize = 1;
pub const LANE_SEEK: usize = 2;
pub const LANE_CONTROLS: usize = 3;

/// Columns of the control row.
pub mod ctl {
    pub const PREV: usize = 0;
    pub const BACK10: usize = 1;
    pub const PLAY: usize = 2;
    pub const FWD10: usize = 3;
    pub const NEXT: usize = 4;
    pub const MUTE: usize = 5;
    pub const VOLUME: usize = 6;
    pub const SUBTITLES: usize = 7;
    pub const AUDIO: usize = 8;
    pub const SPEED: usize = 9;
    pub const STATS: usize = 10;
    pub const FULLSCREEN: usize = 11;
    pub const COUNT: usize = 12;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    None,
    Audio,
    Subtitles,
    Speed,
}

/// Side effects for the real player / window.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    SetPaused(bool),
    SeekTo(f64),
    SetVolume(f64),
    SetMute(bool),
    SetSpeed(f64),
    SetFullscreen(bool),
    /// Start the current episode from the beginning (after next / prev).
    Restart,
    Leave,
}

/// Playback state reported by mpv, when it has a file loaded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reported {
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    pub buffered: Option<f64>,
    /// mpv reached the end (with keep-open it pauses on the last frame).
    pub eof: bool,
}

#[derive(Debug, Clone)]
pub struct Track {
    pub label: &'static str,
    pub detail: &'static str,
}

pub const AUDIO_TRACKS: &[Track] = &[
    Track {
        label: "English",
        detail: "5.1 surround · Original",
    },
    Track {
        label: "English",
        detail: "Stereo · Audio description",
    },
    Track {
        label: "Deutsch",
        detail: "5.1 surround",
    },
    Track {
        label: "Español",
        detail: "5.1 surround",
    },
    Track {
        label: "Français",
        detail: "Stereo",
    },
];

pub const SUBTITLE_TRACKS: &[Track] = &[
    Track {
        label: "Off",
        detail: "",
    },
    Track {
        label: "English",
        detail: "Full",
    },
    Track {
        label: "English",
        detail: "SDH · for the deaf and hard of hearing",
    },
    Track {
        label: "Español",
        detail: "Full",
    },
    Track {
        label: "Deutsch",
        detail: "Forced",
    },
    Track {
        label: "Français",
        detail: "Full",
    },
];

#[derive(Debug, Clone)]
pub struct Session {
    pub title: String,
    /// Shown when there are no episodes, e.g. "Film · 2024 · 1 h 52 min".
    pub movie_line: String,
    pub episodes: Vec<Episode>,
    pub episode: Option<usize>,

    pub focus: FocusModel,
    pub focus_active: bool,
    pub panel: Panel,
    pub panel_focus: FocusModel,
    panel_return: Option<Focus>,

    pub overlay: bool,
    idle: f64,
    pub scrubbing: bool,
    /// Seconds to keep our own position after a seek, until mpv catches up.
    seek_hold: f64,

    pub position: f64,
    pub duration: f64,
    pub buffered: f64,
    pub paused: bool,
    pub volume: f64,
    pub muted: bool,
    pub speed: usize,
    pub audio: usize,
    pub subtitles: usize,
    pub stats: bool,
    pub fullscreen: bool,
    pub real: bool,
    mock_duration: f64,
    next_dismissed: bool,
}

impl Session {
    pub fn new(
        title: String,
        movie_line: String,
        episodes: Vec<Episode>,
        episode: Option<usize>,
        mock_duration: f64,
    ) -> Self {
        let mut s = Self {
            title,
            movie_line,
            episode: episode.filter(|&e| e < episodes.len()),
            episodes,
            focus: FocusModel::new(vec![1, 0, 1, ctl::COUNT]),
            focus_active: false,
            panel: Panel::None,
            panel_focus: FocusModel::new(vec![]),
            panel_return: None,
            overlay: true,
            idle: 0.0,
            scrubbing: false,
            seek_hold: 0.0,
            position: 0.0,
            duration: mock_duration,
            buffered: 0.0,
            paused: false,
            volume: 80.0,
            muted: false,
            speed: 2,
            audio: 0,
            subtitles: 1,
            stats: false,
            fullscreen: false,
            real: false,
            mock_duration,
            next_dismissed: false,
        };
        s.focus.focus_at(LANE_CONTROLS, ctl::PLAY);
        s.refresh_lanes();
        s
    }

    // ---- derived state -------------------------------------------------

    pub fn has_episodes(&self) -> bool {
        self.episode.is_some()
    }

    pub fn next_episode(&self) -> Option<&Episode> {
        self.episodes.get(self.episode? + 1)
    }

    pub fn current_episode(&self) -> Option<&Episode> {
        self.episodes.get(self.episode?)
    }

    pub fn intro_end(&self) -> f64 {
        (self.duration * 0.15).min(90.0)
    }

    /// Chapter starts (mock: fixed fractions of the runtime).
    pub fn chapters(&self) -> Vec<f64> {
        if self.duration <= 0.0 {
            return Vec::new();
        }
        vec![
            self.intro_end(),
            self.duration * 0.38,
            self.duration * 0.64,
            self.duration * 0.9,
        ]
    }

    pub fn skip_intro_visible(&self) -> bool {
        self.duration > 10.0 && self.position >= 1.0 && self.position < self.intro_end() - 0.5
    }

    pub fn remaining(&self) -> f64 {
        (self.duration - self.position).max(0.0)
    }

    pub fn next_card_visible(&self) -> bool {
        self.next_episode().is_some()
            && !self.next_dismissed
            && self.duration > 20.0
            && self.remaining() <= NEXT_COUNTDOWN
    }

    pub fn panel_items(&self) -> Vec<(String, String, bool)> {
        match self.panel {
            Panel::None => Vec::new(),
            Panel::Audio => tracks(AUDIO_TRACKS, self.audio),
            Panel::Subtitles => tracks(SUBTITLE_TRACKS, self.subtitles),
            Panel::Speed => SPEEDS
                .iter()
                .enumerate()
                .map(|(i, &s)| {
                    (
                        speed_label(s),
                        if s == 1.0 {
                            "Normal".into()
                        } else {
                            String::new()
                        },
                        i == self.speed,
                    )
                })
                .collect(),
        }
    }

    fn refresh_lanes(&mut self) {
        let prompt = if self.next_card_visible() {
            2
        } else if self.skip_intro_visible() {
            1
        } else {
            0
        };
        if self.focus.len(LANE_PROMPT) != prompt {
            self.focus.set_len(LANE_PROMPT, prompt);
        }
    }

    fn wake(&mut self) {
        self.overlay = true;
        self.idle = 0.0;
    }

    fn hide(&mut self) {
        self.overlay = false;
        self.focus_active = false;
    }

    // ---- input -----------------------------------------------------------

    /// The pointer moved over the video.
    pub fn activity(&mut self) {
        self.wake();
    }

    /// Handle a command. Returns whether it was used, and the effects.
    pub fn command(&mut self, cmd: Command) -> (bool, Vec<Effect>) {
        // The pad's Menu / Start button is play / pause while watching.
        let cmd = if cmd == Command::Menu {
            Command::PlayPause
        } else {
            cmd
        };
        let mut fx = Vec::new();
        let was_visible = self.overlay;
        if cmd != Command::Back {
            self.wake();
        }

        // Shortcuts that work in every state.
        match cmd {
            Command::PlayPause => {
                self.toggle_pause(&mut fx);
                return (true, fx);
            }
            Command::Fullscreen => {
                self.fullscreen = !self.fullscreen;
                fx.push(Effect::SetFullscreen(self.fullscreen));
                return (true, fx);
            }
            Command::Mute => {
                self.toggle_mute(&mut fx);
                return (true, fx);
            }
            Command::Stats => {
                self.stats = !self.stats;
                return (true, fx);
            }
            Command::NextEpisode => {
                self.skip_episode(1, &mut fx);
                return (true, fx);
            }
            Command::Subtitles => {
                self.toggle_panel(Panel::Subtitles);
                return (true, fx);
            }
            Command::Audio => {
                self.toggle_panel(Panel::Audio);
                return (true, fx);
            }
            _ => {}
        }

        if self.panel != Panel::None {
            match cmd {
                Command::Up | Command::Prev => {
                    self.panel_focus.go(Move::Up);
                }
                Command::Down | Command::Next => {
                    self.panel_focus.go(Move::Down);
                }
                Command::Activate => {
                    if let Some(f) = self.panel_focus.focus() {
                        self.pick(f.lane, &mut fx);
                    }
                }
                Command::Back => self.close_panel(),
                _ => {}
            }
            return (true, fx);
        }

        if !self.focus_active {
            match cmd {
                Command::Left => self.seek_by(-SEEK_STEP, &mut fx),
                Command::Right => self.seek_by(SEEK_STEP, &mut fx),
                Command::Up => self.volume_by(VOLUME_STEP, &mut fx),
                Command::Down => self.volume_by(-VOLUME_STEP, &mut fx),
                Command::Activate => {
                    self.toggle_pause(&mut fx);
                    self.focus_control(ctl::PLAY);
                }
                Command::Next | Command::Prev => self.focus_control(ctl::PLAY),
                Command::Back => {
                    if was_visible {
                        self.hide();
                    } else {
                        fx.push(Effect::Leave);
                    }
                }
                _ => {}
            }
            return (true, fx);
        }

        let f = self.focus.focus().unwrap_or_default();
        let on = |lane, col| f == Focus::new(lane, col);
        match cmd {
            Command::Left if on(LANE_SEEK, 0) => self.seek_by(-SEEK_STEP, &mut fx),
            Command::Right if on(LANE_SEEK, 0) => self.seek_by(SEEK_STEP, &mut fx),
            Command::Up if on(LANE_CONTROLS, ctl::VOLUME) => self.volume_by(VOLUME_STEP, &mut fx),
            Command::Down if on(LANE_CONTROLS, ctl::VOLUME) => {
                self.volume_by(-VOLUME_STEP, &mut fx)
            }
            Command::Up => _ = self.focus.go(Move::Up),
            Command::Down => _ = self.focus.go(Move::Down),
            Command::Left => _ = self.focus.go(Move::Left),
            Command::Right => _ = self.focus.go(Move::Right),
            Command::Next => _ = self.focus.go(Move::Next),
            Command::Prev => _ = self.focus.go(Move::Prev),
            Command::Activate => self.activate(f, &mut fx),
            Command::Back => self.hide(),
            _ => {}
        }
        (true, fx)
    }

    /// Pointer over a control: focus it.
    pub fn hover(&mut self, lane: usize, col: usize) {
        self.wake();
        self.focus.focus_at(lane, col);
        self.focus_active = true;
    }

    pub fn hover_panel(&mut self, item: usize) {
        self.wake();
        self.panel_focus.focus_at(item, 0);
    }

    pub fn click(&mut self, lane: usize, col: usize) -> Vec<Effect> {
        let mut fx = Vec::new();
        self.hover(lane, col);
        if self.panel != Panel::None {
            // A click outside the panel closes it first.
            self.close_panel();
            self.focus.focus_at(lane, col);
            self.focus_active = true;
        }
        if let Some(f) = self.focus.focus() {
            self.activate(f, &mut fx);
        }
        fx
    }

    pub fn click_panel(&mut self, item: usize) -> Vec<Effect> {
        let mut fx = Vec::new();
        self.wake();
        self.pick(item, &mut fx);
        fx
    }

    /// Click on the bare video: close a panel, else play / pause.
    pub fn surface_click(&mut self) -> Vec<Effect> {
        let mut fx = Vec::new();
        self.wake();
        if self.panel != Panel::None {
            self.close_panel();
        } else {
            self.toggle_pause(&mut fx);
        }
        fx
    }

    pub fn surface_double_click(&mut self) -> Vec<Effect> {
        self.fullscreen = !self.fullscreen;
        vec![Effect::SetFullscreen(self.fullscreen)]
    }

    pub fn seek_to(&mut self, t: f64) -> Vec<Effect> {
        self.wake();
        self.position = t.clamp(0.0, self.duration.max(0.0));
        self.seek_hold = SEEK_HOLD;
        self.refresh_lanes();
        vec![Effect::SeekTo(self.position)]
    }

    pub fn set_volume(&mut self, v: f64) -> Vec<Effect> {
        self.wake();
        self.volume = v.clamp(0.0, 100.0);
        let mut fx = vec![Effect::SetVolume(self.volume)];
        if self.muted && self.volume > 0.0 {
            self.muted = false;
            fx.push(Effect::SetMute(false));
        }
        fx
    }

    pub fn set_scrubbing(&mut self, on: bool) {
        self.wake();
        self.scrubbing = on;
    }

    // ---- time --------------------------------------------------------------

    /// Advance by `dt` seconds. `reported` is mpv's state when it has a file;
    /// otherwise a mock clock runs.
    pub fn tick(&mut self, dt: f64, reported: Option<Reported>) -> Vec<Effect> {
        let mut fx = Vec::new();
        // Ignore a stale end-of-file right after switching episodes.
        let eof = reported.is_some_and(|r| r.eof) && self.seek_hold <= 0.0;
        match reported.filter(|r| r.duration > 0.0) {
            Some(r) => {
                self.real = true;
                self.duration = r.duration;
                if self.seek_hold > 0.0 && (r.position - self.position).abs() > 1.5 {
                    // mpv still reports the old time: keep ours so repeated
                    // seeks accumulate from the target, not the stale value.
                    self.seek_hold -= dt;
                    if !r.paused {
                        self.position = (self.position + dt * SPEEDS[self.speed]).min(r.duration);
                    }
                } else if !self.scrubbing {
                    self.seek_hold = 0.0;
                    self.position = r.position.clamp(0.0, r.duration);
                }
                self.paused = r.paused;
                self.buffered = r
                    .buffered
                    .unwrap_or(r.position)
                    .clamp(self.position, r.duration);
            }
            None => {
                self.real = false;
                self.duration = self.mock_duration;
                if !self.paused {
                    self.position = (self.position + dt * SPEEDS[self.speed]).min(self.duration);
                }
                self.buffered = (self.position + 45.0).min(self.duration);
            }
        }

        if self.overlay && !self.paused && self.panel == Panel::None && !self.scrubbing {
            self.idle += dt;
            if self.idle >= HIDE_AFTER {
                self.hide();
            }
        }

        // Auto-advance when the countdown runs out.
        if self.next_card_visible() && (self.remaining() <= 0.3 || eof) {
            self.skip_episode(1, &mut fx);
        }
        self.refresh_lanes();
        fx
    }

    // ---- actions -------------------------------------------------------------

    fn activate(&mut self, f: Focus, fx: &mut Vec<Effect>) {
        match (f.lane, f.col) {
            (LANE_TOP, _) => fx.push(Effect::Leave),
            (LANE_PROMPT, col) => {
                if self.next_card_visible() {
                    if col == 0 {
                        self.skip_episode(1, fx);
                    } else {
                        self.next_dismissed = true;
                        self.refresh_lanes();
                    }
                } else if self.skip_intro_visible() {
                    let end = self.intro_end();
                    fx.extend(self.seek_to(end));
                }
            }
            (LANE_SEEK, _) => self.toggle_pause(fx),
            (_, ctl::PREV) => self.skip_episode(-1, fx),
            (_, ctl::BACK10) => self.seek_by(-SEEK_STEP, fx),
            (_, ctl::PLAY) => self.toggle_pause(fx),
            (_, ctl::FWD10) => self.seek_by(SEEK_STEP, fx),
            (_, ctl::NEXT) => self.skip_episode(1, fx),
            (_, ctl::MUTE) | (_, ctl::VOLUME) => self.toggle_mute(fx),
            (_, ctl::SUBTITLES) => self.toggle_panel(Panel::Subtitles),
            (_, ctl::AUDIO) => self.toggle_panel(Panel::Audio),
            (_, ctl::SPEED) => self.toggle_panel(Panel::Speed),
            (_, ctl::STATS) => self.stats = !self.stats,
            (_, ctl::FULLSCREEN) => {
                self.fullscreen = !self.fullscreen;
                fx.push(Effect::SetFullscreen(self.fullscreen));
            }
            _ => {}
        }
    }

    fn focus_control(&mut self, col: usize) {
        self.focus.focus_at(LANE_CONTROLS, col);
        self.focus_active = true;
    }

    fn toggle_pause(&mut self, fx: &mut Vec<Effect>) {
        self.paused = !self.paused;
        fx.push(Effect::SetPaused(self.paused));
    }

    fn toggle_mute(&mut self, fx: &mut Vec<Effect>) {
        self.muted = !self.muted;
        fx.push(Effect::SetMute(self.muted));
    }

    fn seek_by(&mut self, d: f64, fx: &mut Vec<Effect>) {
        let t = self.position + d;
        fx.extend(self.seek_to(t));
    }

    fn volume_by(&mut self, d: f64, fx: &mut Vec<Effect>) {
        let v = self.volume + d;
        fx.extend(self.set_volume(v));
    }

    fn skip_episode(&mut self, delta: isize, fx: &mut Vec<Effect>) {
        let Some(cur) = self.episode else { return };
        let Some(next) = cur
            .checked_add_signed(delta)
            .filter(|&n| n < self.episodes.len())
        else {
            return;
        };
        self.episode = Some(next);
        self.position = 0.0;
        self.buffered = 0.0;
        self.next_dismissed = false;
        self.paused = false;
        self.seek_hold = SEEK_HOLD;
        self.refresh_lanes();
        fx.push(Effect::Restart);
    }

    fn toggle_panel(&mut self, p: Panel) {
        if self.panel == p {
            self.close_panel();
            return;
        }
        if self.panel == Panel::None {
            self.panel_return = self.focus_active.then(|| self.focus.focus()).flatten();
        }
        self.panel = p;
        let items = self.panel_items();
        let selected = items.iter().position(|i| i.2).unwrap_or(0);
        self.panel_focus = FocusModel::new(vec![1; items.len()]);
        self.panel_focus.focus_at(selected, 0);
    }

    fn close_panel(&mut self) {
        self.panel = Panel::None;
        match self.panel_return.take() {
            Some(f) => {
                self.focus.focus_at(f.lane, f.col);
                self.focus_active = true;
            }
            None => self.focus_active = false,
        }
    }

    fn pick(&mut self, item: usize, fx: &mut Vec<Effect>) {
        match self.panel {
            Panel::Audio if item < AUDIO_TRACKS.len() => self.audio = item,
            Panel::Subtitles if item < SUBTITLE_TRACKS.len() => self.subtitles = item,
            Panel::Speed if item < SPEEDS.len() => {
                self.speed = item;
                fx.push(Effect::SetSpeed(SPEEDS[item]));
            }
            _ => return,
        }
        self.close_panel();
    }
}

fn tracks(list: &[Track], selected: usize) -> Vec<(String, String, bool)> {
    list.iter()
        .enumerate()
        .map(|(i, t)| (t.label.to_owned(), t.detail.to_owned(), i == selected))
        .collect()
}

pub fn speed_label(s: f64) -> String {
    format!("{s}×")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eps(n: u8) -> Vec<Episode> {
        (1..=n)
            .map(|i| Episode {
                season: 1,
                number: i,
                title: format!("Ep {i}"),
            })
            .collect()
    }

    fn series() -> Session {
        Session::new("Show".into(), String::new(), eps(4), Some(0), 600.0)
    }

    fn cmd(s: &mut Session, c: Command) -> Vec<Effect> {
        s.command(c).1
    }

    #[test]
    fn arrows_seek_and_change_volume_when_nothing_is_focused() {
        let mut s = series();
        s.position = 100.0;
        assert!(!s.focus_active);
        assert_eq!(cmd(&mut s, Command::Right), vec![Effect::SeekTo(110.0)]);
        assert_eq!(cmd(&mut s, Command::Left), vec![Effect::SeekTo(100.0)]);
        assert_eq!(cmd(&mut s, Command::Up), vec![Effect::SetVolume(85.0)]);
        assert_eq!(cmd(&mut s, Command::Down), vec![Effect::SetVolume(80.0)]);
        // Seeking clamps to the media.
        s.position = 5.0;
        assert_eq!(cmd(&mut s, Command::Left), vec![Effect::SeekTo(0.0)]);
    }

    #[test]
    fn enter_toggles_and_focuses_play_then_activates_focused_control() {
        let mut s = series();
        assert_eq!(
            cmd(&mut s, Command::Activate),
            vec![Effect::SetPaused(true)]
        );
        assert!(s.focus_active);
        assert_eq!(s.focus.focus(), Some(Focus::new(LANE_CONTROLS, ctl::PLAY)));
        // Now arrows move focus instead of seeking.
        assert!(cmd(&mut s, Command::Right).is_empty());
        assert_eq!(s.focus.focus(), Some(Focus::new(LANE_CONTROLS, ctl::FWD10)));
        s.position = 50.0;
        assert_eq!(cmd(&mut s, Command::Activate), vec![Effect::SeekTo(60.0)]);
    }

    #[test]
    fn seek_bar_and_volume_slider_keep_their_arrow_keys() {
        let mut s = series();
        s.position = 100.0;
        s.hover(LANE_SEEK, 0);
        assert_eq!(cmd(&mut s, Command::Right), vec![Effect::SeekTo(110.0)]);
        assert_eq!(s.focus.focus(), Some(Focus::new(LANE_SEEK, 0)));
        s.hover(LANE_CONTROLS, ctl::VOLUME);
        assert_eq!(cmd(&mut s, Command::Up), vec![Effect::SetVolume(85.0)]);
        assert_eq!(
            s.focus.focus(),
            Some(Focus::new(LANE_CONTROLS, ctl::VOLUME))
        );
        // Left still moves focus off the slider.
        cmd(&mut s, Command::Left);
        assert_eq!(s.focus.focus(), Some(Focus::new(LANE_CONTROLS, ctl::MUTE)));
    }

    #[test]
    fn escape_closes_panel_then_hides_overlay_then_leaves() {
        let mut s = series();
        cmd(&mut s, Command::Activate); // focus play
        cmd(&mut s, Command::Subtitles);
        assert_eq!(s.panel, Panel::Subtitles);
        assert!(cmd(&mut s, Command::Back).is_empty());
        assert_eq!(s.panel, Panel::None);
        assert!(s.focus_active, "focus returns to the control row");
        assert!(cmd(&mut s, Command::Back).is_empty());
        assert!(!s.overlay && !s.focus_active);
        assert_eq!(cmd(&mut s, Command::Back), vec![Effect::Leave]);
    }

    #[test]
    fn overlay_auto_hides_only_while_playing() {
        let mut s = series();
        s.hover(LANE_CONTROLS, ctl::PLAY);
        s.tick(HIDE_AFTER - 0.5, None);
        assert!(s.overlay);
        s.tick(1.0, None);
        assert!(!s.overlay && !s.focus_active, "hiding drops focus");
        cmd(&mut s, Command::PlayPause);
        assert!(s.overlay, "any key shows it again");
        s.tick(HIDE_AFTER * 3.0, None);
        assert!(s.overlay, "stays while paused");
    }

    #[test]
    fn panels_navigate_pick_and_restore_focus() {
        let mut s = series();
        s.hover(LANE_CONTROLS, ctl::SPEED);
        cmd(&mut s, Command::Activate);
        assert_eq!(s.panel, Panel::Speed);
        assert_eq!(
            s.panel_focus.focus(),
            Some(Focus::new(2, 0)),
            "starts on the selected speed"
        );
        cmd(&mut s, Command::Down);
        cmd(&mut s, Command::Down);
        assert_eq!(cmd(&mut s, Command::Activate), vec![Effect::SetSpeed(1.5)]);
        assert_eq!(s.panel, Panel::None);
        assert_eq!(s.focus.focus(), Some(Focus::new(LANE_CONTROLS, ctl::SPEED)));
        // A and C switch panels; the same key again closes.
        cmd(&mut s, Command::Audio);
        cmd(&mut s, Command::Subtitles);
        assert_eq!(s.panel, Panel::Subtitles);
        cmd(&mut s, Command::Subtitles);
        assert_eq!(s.panel, Panel::None);
        s.toggle_panel(Panel::Audio);
        assert_eq!(s.click_panel(3), vec![]);
        assert_eq!(s.audio, 3);
    }

    #[test]
    fn prompts_appear_in_the_focus_model() {
        let mut s = series();
        s.tick(0.0, None);
        assert_eq!(s.focus.len(LANE_PROMPT), 0);
        s.position = 30.0; // inside the intro (ends at 90 s)
        s.tick(0.0, None);
        assert!(s.skip_intro_visible());
        assert_eq!(s.focus.len(LANE_PROMPT), 1);
        s.hover(LANE_SEEK, 0);
        cmd(&mut s, Command::Up);
        assert_eq!(s.focus.focus(), Some(Focus::new(LANE_PROMPT, 0)));
        assert_eq!(cmd(&mut s, Command::Activate), vec![Effect::SeekTo(90.0)]);
        assert_eq!(s.focus.len(LANE_PROMPT), 0);
        assert_eq!(
            s.focus.focus(),
            Some(Focus::new(LANE_SEEK, 0)),
            "focus left the vanished prompt"
        );
    }

    #[test]
    fn next_episode_card_counts_down_and_advances() {
        let mut s = series();
        s.paused = true;
        s.position = 600.0 - NEXT_COUNTDOWN + 1.0;
        s.tick(0.0, None);
        assert!(s.next_card_visible());
        assert_eq!(s.focus.len(LANE_PROMPT), 2);
        // Cancel hides it for this episode.
        s.hover(LANE_PROMPT, 1);
        cmd(&mut s, Command::Activate);
        assert!(!s.next_card_visible());
        // Play-through advances automatically when not dismissed.
        let mut s = series();
        s.position = 599.0;
        let fx = s.tick(1.0, None);
        assert_eq!(fx, vec![Effect::Restart]);
        assert_eq!(s.episode, Some(1));
        assert_eq!(s.position, 0.0);
    }

    #[test]
    fn end_of_file_advances_even_if_short_of_the_duration() {
        let mut s = series();
        let r = Reported {
            position: 32.4,
            duration: 33.0,
            paused: true,
            buffered: None,
            eof: true,
        };
        assert_eq!(s.tick(0.1, Some(r)), vec![Effect::Restart]);
        assert_eq!(s.episode, Some(1));
        // The old file still reports EOF for a moment: no second skip.
        assert!(s.tick(0.1, Some(r)).is_empty());
        assert_eq!(s.episode, Some(1));
    }

    #[test]
    fn last_episode_and_movies_have_no_next() {
        let mut s = series();
        s.episode = Some(3);
        s.position = 595.0;
        s.tick(0.0, None);
        assert!(!s.next_card_visible());
        assert!(cmd(&mut s, Command::NextEpisode).is_empty());
        let mut m = Session::new("Film".into(), "Film".into(), Vec::new(), None, 600.0);
        assert!(!m.has_episodes());
        assert!(cmd(&mut m, Command::NextEpisode).is_empty());
    }

    #[test]
    fn reported_state_overrides_the_mock_clock() {
        let mut s = series();
        s.tick(
            1.0,
            Some(Reported {
                position: 12.0,
                duration: 33.0,
                paused: true,
                buffered: Some(20.0),
                eof: false,
            }),
        );
        assert!(s.real);
        assert_eq!(
            (s.position, s.duration, s.paused, s.buffered),
            (12.0, 33.0, true, 20.0)
        );
        s.tick(1.0, None);
        assert!(!s.real);
        assert_eq!(s.duration, 600.0);
    }

    #[test]
    fn repeated_seeks_accumulate_while_mpv_reports_stale_time() {
        let mut s = series();
        let at = |p| {
            Some(Reported {
                position: p,
                duration: 600.0,
                paused: false,
                buffered: None,
                eof: false,
            })
        };
        s.tick(0.1, at(100.0));
        assert_eq!(cmd(&mut s, Command::Right), vec![Effect::SeekTo(110.0)]);
        s.tick(0.1, at(100.1)); // mpv has not caught up yet
        assert_eq!(cmd(&mut s, Command::Right), vec![Effect::SeekTo(120.1)]);
        s.tick(0.1, at(120.2)); // caught up: follow mpv again
        assert_eq!(s.position, 120.2);
        s.tick(2.0, at(122.2));
        assert_eq!(s.position, 122.2);
    }

    #[test]
    fn global_shortcuts_work_in_any_state() {
        let mut s = series();
        assert_eq!(cmd(&mut s, Command::Mute), vec![Effect::SetMute(true)]);
        assert_eq!(
            cmd(&mut s, Command::Fullscreen),
            vec![Effect::SetFullscreen(true)]
        );
        cmd(&mut s, Command::Stats);
        assert!(s.stats);
        assert_eq!(cmd(&mut s, Command::NextEpisode), vec![Effect::Restart]);
        assert_eq!(s.episode, Some(1));
        // Raising the volume unmutes.
        assert_eq!(
            s.set_volume(50.0),
            vec![Effect::SetVolume(50.0), Effect::SetMute(false)]
        );
    }
}
