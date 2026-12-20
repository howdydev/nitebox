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
//! * F fullscreen, M mute, I stats, N next episode, P picture-in-picture,
//!   V the picture & subtitle adjustments panel.
//! * G / H: subtitles 0.1 s earlier / later (shown briefly on screen).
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
//! * The adjustments panel stays open: Left / Right change the focused
//!   setting, Enter steps it forward.
//!
//! Picture-in-picture: Esc (or double click) goes back to the full window.
//!
//! Sleep timer (moon button, [`Panel::Sleep`]): when it runs out (or at the
//! end of the episode), the video pauses and the screen dims. Any key,
//! click or pointer movement lifts the dim; the video stays paused.
//!
//! "Are you still watching?": after [`STILL_WATCHING_AFTER`] episodes in a
//! row started by auto-play with no input at all, the next auto-play pauses
//! instead and asks. Left / Right pick Continue or Stop, OK / Enter chooses,
//! Space continues, Esc / Back stops (leaves the player). Any input while
//! watching resets the count.
//!
//! TV remotes (Android) differ when no control is focused: Up / Down move
//! into the controls instead of changing the volume (the remote has its own
//! volume keys): Up focuses the skip button if shown, else the seek bar;
//! Down focuses the play button. OK on hidden controls just shows them and
//! focuses play (or the skip button) without pausing. A skip button that
//! appears takes focus by itself.

use crate::catalog::Episode;

/// Android TV remote rules (see the module docs).
const TV: bool = cfg!(target_os = "android");
use crate::focus::{Focus, FocusModel, Move};
use crate::input::Command;
use mp_core::skip::overlay::{OverlayOptions, Prompt, prompt};
use mp_core::skip::{Segment, SegmentKind, SkipSegments, SkipSource};

pub const SEEK_STEP: f64 = 10.0;
pub const VOLUME_STEP: f64 = 5.0;
pub const HIDE_AFTER: f64 = 4.0;
/// How long the volume indicator shows after a change, seconds.
pub const VOLUME_FLASH: f64 = 1.2;
/// How long a short notice ("Subtitles 0.3 s later") shows, seconds.
pub const NOTICE_FLASH: f64 = 1.6;
/// mpv audio filter for night mode: a compressor tames loud peaks, then
/// dynaudnorm lifts quiet passages (dialogue) a little.
pub const NIGHT_FILTER: &str = "lavfi=[acompressor=threshold=0.063:ratio=4:attack=5:release=200:makeup=2,dynaudnorm=f=250:g=15:p=0.9:m=8]";
/// mpv audio filter for dialogue boost: cut rumble and the low-mid boom
/// that buries voices, lift the speech presence range (1-4 kHz), then a
/// limiter so the lift never clips.
pub const DIALOGUE_FILTER: &str = "lavfi=[highpass=f=90,equalizer=f=250:t=q:w=1.2:g=-4,equalizer=f=2500:t=q:w=1.4:g=6,alimiter=limit=0.95:level=disabled]";

/// The mpv `af` list for night mode and dialogue boost (either, both or
/// neither; dialogue first so the compressor evens out the boosted voices).
pub fn audio_filters(night: bool, dialogue: bool) -> String {
    let mut f: Vec<&str> = Vec::new();
    if dialogue {
        f.push(DIALOGUE_FILTER);
    }
    if night {
        f.push(NIGHT_FILTER);
    }
    f.join(",")
}
/// Default next-episode countdown, seconds.
pub const NEXT_COUNTDOWN: f64 = 12.0;
/// How long a seek target overrides stale positions reported by mpv.
pub const SEEK_HOLD: f64 = 1.0;
/// Auto-played episodes in a row (no input) before "Are you still watching?".
pub const STILL_WATCHING_AFTER: u32 = 3;
/// Sleep timer choices: label and minutes (0 = off, `None` = end of episode).
pub const SLEEP_CHOICES: [(&str, Option<u32>); 6] = [
    ("Off", Some(0)),
    ("End of this episode", None),
    ("15 minutes", Some(15)),
    ("30 minutes", Some(30)),
    ("60 minutes", Some(60)),
    ("90 minutes", Some(90)),
];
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
    pub const ADJUST: usize = 11;
    pub const SLEEP: usize = 12;
    pub const PIP: usize = 13;
    pub const FULLSCREEN: usize = 14;
    pub const COUNT: usize = 15;
    /// Android is always fullscreen and has no picture-in-picture window:
    /// the row stops before PIP.
    pub const SHOWN: usize = if cfg!(target_os = "android") {
        PIP
    } else {
        COUNT
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    None,
    Audio,
    Subtitles,
    Speed,
    Sources,
    /// Aspect ratio, zoom, subtitle size / position / delay, audio delay.
    Adjust,
    /// Sleep timer choices.
    Sleep,
}

/// The sleep timer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sleep {
    Off,
    /// Pause when this episode (or film) ends instead of playing the next.
    EndOfEpisode,
    /// Seconds of playback left.
    After(f64),
}

/// Aspect ratio choices: label, mpv `video-aspect-override`.
pub const ASPECTS: [(&str, &str); 6] = [
    ("Auto", "no"),
    ("16:9", "16:9"),
    ("4:3", "4:3"),
    ("1.85:1", "1.85"),
    ("2.39:1", "2.39"),
    ("21:9", "2.333"),
];
/// Zoom choices: label, mpv `panscan`, `keepaspect`, `video-zoom` (log2).
pub const ZOOMS: [(&str, &str, &str, &str); 5] = [
    ("Fit", "0", "yes", "0"),
    ("Fill (crop)", "1", "yes", "0"),
    ("Stretch", "0", "no", "0"),
    ("Zoom 110%", "0", "yes", "0.1375"),
    ("Zoom 125%", "0", "yes", "0.3219"),
];
/// Subtitle size, relative to the size set in Settings (mpv `sub-scale`).
pub const SUB_SCALES: [f64; 12] = [0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0, 1.15, 1.3, 1.5, 1.75, 2.0];
/// The SUB_SCALES entry for 1.0 (the size set in Settings).
pub const SUB_SCALE_DEFAULT: usize = 6;
/// Subtitle height, mpv `sub-pos` (100 = bottom).
pub const SUB_POSITIONS: [(&str, u32); 5] = [
    ("Bottom", 100),
    ("Up a little", 95),
    ("Higher", 90),
    ("Much higher", 82),
    ("Top", 10),
];
pub const DELAY_STEP: f64 = 0.1;
pub const DELAY_MAX: f64 = 30.0;

/// Rows of the adjustments panel.
pub mod adj {
    pub const ASPECT: usize = 0;
    pub const ZOOM: usize = 1;
    pub const SUB_SIZE: usize = 2;
    pub const SUB_POS: usize = 3;
    pub const SUB_DELAY: usize = 4;
    pub const AUDIO_DELAY: usize = 5;
    pub const NIGHT: usize = 6;
    pub const DIALOGUE: usize = 7;
    pub const RESET: usize = 8;
}

/// Per-session picture and subtitle adjustments (reset for each title).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Adjust {
    pub aspect: usize,
    pub zoom: usize,
    pub sub_scale: usize,
    pub sub_pos: usize,
    /// Seconds; positive shows subtitles later.
    pub sub_delay: f64,
    /// Seconds; positive plays audio later.
    pub audio_delay: f64,
    /// Night mode (a saved preference, so Reset leaves it alone).
    pub night: bool,
    /// Dialogue boost (saved like night mode).
    pub dialogue: bool,
    /// The subtitle size set in Settings, in percent: the panel shows the
    /// size as Settings does (that size times the in-player scale).
    pub sub_base: u32,
}

impl Default for Adjust {
    fn default() -> Self {
        Self {
            aspect: 0,
            zoom: 0,
            sub_scale: SUB_SCALE_DEFAULT,
            sub_pos: 0,
            sub_delay: 0.0,
            audio_delay: 0.0,
            night: false,
            dialogue: false,
            sub_base: 100,
        }
    }
}

impl Adjust {
    /// The mpv properties for these adjustments.
    pub fn props(&self) -> Vec<(&'static str, String)> {
        let z = ZOOMS[self.zoom];
        vec![
            ("video-aspect-override", ASPECTS[self.aspect].1.to_owned()),
            ("panscan", z.1.to_owned()),
            ("keepaspect", z.2.to_owned()),
            ("video-zoom", z.3.to_owned()),
            ("sub-scale", SUB_SCALES[self.sub_scale].to_string()),
            ("sub-pos", SUB_POSITIONS[self.sub_pos].1.to_string()),
            ("sub-delay", format!("{:.2}", self.sub_delay)),
            ("audio-delay", format!("{:.2}", self.audio_delay)),
        ]
    }

    /// Change one row by `dir` (-1 / +1). Lists wrap, delays clamp.
    pub fn step(&mut self, row: usize, dir: i32) {
        let cycle = |i: usize, n: usize| (i as i32 + dir).rem_euclid(n as i32) as usize;
        let delay = |d: f64| {
            let v = (d + f64::from(dir) * DELAY_STEP).clamp(-DELAY_MAX, DELAY_MAX);
            (v * 10.0).round() / 10.0
        };
        match row {
            adj::ASPECT => self.aspect = cycle(self.aspect, ASPECTS.len()),
            adj::ZOOM => self.zoom = cycle(self.zoom, ZOOMS.len()),
            adj::SUB_SIZE => {
                self.sub_scale =
                    (self.sub_scale as i32 + dir).clamp(0, SUB_SCALES.len() as i32 - 1) as usize
            }
            adj::SUB_POS => self.sub_pos = cycle(self.sub_pos, SUB_POSITIONS.len()),
            adj::SUB_DELAY => self.sub_delay = delay(self.sub_delay),
            adj::AUDIO_DELAY => self.audio_delay = delay(self.audio_delay),
            adj::NIGHT => self.night = !self.night,
            adj::DIALOGUE => self.dialogue = !self.dialogue,
            adj::RESET => {
                *self = Self {
                    night: self.night,
                    dialogue: self.dialogue,
                    sub_base: self.sub_base,
                    ..Self::default()
                }
            }
            _ => {}
        }
    }

    /// Panel rows: label, current value, changed from the default.
    pub fn rows(&self) -> Vec<(String, String, bool)> {
        let d = Self::default();
        let secs = |v: f64| {
            if v == 0.0 {
                "0 s".to_owned()
            } else {
                format!("{v:+.1} s")
            }
        };
        vec![
            (
                "Aspect ratio".into(),
                ASPECTS[self.aspect].0.into(),
                self.aspect != d.aspect,
            ),
            (
                "Zoom".into(),
                ZOOMS[self.zoom].0.into(),
                self.zoom != d.zoom,
            ),
            (
                "Subtitle size".into(),
                format!(
                    "{}%",
                    (SUB_SCALES[self.sub_scale] * f64::from(self.sub_base)).round()
                ),
                self.sub_scale != d.sub_scale,
            ),
            (
                "Subtitle position".into(),
                SUB_POSITIONS[self.sub_pos].0.into(),
                self.sub_pos != d.sub_pos,
            ),
            (
                "Subtitle delay".into(),
                secs(self.sub_delay),
                self.sub_delay != 0.0,
            ),
            (
                "Audio delay".into(),
                secs(self.audio_delay),
                self.audio_delay != 0.0,
            ),
            (
                "Night mode".into(),
                if self.night { "On" } else { "Off" }.into(),
                self.night,
            ),
            (
                "Dialogue boost".into(),
                if self.dialogue { "On" } else { "Off" }.into(),
                self.dialogue,
            ),
            ("Reset all".into(), String::new(), false),
        ]
    }
}

/// What to do when a skippable segment starts (mirrors the setting).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipMode {
    Ask,
    Auto,
    Off,
}

/// Behaviour from the user's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    pub seek_step: f64,
    pub skip_intro: SkipMode,
    pub skip_recap: SkipMode,
    pub next_episode_prompt: bool,
    pub autoplay_next: bool,
    pub countdown: f64,
    pub night_mode: bool,
    pub dialogue_boost: bool,
    /// Settings > Subtitles > Size, in percent.
    pub sub_size_pct: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            seek_step: SEEK_STEP,
            skip_intro: SkipMode::Ask,
            skip_recap: SkipMode::Ask,
            next_episode_prompt: true,
            autoplay_next: true,
            countdown: NEXT_COUNTDOWN,
            night_mode: false,
            dialogue_boost: false,
            sub_size_pct: 100,
        }
    }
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
    /// Play episode `n` of the list (after next / prev / auto-advance).
    PlayEpisode(usize),
    SetAudioTrack(Option<i64>),
    SetSubtitleTrack(Option<i64>),
    /// Switch to source `n` of the list.
    PickSource(usize),
    /// Set an mpv property (aspect, zoom, subtitle and audio adjustments).
    SetProp(&'static str, String),
    /// Enter or leave picture-in-picture (a small always-on-top window).
    SetPip(bool),
    /// Night mode audio on or off (the caller also saves the preference).
    SetNightMode(bool),
    /// Dialogue boost on or off (the caller also saves the preference).
    SetDialogueBoost(bool),
    Leave,
    /// Leave the player for the title page's source picker.
    ChangeSource,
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

/// An audio or subtitle choice. `id` is mpv's track id (`None`: off).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub id: Option<i64>,
    pub label: String,
    pub detail: String,
}

impl Track {
    pub fn new(id: Option<i64>, label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            detail: detail.into(),
        }
    }

    pub fn off() -> Self {
        Self::new(None, "Off", "")
    }
}

/// Placeholder tracks for the mock catalog.
pub fn mock_audio_tracks() -> Vec<Track> {
    [
        ("English", "5.1 surround · Original"),
        ("English", "Stereo · Audio description"),
        ("Deutsch", "5.1 surround"),
        ("Español", "5.1 surround"),
        ("Français", "Stereo"),
    ]
    .iter()
    .enumerate()
    .map(|(i, (l, d))| Track::new(Some(i as i64 + 1), *l, *d))
    .collect()
}

pub fn mock_subtitle_tracks() -> Vec<Track> {
    let mut v = vec![Track::off()];
    v.extend(
        [
            ("English", "Full"),
            ("English", "SDH · for the deaf and hard of hearing"),
            ("Español", "Full"),
            ("Deutsch", "Forced"),
            ("Français", "Full"),
        ]
        .iter()
        .enumerate()
        .map(|(i, (l, d))| Track::new(Some(i as i64 + 1), *l, *d)),
    );
    v
}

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
    /// TV: the skip button was showing on the last tick (focus it when it
    /// appears).
    skip_shown: bool,
    pub scrubbing: bool,
    /// Seconds to keep our own position after a seek, until mpv catches up.
    seek_hold: f64,
    /// Seconds to ignore end-of-file after switching videos (the old file
    /// still reports it for a moment).
    eof_guard: f64,

    pub position: f64,
    pub duration: f64,
    pub buffered: f64,
    pub paused: bool,
    pub volume: f64,
    pub muted: bool,
    pub speed: usize,
    pub audio: usize,
    pub subtitles: usize,
    pub audio_tracks: Vec<Track>,
    pub subtitle_tracks: Vec<Track>,
    /// Sources for this video (label, detail) and the one playing.
    pub sources: Vec<(String, String)>,
    pub source: usize,
    pub stats: bool,
    pub fullscreen: bool,
    /// Picture-in-picture mini window.
    pub pip: bool,
    pub adjust: Adjust,
    /// Seconds left showing the volume indicator (after wheel / arrow keys).
    pub volume_flash: f64,
    /// A short notice over the video and the seconds left showing it.
    pub notice: String,
    pub notice_flash: f64,
    wheel_acc: f64,
    /// mpv is reporting a loaded file.
    pub real: bool,
    /// A real item: no mock clock while nothing is loaded.
    pub live: bool,
    /// A trailer: no progress, subtitles search or presence for it.
    pub trailer: bool,
    /// Loading or error text over the video.
    pub status: Option<String>,
    pub status_error: bool,
    pub opts: Options,
    /// Chapter starts from the file, when known.
    chapter_marks: Option<Vec<f64>>,
    segments: SkipSegments,
    /// From chapter titles, and from AniSkip / audio fingerprints; merged
    /// into `segments` (most trusted source per kind wins).
    chapter_segments: Vec<Segment>,
    found_segments: Vec<Segment>,
    /// Segments already auto-skipped (by start time), so a seek back into
    /// one is not skipped again.
    auto_skipped: Vec<f64>,
    mock_duration: f64,
    next_dismissed: bool,
    /// Seconds left before auto-play, while the next-episode card shows.
    next_countdown: Option<f64>,
    pub sleep: Sleep,
    /// The sleep timer ran out: video paused, screen dimmed until any input.
    pub slept: bool,
    /// Episodes started by auto-play in a row with no input.
    auto_played: u32,
    /// "Are you still watching?" is showing (video paused).
    pub still_watching: bool,
    /// Focused button on it: 0 Continue, 1 Stop.
    pub still_focus: usize,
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
            focus: FocusModel::new(vec![1, 0, 1, ctl::SHOWN]),
            focus_active: false,
            panel: Panel::None,
            panel_focus: FocusModel::new(vec![]),
            panel_return: None,
            overlay: true,
            idle: 0.0,
            skip_shown: false,
            scrubbing: false,
            seek_hold: 0.0,
            eof_guard: 0.0,
            position: 0.0,
            duration: mock_duration,
            buffered: 0.0,
            paused: false,
            volume: 80.0,
            muted: false,
            speed: 2,
            audio: 0,
            subtitles: 1,
            audio_tracks: mock_audio_tracks(),
            subtitle_tracks: mock_subtitle_tracks(),
            sources: Vec::new(),
            source: 0,
            stats: false,
            fullscreen: false,
            pip: false,
            adjust: Adjust::default(),
            volume_flash: 0.0,
            notice: String::new(),
            notice_flash: 0.0,
            wheel_acc: 0.0,
            real: false,
            live: false,
            trailer: false,
            status: None,
            status_error: false,
            opts: Options::default(),
            chapter_marks: None,
            segments: mock_segments(mock_duration),
            chapter_segments: Vec::new(),
            found_segments: Vec::new(),
            auto_skipped: Vec::new(),
            mock_duration,
            next_dismissed: false,
            next_countdown: None,
            sleep: Sleep::Off,
            slept: false,
            auto_played: 0,
            still_watching: false,
            still_focus: 0,
        };
        s.focus.focus_at(LANE_CONTROLS, ctl::PLAY);
        s.refresh_lanes();
        s
    }

    // ---- derived state -------------------------------------------------

    /// Apply the user's settings (night mode is shown in the adjustments).
    pub fn set_options(&mut self, opts: Options) {
        self.opts = opts;
        self.adjust.night = opts.night_mode;
        self.adjust.dialogue = opts.dialogue_boost;
        self.adjust.sub_base = opts.sub_size_pct;
    }

    pub fn has_episodes(&self) -> bool {
        self.episode.is_some()
    }

    pub fn next_episode(&self) -> Option<&Episode> {
        self.episodes.get(self.episode? + 1)
    }

    pub fn current_episode(&self) -> Option<&Episode> {
        self.episodes.get(self.episode?)
    }

    /// Chapter starts: the file's, else (mock items only) fixed fractions.
    pub fn chapters(&self) -> Vec<f64> {
        if let Some(c) = &self.chapter_marks {
            return c.clone();
        }
        if self.duration <= 0.0 || self.live {
            return Vec::new();
        }
        let intro = self
            .segments
            .intro()
            .map_or(self.duration * 0.15, |s| s.end);
        vec![
            intro,
            self.duration * 0.38,
            self.duration * 0.64,
            self.duration * 0.9,
        ]
    }

    /// The overlay prompt for the current position.
    fn prompt(&self) -> Option<Prompt> {
        if self.duration <= 10.0 {
            return None;
        }
        let opts = OverlayOptions {
            fallback_next_secs: self.opts.countdown.max(NEXT_COUNTDOWN),
            ..Default::default()
        };
        let has_next = self.next_episode().is_some();
        prompt(
            &self.segments,
            self.position,
            self.duration,
            has_next,
            &opts,
        )
    }

    /// The skip button: its target and label ("Skip intro" / "Skip recap").
    pub fn skip_button(&self) -> Option<(f64, &'static str)> {
        if self.next_card_visible() {
            return None;
        }
        match self.prompt()? {
            Prompt::SkipIntro { to } if self.opts.skip_intro == SkipMode::Ask => {
                Some((to, "Skip intro"))
            }
            Prompt::SkipRecap { to } if self.opts.skip_recap == SkipMode::Ask => {
                Some((to, "Skip recap"))
            }
            _ => None,
        }
    }

    pub fn skip_intro_visible(&self) -> bool {
        self.skip_button().is_some()
    }

    pub fn remaining(&self) -> f64 {
        (self.duration - self.position).max(0.0)
    }

    pub fn next_card_visible(&self) -> bool {
        self.opts.next_episode_prompt
            && self.next_episode().is_some()
            && !self.next_dismissed
            && matches!(self.prompt(), Some(Prompt::NextEpisode { .. }))
    }

    /// Countdown shown on the next-episode card: (fraction left, seconds).
    pub fn next_countdown(&self) -> (f64, f64) {
        match self.next_countdown {
            Some(c) => (
                (c / self.opts.countdown.max(1.0)).clamp(0.0, 1.0),
                c.max(0.0),
            ),
            None => (1.0, self.remaining()),
        }
    }

    /// Use the file's chapters: marks on the seek bar, and intro / recap /
    /// credits segments from their titles.
    pub fn set_chapters(&mut self, chapters: &[(f64, Option<String>)]) {
        let marks: Vec<f64> = chapters.iter().map(|c| c.0).filter(|t| *t > 0.5).collect();
        let list: Vec<mp_core::skip::chapters::Chapter> = chapters
            .iter()
            .map(|(t, title)| mp_core::skip::chapters::Chapter {
                time: *t,
                title: title.clone(),
            })
            .collect();
        self.chapter_segments = mp_core::skip::chapters::detect(&list, self.duration);
        self.merge_segments();
        self.chapter_marks = Some(marks);
        self.refresh_lanes();
    }

    /// Intro / recap / credits found online (AniSkip) or by comparing
    /// episode audio.
    pub fn set_found_segments(&mut self, list: Vec<Segment>) {
        self.found_segments = list;
        self.merge_segments();
    }

    fn merge_segments(&mut self) {
        self.segments =
            SkipSegments::merge([self.chapter_segments.clone(), self.found_segments.clone()]);
    }

    /// Real tracks from the file, with mpv's current selection.
    pub fn set_tracks(
        &mut self,
        audio: Vec<Track>,
        audio_sel: usize,
        subs: Vec<Track>,
        sub_sel: usize,
    ) {
        self.audio = audio_sel.min(audio.len().saturating_sub(1));
        self.subtitles = sub_sel.min(subs.len().saturating_sub(1));
        self.audio_tracks = audio;
        self.subtitle_tracks = subs;
        if matches!(self.panel, Panel::Audio | Panel::Subtitles) {
            self.resize_panel();
        }
    }

    pub fn set_sources(&mut self, sources: Vec<(String, String)>, selected: usize) {
        self.sources = sources;
        self.source = selected;
        self.refresh_lanes();
        if self.panel == Panel::Sources {
            self.resize_panel();
        }
    }

    /// Show a loading or error message over the video (`None` hides it).
    pub fn set_status(&mut self, text: Option<String>, error: bool) {
        self.status = text;
        self.status_error = error;
        if error {
            self.wake();
        }
    }

    /// A new video is about to load: reset what belongs to the old one.
    pub fn new_video(&mut self) {
        self.position = 0.0;
        self.buffered = 0.0;
        self.real = false;
        if self.live {
            self.duration = 0.0;
        }
        self.chapter_marks = None;
        self.chapter_segments.clear();
        self.found_segments.clear();
        self.segments = if self.live {
            SkipSegments::default()
        } else {
            mock_segments(self.mock_duration)
        };
        self.auto_skipped.clear();
        self.next_dismissed = false;
        self.next_countdown = None;
        self.seek_hold = 0.0;
        self.eof_guard = SEEK_HOLD;
        self.refresh_lanes();
    }

    /// Switch to another episode in the list without playing (the caller
    /// loads it).
    pub fn set_episodes(&mut self, episodes: Vec<Episode>, index: Option<usize>) {
        self.episode = index.filter(|&i| i < episodes.len());
        self.episodes = episodes;
        self.refresh_lanes();
    }

    pub fn panel_items(&self) -> Vec<(String, String, bool)> {
        match self.panel {
            Panel::None => Vec::new(),
            Panel::Audio => tracks(&self.audio_tracks, self.audio),
            Panel::Subtitles => tracks(&self.subtitle_tracks, self.subtitles),
            Panel::Sources => self
                .sources
                .iter()
                .enumerate()
                .map(|(i, (l, d))| (l.clone(), d.clone(), i == self.source))
                .collect(),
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
            Panel::Adjust => self.adjust.rows(),
            Panel::Sleep => {
                let cur = self.sleep_choice();
                SLEEP_CHOICES
                    .iter()
                    .enumerate()
                    .map(|(i, (label, _))| {
                        let detail = match self.sleep {
                            Sleep::After(left) if i == cur => {
                                format!("{} min left", (left / 60.0).ceil().max(1.0))
                            }
                            _ => String::new(),
                        };
                        ((*label).to_owned(), detail, i == cur)
                    })
                    .collect()
            }
        }
    }

    /// Index in [`SLEEP_CHOICES`] of the running timer.
    fn sleep_choice(&self) -> usize {
        match self.sleep {
            Sleep::Off => 0,
            Sleep::EndOfEpisode => 1,
            Sleep::After(left) => {
                // The choice whose length is the closest at or above what is left.
                SLEEP_CHOICES
                    .iter()
                    .position(|c| {
                        c.1.is_some_and(|m| m > 0 && f64::from(m) * 60.0 >= left - 0.5)
                    })
                    .unwrap_or(SLEEP_CHOICES.len() - 1)
            }
        }
    }

    /// Short label for the sleep timer ("Sleep 24 min", "Sleep: end of episode").
    pub fn sleep_label(&self) -> String {
        match self.sleep {
            Sleep::Off => String::new(),
            Sleep::EndOfEpisode => "End of episode".to_owned(),
            Sleep::After(left) => format!("{} min", (left / 60.0).ceil().max(1.0)),
        }
    }

    fn refresh_lanes(&mut self) {
        let top = if self.sources.is_empty() { 1 } else { 2 };
        if self.focus.len(LANE_TOP) != top {
            self.focus.set_len(LANE_TOP, top);
        }
        let prompt = if self.still_watching || self.next_card_visible() {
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

    /// Any input from the person: they are still there. Resets the
    /// auto-play count and lifts the sleep dim. Returns true if the dim was
    /// lifted (the input is used up by that).
    fn user_input(&mut self) -> bool {
        self.auto_played = 0;
        if self.slept {
            self.slept = false;
            self.wake();
            self.focus_control(ctl::PLAY);
            return true;
        }
        false
    }

    // ---- input -----------------------------------------------------------

    /// The pointer moved over the video.
    pub fn activity(&mut self) {
        self.user_input();
        self.wake();
    }

    /// The pointer left the window. Picture-in-picture hides its controls
    /// at once (they cover much of the small video); the full window keeps
    /// the usual delay.
    pub fn pointer_left(&mut self) {
        if self.pip && self.panel == Panel::None && !self.scrubbing {
            self.hide();
        }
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
        if self.user_input() {
            return (true, fx);
        }
        if self.still_watching {
            self.wake();
            self.focus.focus_at(LANE_PROMPT, self.still_focus);
            self.focus_active = true;
            match cmd {
                Command::Left | Command::Prev => self.still_focus = 0,
                Command::Right | Command::Next => self.still_focus = 1,
                Command::PlayPause => self.still_answer(0, &mut fx),
                Command::Activate => self.still_answer(self.still_focus, &mut fx),
                Command::Back => self.still_answer(1, &mut fx),
                _ => {}
            }
            if self.still_watching {
                self.focus.focus_at(LANE_PROMPT, self.still_focus);
            }
            return (true, fx);
        }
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
            Command::Fullscreen | Command::Pip if cfg!(target_os = "android") => {}
            Command::Fullscreen => {
                if self.pip {
                    self.toggle_pip(&mut fx);
                }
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
            Command::Adjust => {
                self.toggle_panel(Panel::Adjust);
                return (true, fx);
            }
            Command::Pip => {
                self.toggle_pip(&mut fx);
                return (true, fx);
            }
            Command::DialogueBoost => {
                self.step_adjust(adj::DIALOGUE, 1, &mut fx);
                return (true, fx);
            }
            Command::SubEarlier | Command::SubLater => {
                let dir = if cmd == Command::SubLater { 1 } else { -1 };
                self.step_adjust(adj::SUB_DELAY, dir, &mut fx);
                return (true, fx);
            }
            Command::Back if self.pip && self.panel == Panel::None => {
                self.toggle_pip(&mut fx);
                return (true, fx);
            }
            _ => {}
        }

        if self.panel == Panel::Adjust {
            let row = self.panel_focus.focus().map(|f| f.lane);
            match (cmd, row) {
                (Command::Left, Some(r)) => self.step_adjust(r, -1, &mut fx),
                (Command::Right | Command::Activate, Some(r)) => self.step_adjust(r, 1, &mut fx),
                (Command::Up | Command::Prev, _) => _ = self.panel_focus.go(Move::Up),
                (Command::Down | Command::Next, _) => _ = self.panel_focus.go(Move::Down),
                (Command::Back, _) => self.close_panel(),
                _ => {}
            }
            return (true, fx);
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

        if !self.focus_active && TV {
            let skip = self.skip_intro_visible() || self.next_card_visible();
            match cmd {
                Command::Up if skip => self.focus_prompt(),
                Command::Up => {
                    self.focus.focus_at(LANE_SEEK, 0);
                    self.focus_active = true;
                }
                Command::Down => self.focus_control(ctl::PLAY),
                Command::Activate if skip => {
                    self.focus_prompt();
                    if was_visible {
                        let f = self.focus.focus().unwrap_or_default();
                        self.activate(f, &mut fx);
                    }
                }
                Command::Activate if !was_visible => self.focus_control(ctl::PLAY),
                _ => {}
            }
            if matches!(cmd, Command::Up | Command::Down | Command::Activate) {
                return (true, fx);
            }
        }

        if !self.focus_active {
            match cmd {
                Command::Left => self.seek_by(-self.opts.seek_step, &mut fx),
                Command::Right => self.seek_by(self.opts.seek_step, &mut fx),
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
            Command::Left if on(LANE_SEEK, 0) => self.seek_by(-self.opts.seek_step, &mut fx),
            Command::Right if on(LANE_SEEK, 0) => self.seek_by(self.opts.seek_step, &mut fx),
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
        self.user_input();
        self.wake();
        if self.still_watching {
            if lane == LANE_PROMPT {
                self.still_focus = col.min(1);
            }
            self.focus.focus_at(LANE_PROMPT, self.still_focus);
            self.focus_active = true;
            return;
        }
        self.focus.focus_at(lane, col);
        self.focus_active = true;
    }

    pub fn hover_panel(&mut self, item: usize) {
        self.user_input();
        self.wake();
        self.panel_focus.focus_at(item, 0);
    }

    pub fn click(&mut self, lane: usize, col: usize) -> Vec<Effect> {
        let mut fx = Vec::new();
        if self.user_input() {
            return fx;
        }
        if self.still_watching {
            if lane == LANE_PROMPT {
                self.still_answer(col.min(1), &mut fx);
            }
            return fx;
        }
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
        if self.user_input() || self.still_watching {
            return fx;
        }
        self.wake();
        if self.panel == Panel::Adjust {
            self.panel_focus.focus_at(item, 0);
            self.step_adjust(item, 1, &mut fx);
        } else {
            self.pick(item, &mut fx);
        }
        fx
    }

    /// The ‹ / › arrows on an adjustments row.
    pub fn step_panel(&mut self, item: usize, dir: i32) -> Vec<Effect> {
        let mut fx = Vec::new();
        if self.user_input() || self.still_watching {
            return fx;
        }
        self.wake();
        if self.panel == Panel::Adjust {
            self.panel_focus.focus_at(item, 0);
            self.step_adjust(item, dir, &mut fx);
        }
        fx
    }

    fn step_adjust(&mut self, row: usize, dir: i32, fx: &mut Vec<Effect>) {
        let night = self.adjust.night;
        let dialogue = self.adjust.dialogue;
        self.adjust.step(row, dir);
        if self.adjust.night != night {
            fx.push(Effect::SetNightMode(self.adjust.night));
            let on = if self.adjust.night { "on" } else { "off" };
            self.flash(format!("Night mode {on}"));
        }
        if self.adjust.dialogue != dialogue {
            fx.push(Effect::SetDialogueBoost(self.adjust.dialogue));
            let on = if self.adjust.dialogue { "on" } else { "off" };
            self.flash(format!("Dialogue boost {on}"));
        }
        if row == adj::SUB_DELAY {
            let d = self.adjust.sub_delay;
            self.flash(if d == 0.0 {
                "Subtitles in sync".to_owned()
            } else {
                format!(
                    "Subtitles {:.1} s {}",
                    d.abs(),
                    if d > 0.0 { "later" } else { "earlier" }
                )
            });
        }
        fx.extend(
            self.adjust
                .props()
                .into_iter()
                .map(|(k, v)| Effect::SetProp(k, v)),
        );
    }

    /// Everything mpv must be told when a file loads, so it matches what the
    /// overlay shows (mpv keeps speed and these properties between files).
    pub fn player_props(&self) -> Vec<Effect> {
        let mut fx = vec![
            Effect::SetSpeed(SPEEDS[self.speed]),
            Effect::SetNightMode(self.adjust.night),
            Effect::SetDialogueBoost(self.adjust.dialogue),
        ];
        fx.extend(
            self.adjust
                .props()
                .into_iter()
                .map(|(k, v)| Effect::SetProp(k, v)),
        );
        fx
    }

    /// Show a short notice over the video (replaces the volume indicator).
    fn flash(&mut self, text: String) {
        self.notice = text;
        self.notice_flash = NOTICE_FLASH;
        self.volume_flash = 0.0;
    }

    fn toggle_pip(&mut self, fx: &mut Vec<Effect>) {
        self.pip = !self.pip;
        if self.pip {
            if self.panel != Panel::None {
                self.close_panel();
            }
            self.stats = false;
            self.focus_active = false;
            // The window leaves fullscreen itself (and goes back after).
            self.fullscreen = false;
        }
        fx.push(Effect::SetPip(self.pip));
    }

    /// Click on the bare video: close a panel, else play / pause.
    pub fn surface_click(&mut self) -> Vec<Effect> {
        let mut fx = Vec::new();
        if self.user_input() || self.still_watching {
            return fx;
        }
        self.wake();
        if self.panel != Panel::None {
            self.close_panel();
        } else {
            self.toggle_pause(&mut fx);
        }
        fx
    }

    pub fn surface_double_click(&mut self) -> Vec<Effect> {
        if self.user_input() || self.still_watching {
            return Vec::new();
        }
        if self.pip {
            let mut fx = Vec::new();
            self.toggle_pip(&mut fx);
            return fx;
        }
        self.fullscreen = !self.fullscreen;
        vec![Effect::SetFullscreen(self.fullscreen)]
    }

    // ---- phone gestures (ui/phone/player.slint) ---------------------------

    /// Phone: a tap on the video shows or hides the controls (an open
    /// panel closes first).
    pub fn tap(&mut self) -> Vec<Effect> {
        if self.user_input() || self.still_watching {
            return Vec::new();
        }
        if self.panel != Panel::None {
            self.close_panel();
            self.wake();
        } else if self.overlay {
            self.hide();
        } else {
            self.wake();
        }
        Vec::new()
    }

    /// Phone: double-tap skip by `secs` (negative = back). The controls stay
    /// as they are; the screen shows its own ripple.
    pub fn tap_seek(&mut self, secs: f64) -> Vec<Effect> {
        if self.user_input() || self.still_watching {
            return Vec::new();
        }
        self.position = (self.position + secs).clamp(0.0, self.duration.max(0.0));
        self.seek_hold = SEEK_HOLD;
        self.refresh_lanes();
        vec![Effect::SeekTo(self.position)]
    }

    /// Phone: pinch out fills the screen (crops), pinch in fits the picture.
    pub fn set_zoom(&mut self, fill: bool) -> Vec<Effect> {
        let want = usize::from(fill);
        if self.adjust.zoom == want {
            return Vec::new();
        }
        self.adjust.zoom = want;
        self.flash(
            if fill {
                "Zoomed to fill"
            } else {
                "Fit to screen"
            }
            .to_owned(),
        );
        self.adjust
            .props()
            .into_iter()
            .map(|(k, v)| Effect::SetProp(k, v))
            .collect()
    }

    /// Android: the playback notification's Play / Pause button.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn toggle_play(&mut self) -> Vec<Effect> {
        let mut fx = Vec::new();
        self.toggle_pause(&mut fx);
        fx
    }

    /// Phone: the panel's close button.
    pub fn dismiss_panel(&mut self) {
        if self.panel != Panel::None {
            self.close_panel();
            self.wake();
        }
    }

    /// The seek bar (mouse): user input.
    pub fn seek_to(&mut self, t: f64) -> Vec<Effect> {
        if self.user_input() || self.still_watching {
            return Vec::new();
        }
        self.seek(t)
    }

    fn seek(&mut self, t: f64) -> Vec<Effect> {
        self.wake();
        self.position = t.clamp(0.0, self.duration.max(0.0));
        self.seek_hold = SEEK_HOLD;
        self.refresh_lanes();
        vec![Effect::SeekTo(self.position)]
    }

    /// Mouse wheel over the video, in logical pixels (positive = up). A
    /// wheel notch is one volume step; touchpad scrolling adds up.
    pub fn wheel(&mut self, delta: f64) -> Vec<Effect> {
        if self.user_input() || self.still_watching {
            return Vec::new();
        }
        const NOTCH: f64 = 30.0;
        const SMOOTH: f64 = 60.0;
        let steps = if delta.abs() >= NOTCH {
            self.wheel_acc = 0.0;
            delta.signum()
        } else {
            self.wheel_acc += delta;
            let n = (self.wheel_acc / SMOOTH).trunc();
            self.wheel_acc -= n * SMOOTH;
            n
        };
        if steps == 0.0 {
            return Vec::new();
        }
        let fx = self.set_volume(self.volume + steps * VOLUME_STEP);
        self.volume_flash = VOLUME_FLASH;
        self.notice_flash = 0.0;
        fx
    }

    pub fn set_volume(&mut self, v: f64) -> Vec<Effect> {
        self.auto_played = 0;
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
        self.user_input();
        self.wake();
        self.scrubbing = on;
    }

    // ---- time --------------------------------------------------------------

    /// Advance by `dt` seconds. `reported` is mpv's state when it has a file;
    /// otherwise a mock clock runs.
    pub fn tick(&mut self, dt: f64, reported: Option<Reported>) -> Vec<Effect> {
        let mut fx = Vec::new();
        self.volume_flash = (self.volume_flash - dt).max(0.0);
        self.notice_flash = (self.notice_flash - dt).max(0.0);
        // Ignore a stale end-of-file right after switching episodes.
        let eof = reported.is_some_and(|r| r.eof) && self.seek_hold <= 0.0 && self.eof_guard <= 0.0;
        if reported.is_some() {
            self.eof_guard -= dt;
        }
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
            None if self.live => self.real = false,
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

        // The mock intro follows the test video's real length.
        if !self.live && self.chapter_marks.is_none() && self.found_segments.is_empty() {
            self.segments = mock_segments(self.duration);
        }

        // TV: a skip button that appears takes focus, so OK presses it.
        let skip = self.skip_intro_visible();
        if TV && skip && !self.skip_shown && self.panel == Panel::None {
            self.wake();
            self.focus_prompt();
        }
        self.skip_shown = skip;

        // Skip automatically when the user asked for that.
        if let Some(p) = self.prompt() {
            let (to, mode, kind) = match p {
                Prompt::SkipIntro { to } => (to, self.opts.skip_intro, SegmentKind::Intro),
                Prompt::SkipRecap { to } => (to, self.opts.skip_recap, SegmentKind::Recap),
                Prompt::NextEpisode { .. } => (0.0, SkipMode::Off, SegmentKind::Credits),
            };
            let start = self.segments.get(kind).map_or(to, |s| s.start);
            if mode == SkipMode::Auto
                && !self.auto_skipped.contains(&start)
                && self.seek_hold <= 0.0
            {
                self.auto_skipped.push(start);
                fx.extend(self.seek(to));
            }
        }

        // Next-episode countdown, then auto-advance.
        if self.next_card_visible() {
            let c = self.next_countdown.get_or_insert(self.opts.countdown);
            if !self.paused {
                *c -= dt * SPEEDS[self.speed];
            }
            let out_of_time = self.opts.autoplay_next && *c <= 0.0;
            if (out_of_time || self.remaining() <= 0.3 || eof) && !self.still_watching {
                self.auto_advance(&mut fx);
            }
        } else {
            self.next_countdown = None;
            // A film (or the last episode) ended: the end-of-episode timer
            // has done its job.
            if self.sleep == Sleep::EndOfEpisode && self.real && (eof || self.remaining() <= 0.3) {
                self.fall_asleep(&mut fx);
            }
        }

        // A trailer that ends goes back to where it was opened.
        if self.trailer && self.real && eof {
            fx.push(Effect::Leave);
        }

        // Sleep timer: counts real time while the video plays.
        if !self.paused
            && let Sleep::After(left) = self.sleep
        {
            let left = left - dt;
            self.sleep = Sleep::After(left);
            if left <= 0.0 {
                self.fall_asleep(&mut fx);
            }
        }
        if self.slept || self.still_watching {
            self.overlay = self.still_watching;
            if self.slept {
                self.focus_active = false;
            }
        }
        self.refresh_lanes();
        fx
    }

    /// The next episode is due to start by itself: unless the sleep timer
    /// says stop, or nobody has touched anything for a while.
    fn auto_advance(&mut self, fx: &mut Vec<Effect>) {
        if self.sleep == Sleep::EndOfEpisode {
            self.fall_asleep(fx);
            return;
        }
        if self.auto_played >= STILL_WATCHING_AFTER {
            if !self.paused {
                self.toggle_pause(fx);
            }
            if self.panel != Panel::None {
                self.close_panel();
            }
            self.still_watching = true;
            self.still_focus = 0;
            self.wake();
            self.refresh_lanes();
            self.focus.focus_at(LANE_PROMPT, 0);
            self.focus_active = true;
            return;
        }
        let count = self.auto_played + 1;
        self.skip_episode(1, fx);
        // skip_episode is also used by the buttons; keep this one counted.
        self.auto_played = count;
    }

    /// Answer "Are you still watching?": 0 continue, 1 stop.
    fn still_answer(&mut self, choice: usize, fx: &mut Vec<Effect>) {
        self.still_watching = false;
        self.auto_played = 0;
        self.focus_active = false;
        self.refresh_lanes();
        if choice == 0 {
            if self.next_episode().is_some() {
                self.skip_episode(1, fx);
            } else if self.paused {
                self.toggle_pause(fx);
            }
        } else {
            fx.push(Effect::Leave);
        }
    }

    /// The sleep timer ran out: pause and dim the screen.
    fn fall_asleep(&mut self, fx: &mut Vec<Effect>) {
        self.sleep = Sleep::Off;
        if !self.paused {
            self.toggle_pause(fx);
        }
        if self.panel != Panel::None {
            self.close_panel();
        }
        self.slept = true;
        self.hide();
    }

    /// Pick a sleep timer choice (index in [`SLEEP_CHOICES`]).
    fn set_sleep(&mut self, item: usize) {
        let Some((label, mins)) = SLEEP_CHOICES.get(item) else {
            return;
        };
        self.sleep = match mins {
            None => Sleep::EndOfEpisode,
            Some(0) => Sleep::Off,
            Some(m) => Sleep::After(f64::from(*m) * 60.0),
        };
        self.flash(match self.sleep {
            Sleep::Off => "Sleep timer off".to_owned(),
            Sleep::EndOfEpisode => "Sleep timer: end of this episode".to_owned(),
            Sleep::After(_) => format!("Sleep timer: {label}"),
        });
    }

    // ---- actions -------------------------------------------------------------

    fn activate(&mut self, f: Focus, fx: &mut Vec<Effect>) {
        match (f.lane, f.col) {
            // Back to the title page's source picker (the in-player list
            // was slow to use).
            (LANE_TOP, 1) => fx.push(Effect::ChangeSource),
            (LANE_TOP, _) => fx.push(Effect::Leave),
            (LANE_PROMPT, col) => {
                if self.still_watching {
                    self.still_answer(col.min(1), fx);
                } else if self.next_card_visible() {
                    if col == 0 {
                        self.skip_episode(1, fx);
                    } else {
                        self.next_dismissed = true;
                        self.refresh_lanes();
                    }
                } else if let Some((to, _)) = self.skip_button() {
                    fx.extend(self.seek_to(to));
                }
            }
            (LANE_SEEK, _) => self.toggle_pause(fx),
            (_, ctl::PREV) => self.skip_episode(-1, fx),
            (_, ctl::BACK10) => self.seek_by(-self.opts.seek_step, fx),
            (_, ctl::PLAY) => self.toggle_pause(fx),
            (_, ctl::FWD10) => self.seek_by(self.opts.seek_step, fx),
            (_, ctl::NEXT) => self.skip_episode(1, fx),
            (_, ctl::MUTE) | (_, ctl::VOLUME) => self.toggle_mute(fx),
            (_, ctl::SUBTITLES) => self.toggle_panel(Panel::Subtitles),
            (_, ctl::AUDIO) => self.toggle_panel(Panel::Audio),
            (_, ctl::SPEED) => self.toggle_panel(Panel::Speed),
            (_, ctl::STATS) => self.stats = !self.stats,
            (_, ctl::ADJUST) => self.toggle_panel(Panel::Adjust),
            (_, ctl::SLEEP) => self.toggle_panel(Panel::Sleep),
            (_, ctl::PIP) => self.toggle_pip(fx),
            (_, ctl::FULLSCREEN) => {
                if self.pip {
                    self.toggle_pip(fx);
                }
                self.fullscreen = !self.fullscreen;
                fx.push(Effect::SetFullscreen(self.fullscreen));
            }
            _ => {}
        }
    }

    fn focus_prompt(&mut self) {
        self.refresh_lanes();
        self.focus.focus_at(LANE_PROMPT, 0);
        self.focus_active = true;
    }

    fn focus_control(&mut self, col: usize) {
        self.focus.focus_at(LANE_CONTROLS, col);
        self.focus_active = true;
    }

    /// Pause if playing (the window was minimised).
    pub fn pause(&mut self) -> Vec<Effect> {
        let mut fx = Vec::new();
        if !self.paused {
            self.toggle_pause(&mut fx);
        }
        fx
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
        self.volume_flash = VOLUME_FLASH;
        self.notice_flash = 0.0;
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
        self.paused = false;
        self.new_video();
        fx.push(Effect::PlayEpisode(next));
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

    /// The open panel's list changed length: keep focus in range.
    fn resize_panel(&mut self) {
        let keep = self.panel_focus.focus().map_or(0, |f| f.lane);
        let n = self.panel_items().len();
        self.panel_focus = FocusModel::new(vec![1; n]);
        if n > 0 {
            self.panel_focus.focus_at(keep.min(n - 1), 0);
        }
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
            Panel::Audio if item < self.audio_tracks.len() => {
                self.audio = item;
                fx.push(Effect::SetAudioTrack(self.audio_tracks[item].id));
            }
            Panel::Subtitles if item < self.subtitle_tracks.len() => {
                self.subtitles = item;
                fx.push(Effect::SetSubtitleTrack(self.subtitle_tracks[item].id));
            }
            Panel::Sources if item < self.sources.len() => {
                if item != self.source {
                    self.source = item;
                    fx.push(Effect::PickSource(item));
                }
            }
            Panel::Speed if item < SPEEDS.len() => {
                self.speed = item;
                fx.push(Effect::SetSpeed(SPEEDS[item]));
            }
            Panel::Sleep if item < SLEEP_CHOICES.len() => self.set_sleep(item),
            _ => return,
        }
        self.close_panel();
    }
}

fn tracks(list: &[Track], selected: usize) -> Vec<(String, String, bool)> {
    list.iter()
        .enumerate()
        .map(|(i, t)| (t.label.clone(), t.detail.clone(), i == selected))
        .collect()
}

/// The mock catalog's intro: from 1 s to 15% of the runtime (at most 90 s).
fn mock_segments(duration: f64) -> SkipSegments {
    if duration <= 10.0 {
        return SkipSegments::default();
    }
    SkipSegments::new(vec![Segment::new(
        SegmentKind::Intro,
        1.0,
        (duration * 0.15).min(90.0),
        SkipSource::Manual,
    )])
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
                number: u32::from(i),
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
        assert_eq!(s.click_panel(3), vec![Effect::SetAudioTrack(Some(4))]);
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
    fn pip_controls_hide_when_the_pointer_leaves() {
        let mut s = Session::new("T".into(), String::new(), Vec::new(), None, 600.0);
        s.activity();
        s.pointer_left();
        assert!(s.overlay, "full window keeps the delay");
        s.command(Command::Pip);
        s.activity();
        assert!(s.overlay);
        s.pointer_left();
        assert!(!s.overlay);
    }

    #[test]
    fn subtitle_nudge_and_night_mode() {
        let mut s = Session::new("T".into(), String::new(), Vec::new(), None, 600.0);
        let (_, fx) = s.command(Command::SubLater);
        assert!(fx.contains(&Effect::SetProp("sub-delay", "0.10".into())));
        assert_eq!(s.notice, "Subtitles 0.1 s later");
        s.command(Command::SubEarlier);
        s.command(Command::SubEarlier);
        assert_eq!(s.adjust.sub_delay, -0.1);
        assert_eq!(s.notice, "Subtitles 0.1 s earlier");

        s.command(Command::Adjust);
        let fx = s.click_panel(adj::NIGHT);
        assert!(fx.contains(&Effect::SetNightMode(true)));
        assert_eq!(s.notice, "Night mode on");
        // Reset all keeps night mode (it is a saved preference).
        s.click_panel(adj::RESET);
        assert!(s.adjust.night);
        assert_eq!(s.adjust.sub_delay, 0.0);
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
        assert_eq!(fx, vec![Effect::PlayEpisode(1)]);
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
        assert_eq!(s.tick(0.1, Some(r)), vec![Effect::PlayEpisode(1)]);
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
        assert_eq!(
            cmd(&mut s, Command::NextEpisode),
            vec![Effect::PlayEpisode(1)]
        );
        assert_eq!(s.episode, Some(1));
        // Raising the volume unmutes.
        assert_eq!(
            s.set_volume(50.0),
            vec![Effect::SetVolume(50.0), Effect::SetMute(false)]
        );
    }

    #[test]
    fn found_segments_merge_with_chapters() {
        let mut s = live();
        s.duration = 1400.0;
        s.set_chapters(&[
            (0.0, Some("Episode".into())),
            (1300.0, Some("Credits".into())),
        ]);
        s.set_found_segments(vec![Segment::new(
            SegmentKind::Intro,
            30.0,
            120.0,
            SkipSource::AniSkip,
        )]);
        assert!(s.segments.intro().is_some());
        assert!(s.segments.credits().is_some());
        s.new_video();
        assert!(s.segments.intro().is_none());
    }

    fn live() -> Session {
        let mut s = Session::new("Show".into(), String::new(), eps(3), Some(0), 0.0);
        s.live = true;
        s.new_video();
        s
    }

    fn at(p: f64) -> Option<Reported> {
        Some(Reported {
            position: p,
            duration: 1500.0,
            paused: false,
            buffered: None,
            eof: false,
        })
    }

    #[test]
    fn live_items_have_no_mock_clock() {
        let mut s = live();
        s.tick(5.0, None);
        assert_eq!((s.position, s.duration, s.real), (0.0, 0.0, false));
        assert!(s.chapters().is_empty());
        assert!(!s.skip_intro_visible());
    }

    #[test]
    fn chapters_drive_skip_buttons() {
        let mut s = live();
        s.tick(0.1, at(5.0));
        s.set_chapters(&[
            (0.0, Some("Previously".into())),
            (40.0, Some("Opening".into())),
            (130.0, Some("Chapter 1".into())),
            (1400.0, Some("End Credits".into())),
        ]);
        assert_eq!(s.chapters(), vec![40.0, 130.0, 1400.0]);
        assert_eq!(s.skip_button(), Some((40.0, "Skip recap")));
        s.tick(0.1, at(60.0));
        assert_eq!(s.skip_button(), Some((130.0, "Skip intro")));
        s.tick(0.1, at(600.0));
        assert_eq!(s.skip_button(), None);
        assert!(!s.next_card_visible());
        s.tick(0.1, at(1410.0));
        assert!(s.next_card_visible(), "credits offer the next episode");
        assert_eq!(s.next_countdown().1.ceil(), NEXT_COUNTDOWN);
    }

    #[test]
    fn auto_skip_seeks_once() {
        let mut s = live();
        s.opts.skip_intro = SkipMode::Auto;
        s.tick(0.1, at(1.0));
        s.set_chapters(&[(0.0, Some("Intro".into())), (90.0, Some("Main".into()))]);
        assert_eq!(s.skip_button(), None, "no button in auto mode");
        assert_eq!(s.tick(0.1, at(3.0)), vec![Effect::SeekTo(90.0)]);
        s.tick(2.0, at(90.0));
        s.tick(0.1, at(10.0)); // user seeks back into the intro
        assert!(s.tick(0.1, at(10.1)).is_empty(), "skipped only once");
    }

    #[test]
    fn countdown_auto_advances() {
        let mut s = live();
        s.opts.countdown = 5.0;
        s.tick(0.1, at(1495.0 - 2.0));
        assert!(s.next_card_visible());
        assert!(s.tick(3.0, at(1493.0)).is_empty());
        assert_eq!(s.tick(3.0, at(1493.0)), vec![Effect::PlayEpisode(1)]);
        assert_eq!(s.episode, Some(1));
        assert_eq!(s.duration, 0.0, "the new video starts fresh");
    }

    #[test]
    fn still_watching_after_three_auto_played_episodes() {
        let mut s = Session::new("Show".into(), String::new(), eps(12), Some(0), 0.0);
        s.live = true;
        s.new_video();
        for n in 1..=3 {
            assert_eq!(s.tick(0.5, at(1499.9)), vec![Effect::PlayEpisode(n)]);
        }
        // The fourth auto-play asks first.
        assert_eq!(s.tick(0.5, at(1499.9)), vec![Effect::SetPaused(true)]);
        assert!(s.still_watching);
        assert!(
            s.tick(0.5, at(1499.9)).is_empty(),
            "no auto-play while asking"
        );
        cmd(&mut s, Command::Right);
        assert_eq!(s.still_focus, 1);
        cmd(&mut s, Command::Left);
        assert_eq!(cmd(&mut s, Command::Activate), vec![Effect::PlayEpisode(4)]);
        assert!(!s.still_watching);
        // Any input resets the count.
        s.tick(0.5, at(1499.9));
        s.tick(0.5, at(1499.9));
        cmd(&mut s, Command::Stats);
        for n in 7..=9 {
            assert_eq!(s.tick(0.5, at(1499.9)), vec![Effect::PlayEpisode(n)]);
        }
        assert!(!s.still_watching);
    }

    #[test]
    fn still_watching_stop_leaves() {
        let mut s = Session::new("Show".into(), String::new(), eps(8), Some(0), 0.0);
        s.live = true;
        s.new_video();
        for _ in 0..4 {
            s.tick(0.5, at(1499.9));
        }
        assert!(s.still_watching);
        assert_eq!(cmd(&mut s, Command::Back), vec![Effect::Leave]);
    }

    #[test]
    fn sleep_timer_pauses_and_dims_until_any_key() {
        let mut s = live();
        s.set_sleep(2); // 15 minutes
        assert!(s.tick(899.0, at(100.0)).is_empty());
        assert_eq!(s.tick(2.0, at(100.0)), vec![Effect::SetPaused(true)]);
        assert!(s.slept && !s.overlay);
        assert_eq!(s.sleep, Sleep::Off);
        assert!(
            cmd(&mut s, Command::Right).is_empty(),
            "first key only wakes"
        );
        assert!(!s.slept && s.paused);
    }

    #[test]
    fn sleep_at_end_of_episode_stops_auto_play() {
        let mut s = live();
        s.set_sleep(1);
        assert_eq!(s.tick(0.5, at(1499.9)), vec![Effect::SetPaused(true)]);
        assert!(s.slept);
        assert_eq!(s.episode, Some(0));
    }

    #[test]
    fn change_source_leaves_for_the_picker() {
        let mut s = live();
        s.set_sources(
            vec![
                ("4K".into(), "Debrid".into()),
                ("1080p".into(), "Torrent".into()),
            ],
            0,
        );
        assert_eq!(s.focus.len(LANE_TOP), 2);
        s.hover(LANE_TOP, 1);
        assert_eq!(cmd(&mut s, Command::Activate), vec![Effect::ChangeSource]);
    }

    #[test]
    fn real_tracks_replace_the_mock_ones() {
        let mut s = live();
        s.set_tracks(
            vec![
                Track::new(Some(1), "English", "5.1"),
                Track::new(Some(2), "Japanese", "Stereo"),
            ],
            1,
            vec![Track::off(), Track::new(Some(3), "English", "")],
            0,
        );
        s.toggle_panel(Panel::Subtitles);
        assert_eq!(s.click_panel(1), vec![Effect::SetSubtitleTrack(Some(3))]);
        s.toggle_panel(Panel::Audio);
        assert!(s.panel_items()[1].2);
        assert_eq!(s.click_panel(0), vec![Effect::SetAudioTrack(Some(1))]);
    }
}
