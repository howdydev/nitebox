//! Typed user settings in a versioned JSON file.
//!
//! The file carries a `version`. On load, older files are brought up to
//! [`CURRENT_VERSION`] by the steps in [`MIGRATIONS`], working on raw JSON
//! so a step can rename or reshape fields the current types no longer
//! have. Missing fields take their defaults, so adding a field needs no
//! migration; renaming, moving or changing the meaning of one does.
//!
//! A file written by a newer version of the app is never overwritten in
//! place: it is copied aside first. An unreadable file is moved aside and
//! defaults are used.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The version this build writes.
pub const CURRENT_VERSION: u32 = 2;

/// A migration step: rewrites a version-`n` document into version `n + 1`.
pub type Migration = fn(&mut Value);

/// `MIGRATIONS[n - 1]` turns version `n` into `n + 1`.
pub const MIGRATIONS: &[Migration] = &[v1_to_v2];
const _: () = assert!(MIGRATIONS.len() as u32 + 1 == CURRENT_VERSION);

/// Version 1 kept the torrent cache limit in whole gigabytes
/// (`torrent.max_cache_gb`) and had a single `skip_intro` flag.
fn v1_to_v2(doc: &mut Value) {
    if let Some(t) = doc.get_mut("torrent").and_then(Value::as_object_mut)
        && let Some(gb) = t.remove("max_cache_gb")
    {
        let bytes = gb
            .as_f64()
            .map(|g| (g * GIB as f64) as u64)
            .unwrap_or(DEFAULT_CACHE_BYTES);
        t.insert("max_cache_bytes".into(), bytes.into());
    }
    if let Some(p) = doc.get_mut("playback").and_then(Value::as_object_mut)
        && let Some(flag) = p.remove("skip_intro")
    {
        let mode = if flag.as_bool() == Some(true) {
            "auto"
        } else {
            "ask"
        };
        p.insert("skip_intro".into(), Value::String(mode.into()));
        p.entry("skip_recap").or_insert(Value::String(mode.into()));
    }
}

const GIB: u64 = 1 << 30;
const DEFAULT_CACHE_BYTES: u64 = 10 * GIB;
/// Smallest torrent cache allowed: enough for one high-bitrate film.
pub const MIN_CACHE_BYTES: u64 = 2 * GIB;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    pub playback: Playback,
    pub torrent: Torrent,
    pub subtitles: Subtitles,
    pub languages: Languages,
    pub integrations: Integrations,
    pub updates: Updates,
    /// Who watches: each profile has its own watchlist, progress and
    /// Continue watching.
    pub profiles: Profiles,
}

/// The id of the first profile (its library is the original `library.db`).
pub const MAIN_PROFILE: &str = "main";
/// Most profiles on one install.
pub const MAX_PROFILES: usize = 6;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    /// `main`, or short random letters and digits (also a folder name).
    pub id: String,
    pub name: String,
    /// Only family titles in catalogs and search.
    pub kids: bool,
    /// Avatar picture: an index into the app's built-in icon set, or
    /// `None` for the name's first letter.
    pub icon: Option<u8>,
    /// Avatar colour: an index into the app's colour set, or `None` for one
    /// picked from the profile's place in the list.
    pub color: Option<u8>,
    /// This profile's subtitle settings and languages. The ones in use sit
    /// in [`Settings::subtitles`] and [`Languages::subtitles`]; they are
    /// kept here so each profile has its own (see
    /// [`Settings::use_profile`]). `None` until first saved.
    pub subtitles: Option<ProfileSubtitles>,
    /// This profile's look: colours, card size, corners, motion.
    pub appearance: Appearance,
}

/// How the app looks for one profile (Settings > Appearance).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    // A value from a newer version reads as the default, not an error.
    #[serde(deserialize_with = "or_default")]
    pub theme: ThemePreset,
    #[serde(deserialize_with = "or_default")]
    pub accent: Accent,
    #[serde(deserialize_with = "or_default")]
    pub card_size: CardSize,
    #[serde(deserialize_with = "or_default")]
    pub corners: Corners,
    /// Less movement: no sliding or zooming, short fades.
    pub reduce_motion: bool,
}

fn or_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let v = Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

/// A full set of background, card and text colours. The order is the
/// index the UI uses (ui/theme/tokens.slint `Palette.scheme`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreset {
    #[default]
    Charcoal,
    /// Pure black (OLED screens).
    Black,
    Midnight,
    /// A softer, lighter grey.
    Dim,
}

/// The highlight colour of buttons, focus rings and progress bars. The
/// order is the index the UI uses (`Palette.accent-id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Accent {
    #[default]
    Amber,
    Red,
    Pink,
    Violet,
    Blue,
    Teal,
    Green,
    Gold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CardSize {
    Compact,
    #[default]
    Normal,
    Large,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Corners {
    Square,
    #[default]
    Normal,
    Round,
}

/// One profile's subtitle preferences.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileSubtitles {
    pub settings: Subtitles,
    /// Subtitle languages, most wanted first.
    pub languages: Vec<String>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: MAIN_PROFILE.into(),
            name: "Me".into(),
            kids: false,
            icon: None,
            color: None,
            subtitles: None,
            appearance: Appearance::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profiles {
    /// Always holds the main profile first (synced between devices).
    pub list: Vec<Profile>,
    /// The profile in use on this device (not synced).
    pub active: String,
    /// Ids of deleted profiles, so a sync doesn't bring them back.
    pub removed: Vec<String>,
}

impl Default for Profiles {
    fn default() -> Self {
        Self {
            list: vec![Profile::default()],
            active: MAIN_PROFILE.into(),
            removed: Vec::new(),
        }
    }
}

impl Profiles {
    /// The profile in use (the main one if the active id is gone).
    pub fn current(&self) -> &Profile {
        self.list
            .iter()
            .find(|p| p.id == self.active)
            .or_else(|| self.list.first())
            .expect("profiles always hold the main profile")
    }

    /// The profile in use, to change.
    pub fn current_mut(&mut self) -> &mut Profile {
        let i = self
            .list
            .iter()
            .position(|p| p.id == self.active)
            .unwrap_or(0);
        &mut self.list[i]
    }

    /// Add a profile; returns its id, or `None` when full.
    pub fn add(&mut self, name: &str, kids: bool) -> Option<String> {
        self.add_with(name, kids, None, None)
    }

    /// Add a profile with an avatar; returns its id, or `None` when full.
    pub fn add_with(
        &mut self,
        name: &str,
        kids: bool,
        icon: Option<u8>,
        color: Option<u8>,
    ) -> Option<String> {
        if self.list.len() >= MAX_PROFILES {
            return None;
        }
        let id = loop {
            let id = random_id();
            if !self.list.iter().any(|p| p.id == id) {
                break id;
            }
        };
        self.list.push(Profile {
            id: id.clone(),
            name: clean_name(name, self.list.len() + 1),
            kids,
            icon,
            color,
            subtitles: None,
            appearance: Appearance::default(),
        });
        Some(id)
    }

    /// Remove a profile (never the main one). Its library file stays until
    /// the caller deletes it.
    pub fn remove(&mut self, id: &str) -> bool {
        if id == MAIN_PROFILE {
            return false;
        }
        let before = self.list.len();
        self.list.retain(|p| p.id != id);
        if !self.removed.iter().any(|r| r == id) {
            self.removed.push(id.to_owned());
        }
        if self.active == id {
            self.active = MAIN_PROFILE.into();
        }
        self.list.len() != before
    }

    /// Join two devices' lists: every profile either has, minus deleted
    /// ones. Where both have a profile, `self`'s name and kids setting win.
    pub fn join(&mut self, other: &Profiles) {
        for r in &other.removed {
            if !self.removed.contains(r) {
                self.removed.push(r.clone());
            }
        }
        for p in &other.list {
            if !self.list.iter().any(|q| q.id == p.id) {
                self.list.push(p.clone());
            }
        }
        self.removed.retain(|r| r != MAIN_PROFILE);
        let removed = self.removed.clone();
        self.list.retain(|p| !removed.contains(&p.id));
        self.fix();
    }

    fn fix(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.list
            .retain(|p| valid_id(&p.id) && seen.insert(p.id.clone()));
        self.removed.retain(|r| valid_id(r) && r != MAIN_PROFILE);
        self.removed.truncate(200);
        let main = match self.list.iter().position(|p| p.id == MAIN_PROFILE) {
            Some(i) => self.list.remove(i),
            None => Profile::default(),
        };
        self.list.insert(0, main);
        self.list.truncate(MAX_PROFILES);
        for (i, p) in self.list.iter_mut().enumerate() {
            p.name = clean_name(&p.name, i + 1);
        }
        if !self.list.iter().any(|p| p.id == self.active) {
            self.active = MAIN_PROFILE.into();
        }
    }
}

fn valid_id(id: &str) -> bool {
    id == MAIN_PROFILE
        || (!id.is_empty() && id.len() <= 16 && id.chars().all(|c| c.is_ascii_alphanumeric()))
}

fn clean_name(name: &str, n: usize) -> String {
    let name: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(24)
        .collect();
    if name.is_empty() {
        format!("Profile {n}")
    } else {
        name
    }
}

/// 8 lowercase letters and digits, from the clock and a counter (good
/// enough to tell a handful of profiles apart).
fn random_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(N.fetch_add(1, Ordering::Relaxed));
    let mut v = h.finish();
    let chars = b"abcdefghijklmnopqrstuvwxyz0123456789";
    (0..8)
        .map(|_| {
            let c = chars[(v % 36) as usize] as char;
            v /= 36;
            c
        })
        .collect()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            playback: Playback::default(),
            torrent: Torrent::default(),
            subtitles: Subtitles::default(),
            languages: Languages::default(),
            integrations: Integrations::default(),
            updates: Updates::default(),
            profiles: Profiles::default(),
        }
    }
}

/// What to do when a skippable segment starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkipMode {
    /// Show a "Skip" button.
    #[default]
    Ask,
    /// Skip without asking.
    Auto,
    /// Neither.
    Off,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Playback {
    pub skip_intro: SkipMode,
    pub skip_recap: SkipMode,
    /// Offer the next episode when the credits start.
    pub next_episode_prompt: bool,
    /// Play the next episode by itself when the countdown ends.
    pub autoplay_next: bool,
    pub autoplay_countdown_secs: u32,
    /// Look up skip times on AniSkip for anime.
    pub use_aniskip: bool,
    /// Detect intros by comparing episodes' audio (uses CPU once per
    /// episode, results cached).
    pub detect_intros_locally: bool,
    /// Seek step for the left/right keys, seconds.
    pub seek_step_secs: u32,
    /// Pause when the window is minimised.
    pub pause_on_minimize: bool,
    /// Android: the playback engine (the desktop always uses mpv).
    pub android_player: AndroidPlayer,
    /// Night mode: even out loud and quiet sounds (dynamic range compression).
    pub night_mode: bool,
    /// Dialogue boost: lift voices over music and effects.
    pub dialogue_boost: bool,
    /// A notice when a new episode of a followed show is out.
    pub new_episode_reminders: bool,
    /// Phones: keep playing (sound) with the screen off or another app in
    /// front, with a Play / Pause notification.
    pub background_audio: bool,
}

/// Android's playback engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AndroidPlayer {
    /// Media3 ExoPlayer: the TV's own hardware decoders, straight to the
    /// screen.
    #[default]
    Exo,
    /// libmpv, as on the desktop.
    Mpv,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            skip_intro: SkipMode::Ask,
            skip_recap: SkipMode::Ask,
            next_episode_prompt: true,
            autoplay_next: true,
            autoplay_countdown_secs: 10,
            use_aniskip: true,
            detect_intros_locally: true,
            seek_step_secs: 10,
            pause_on_minimize: true,
            android_player: AndroidPlayer::Exo,
            night_mode: false,
            dialogue_boost: false,
            new_episode_reminders: true,
            background_audio: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Torrent {
    /// The built-in torrent engine's off switch.
    pub enabled: bool,
    pub max_cache_bytes: u64,
    /// `None` uses the default cache folder.
    pub cache_dir: Option<PathBuf>,
    /// Delete a torrent's pieces once it is no longer being played,
    /// instead of keeping them until the cache is full.
    pub clear_on_exit: bool,
}

impl Default for Torrent {
    fn default() -> Self {
        Self {
            enabled: true,
            max_cache_bytes: DEFAULT_CACHE_BYTES,
            cache_dir: None,
            clear_on_exit: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Subtitles {
    /// Turn subtitles on automatically when one in a preferred language exists.
    pub auto_enable: bool,
    /// Also search OpenSubtitles when the stream has none in a preferred language.
    pub search_online: bool,
    pub style: SubtitleStyle,
}

impl Default for Subtitles {
    fn default() -> Self {
        Self {
            auto_enable: false,
            search_online: true,
            style: SubtitleStyle::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubtitleBorder {
    #[default]
    Outline,
    /// An opaque box behind the text.
    Box,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtitleStyle {
    /// mpv `sub-font-size` (at 720p scale).
    pub font_size: u32,
    pub font: Option<String>,
    /// `#RRGGBB` or `#RRGGBBAA`.
    pub color: String,
    pub border: SubtitleBorder,
    /// Outline, or box colour with [`SubtitleBorder::Box`]: mpv colour,
    /// `#RRGGBB` or `#AARRGGBB` (alpha first).
    pub border_color: String,
    pub border_size: f32,
    /// Lift from the bottom edge, mpv `sub-margin-y`.
    pub margin_y: u32,
    /// Restyle ASS subtitles too (mpv `sub-ass-override=force`).
    pub override_ass: bool,
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        Self {
            font_size: 46,
            font: None,
            color: "#FFFFFF".into(),
            border: SubtitleBorder::Outline,
            border_color: "#000000".into(),
            border_size: 2.5,
            margin_y: 34,
            override_ass: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Languages {
    /// Interface language, BCP 47 (`en`, `pt-BR`); `None` follows the OS.
    pub ui: Option<String>,
    /// Audio track preference, ISO 639 codes, most wanted first.
    pub audio: Vec<String>,
    /// Subtitle preference, most wanted first.
    pub subtitles: Vec<String>,
}

impl Default for Languages {
    fn default() -> Self {
        Self {
            ui: None,
            audio: vec!["en".into()],
            subtitles: vec!["en".into()],
        }
    }
}

/// Other apps the player talks to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Integrations {
    /// Show what is playing in Discord (Rich Presence). Off by default.
    pub discord_presence: bool,
}

/// App updates (GitHub Releases).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Updates {
    /// Look for a newer release when the app starts. Only asks GitHub
    /// for the latest release; nothing about the user is sent.
    pub check_on_start: bool,
    /// Send crash reports to Sentry (only in builds with a Sentry key).
    /// Off by default; the user turns it on.
    pub send_crash_reports: bool,
    /// When sending was turned on (unix seconds): only crashes after it
    /// are sent, never older reports.
    pub send_crash_reports_since: u64,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            check_on_start: true,
            send_crash_reports: false,
            send_crash_reports_since: 0,
        }
    }
}

impl Settings {
    /// Use another profile on this device: the subtitle settings in use are
    /// kept with the old profile and the new one's are put in place (a
    /// profile without its own yet starts from the current ones).
    pub fn use_profile(&mut self, id: &str) {
        if id == self.profiles.active || !self.profiles.list.iter().any(|p| p.id == id) {
            return;
        }
        self.store_profile_subtitles();
        self.profiles.active = id.to_owned();
        self.load_profile_subtitles();
    }

    /// Remove a profile (never the main one); the main profile's subtitle
    /// settings come back if it was in use.
    pub fn remove_profile(&mut self, id: &str) -> bool {
        let was_active = self.profiles.active == id;
        let removed = self.profiles.remove(id);
        if was_active && removed {
            self.load_profile_subtitles();
        }
        removed
    }

    /// Put the profile in use's own subtitle settings in place, if it has
    /// some (another device may have changed them).
    pub fn load_profile_subtitles(&mut self) {
        let active = self.profiles.active.clone();
        let saved = self
            .profiles
            .list
            .iter()
            .find(|p| p.id == active)
            .and_then(|p| p.subtitles.clone());
        if let Some(s) = saved {
            self.subtitles = s.settings;
            if !s.languages.is_empty() {
                self.languages.subtitles = s.languages;
            }
        }
    }

    /// Keep the subtitle settings in use with the profile in use.
    fn store_profile_subtitles(&mut self) {
        let active = self.profiles.active.clone();
        let current = ProfileSubtitles {
            settings: self.subtitles.clone(),
            languages: self.languages.subtitles.clone(),
        };
        if let Some(p) = self.profiles.list.iter_mut().find(|p| p.id == active) {
            p.subtitles = Some(current);
        }
    }

    /// Pull out-of-range values back into range.
    pub fn sanitize(&mut self) {
        self.version = CURRENT_VERSION;
        let active = self.profiles.active.clone();
        self.profiles.fix();
        // The profile in use went away (deleted on another device).
        if self.profiles.active != active {
            self.load_profile_subtitles();
        }
        let p = &mut self.playback;
        p.autoplay_countdown_secs = p.autoplay_countdown_secs.clamp(3, 60);
        p.seek_step_secs = p.seek_step_secs.clamp(1, 120);
        self.torrent.max_cache_bytes = self.torrent.max_cache_bytes.max(MIN_CACHE_BYTES);
        let s = &mut self.subtitles.style;
        s.font_size = s.font_size.clamp(16, 120);
        s.border_size = if s.border_size.is_finite() {
            s.border_size.clamp(0.0, 10.0)
        } else {
            2.5
        };
        s.margin_y = s.margin_y.min(300);
        if !is_hex_color(&s.color) {
            s.color = "#FFFFFF".into();
        }
        if !is_hex_color(&s.border_color) {
            s.border_color = "#000000".into();
        }
        for list in [&mut self.languages.audio, &mut self.languages.subtitles] {
            for l in list.iter_mut() {
                *l = l.trim().to_ascii_lowercase();
            }
            list.retain(|l| !l.is_empty());
            let mut seen = std::collections::HashSet::new();
            list.retain(|l| seen.insert(l.clone()));
        }
        self.store_profile_subtitles();
    }
}

fn is_hex_color(s: &str) -> bool {
    s.strip_prefix('#')
        .is_some_and(|h| matches!(h.len(), 6 | 8) && h.chars().all(|c| c.is_ascii_hexdigit()))
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("settings file: {0}")]
    Io(#[from] io::Error),
    #[error("settings could not be encoded: {0}")]
    Encode(#[from] serde_json::Error),
}

/// Bring a document up to `migrations.len() + 1`. Returns the version it
/// had. Documents without a `version` are version 1.
pub fn migrate(doc: &mut Value, migrations: &[Migration]) -> u32 {
    let from = doc
        .get("version")
        .and_then(Value::as_u64)
        .map(|v| v as u32)
        .unwrap_or(1)
        .max(1);
    let target = migrations.len() as u32 + 1;
    for v in from..target {
        migrations[(v - 1) as usize](doc);
        if let Some(o) = doc.as_object_mut() {
            o.insert("version".into(), (v + 1).into());
        }
    }
    from
}

/// How the last load went, for logging or telling the user.
#[derive(Debug, Clone, PartialEq)]
pub enum LoadOutcome {
    /// No file yet: defaults.
    Fresh,
    Loaded,
    /// Migrated from this version.
    Migrated(u32),
    /// Written by a newer app (this version); a copy was kept at the path.
    Newer(u32, PathBuf),
    /// Unreadable; moved to the path, defaults used.
    Corrupt(PathBuf),
}

/// Settings loaded from, and saved to, one file.
#[derive(Debug)]
pub struct SettingsStore {
    path: PathBuf,
    settings: Settings,
    outcome: LoadOutcome,
}

impl SettingsStore {
    /// Load `path`, migrating, repairing or defaulting as needed. Only
    /// fails when the file exists but cannot be read or moved aside.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, SettingsError> {
        let path = path.into();
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Self {
                    path,
                    settings: Settings::default(),
                    outcome: LoadOutcome::Fresh,
                });
            }
            Err(e) => return Err(e.into()),
        };
        let parsed = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .filter(Value::is_object);
        let Some(mut doc) = parsed else {
            let aside = side_path(&path, "corrupt");
            std::fs::rename(&path, &aside)?;
            tracing::warn!(path = %aside.display(), "settings unreadable; moved aside, using defaults");
            return Ok(Self {
                path,
                settings: Settings::default(),
                outcome: LoadOutcome::Corrupt(aside),
            });
        };

        let found = doc.get("version").and_then(Value::as_u64).unwrap_or(1) as u32;
        let outcome = if found > CURRENT_VERSION {
            let aside = side_path(&path, &format!("v{found}"));
            std::fs::copy(&path, &aside)?;
            tracing::warn!(found, "settings from a newer app version; kept a copy");
            LoadOutcome::Newer(found, aside)
        } else {
            match migrate(&mut doc, MIGRATIONS) {
                v if v < CURRENT_VERSION => LoadOutcome::Migrated(v),
                _ => LoadOutcome::Loaded,
            }
        };
        // Field by field, so one bad value doesn't lose the rest.
        let mut settings = from_value_lenient(doc);
        settings.sanitize();
        let store = Self {
            path,
            settings,
            outcome,
        };
        if matches!(store.outcome, LoadOutcome::Migrated(_)) {
            store.save()?;
        }
        Ok(store)
    }

    pub fn get(&self) -> &Settings {
        &self.settings
    }

    pub fn outcome(&self) -> &LoadOutcome {
        &self.outcome
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Change settings and save them.
    pub fn update(&mut self, f: impl FnOnce(&mut Settings)) -> Result<(), SettingsError> {
        let mut next = self.settings.clone();
        f(&mut next);
        next.sanitize();
        if next != self.settings {
            self.settings = next;
            self.save()?;
        }
        Ok(())
    }

    /// Back to defaults, saved.
    pub fn reset(&mut self) -> Result<(), SettingsError> {
        self.settings = Settings::default();
        self.save()
    }

    fn save(&self) -> Result<(), SettingsError> {
        let json = serde_json::to_vec_pretty(&self.settings)?;
        write_atomic(&self.path, &json)?;
        Ok(())
    }
}

/// Deserialize section by section, so a malformed section falls back to
/// its defaults without taking the others with it.
fn from_value_lenient(doc: Value) -> Settings {
    if let Ok(s) = serde_json::from_value::<Settings>(doc.clone()) {
        return s;
    }
    fn section<T: serde::de::DeserializeOwned + Default>(doc: &Value, key: &str) -> T {
        doc.get(key)
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default()
    }
    tracing::warn!("some settings were invalid and were reset");
    Settings {
        version: CURRENT_VERSION,
        playback: section(&doc, "playback"),
        torrent: section(&doc, "torrent"),
        subtitles: section(&doc, "subtitles"),
        languages: section(&doc, "languages"),
        integrations: section(&doc, "integrations"),
        updates: section(&doc, "updates"),
        profiles: section(&doc, "profiles"),
    }
}

fn side_path(path: &Path, tag: &str) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "settings.json".into());
    path.with_file_name(format!("{name}.{tag}.bak"))
}

/// Write to a temporary file next to `path`, then rename over it.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hex_colors() {
        assert!(is_hex_color("#a0B1c2"));
        assert!(is_hex_color("#a0B1c2FF"));
        assert!(!is_hex_color("a0b1c2"));
        assert!(!is_hex_color("#xyzxyz"));
    }

    #[test]
    fn migrate_runs_each_step_once() {
        fn add_one(d: &mut Value) {
            let n = d["n"].as_u64().unwrap_or(0);
            d["n"] = (n + 1).into();
        }
        let steps: &[Migration] = &[add_one, add_one, add_one];
        let mut doc = json!({ "version": 2, "n": 0 });
        assert_eq!(migrate(&mut doc, steps), 2);
        assert_eq!(doc, json!({ "version": 4, "n": 2 }));
        let mut unversioned = json!({});
        assert_eq!(migrate(&mut unversioned, steps), 1);
        assert_eq!(unversioned["n"], 3);
    }

    #[test]
    fn subtitles_follow_the_profile() {
        let mut s = Settings::default();
        let kid = s.profiles.add("Kid", true).unwrap();
        s.subtitles.style.font_size = 60;
        s.languages.subtitles = vec!["fr".into()];
        s.sanitize();
        s.use_profile(&kid);
        // A new profile starts from the current settings.
        assert_eq!(s.subtitles.style.font_size, 60);
        s.subtitles.style.font_size = 30;
        s.languages.subtitles = vec!["es".into()];
        s.sanitize();
        s.use_profile(MAIN_PROFILE);
        assert_eq!(s.subtitles.style.font_size, 60);
        assert_eq!(s.languages.subtitles, vec!["fr".to_owned()]);
        s.use_profile(&kid);
        assert_eq!(s.subtitles.style.font_size, 30);
        assert!(s.remove_profile(&kid));
        assert_eq!(s.subtitles.style.font_size, 60);
    }

    #[test]
    fn appearance_tolerates_old_and_new_files() {
        // No appearance yet (older file): defaults.
        let p: Profile = serde_json::from_str(r#"{"id":"main","name":"Me"}"#).unwrap();
        assert_eq!(p.appearance, Appearance::default());
        // A value from a newer version falls back instead of failing.
        let p: Profile = serde_json::from_str(
            r#"{"id":"main","appearance":{"theme":"sunset","accent":"blue","corners":"round"}}"#,
        )
        .unwrap();
        assert_eq!(p.appearance.theme, ThemePreset::Charcoal);
        assert_eq!(p.appearance.accent, Accent::Blue);
        assert_eq!(p.appearance.corners, Corners::Round);
    }

    #[test]
    fn profiles_keep_main_first() {
        let mut p = Profiles::default();
        let kid = p.add("  Sam ", true).unwrap();
        assert_eq!(p.list[1].name, "Sam");
        assert!(p.list[1].kids);
        p.active = kid.clone();
        assert_eq!(p.current().name, "Sam");
        assert!(!p.remove(MAIN_PROFILE));
        assert!(p.remove(&kid));
        assert_eq!(p.current().id, MAIN_PROFILE);
        for i in 0..10 {
            p.add(&format!("P{i}"), false);
        }
        assert_eq!(p.list.len(), MAX_PROFILES);

        // Joining keeps both sides' profiles but not deleted ones.
        let mut a = Profiles::default();
        let x = a.add("X", false).unwrap();
        let mut b = Profiles::default();
        let y = b.add("Y", true).unwrap();
        let mut a2 = a.clone();
        a2.join(&b);
        assert_eq!(a2.list.len(), 3);
        b.join(&a);
        b.remove(&x);
        a2.join(&b);
        assert!(a2.list.iter().all(|p| p.id != x));
        assert!(a2.list.iter().any(|p| p.id == y));

        let mut s = Settings::default();
        s.profiles.list = vec![Profile {
            id: "bad id!".into(),
            name: String::new(),
            ..Profile::default()
        }];
        s.profiles.active = "gone".into();
        s.sanitize();
        assert_eq!(s.profiles.list.len(), 1);
        assert_eq!(s.profiles.current().id, MAIN_PROFILE);
    }

    #[test]
    fn sanitize_fixes_bad_values() {
        let mut s = Settings::default();
        s.torrent.max_cache_bytes = 1;
        s.subtitles.style.font_size = 1000;
        s.subtitles.style.color = "red".into();
        s.subtitles.style.border_size = f32::NAN;
        s.languages.subtitles = vec![" EN".into(), "en".into(), "".into(), "pt-br".into()];
        s.sanitize();
        assert_eq!(s.torrent.max_cache_bytes, MIN_CACHE_BYTES);
        assert_eq!(s.subtitles.style.font_size, 120);
        assert_eq!(s.subtitles.style.color, "#FFFFFF");
        assert_eq!(s.subtitles.style.border_color, "#000000");
        assert_eq!(s.subtitles.style.border_size, 2.5);
        assert_eq!(s.languages.subtitles, ["en", "pt-br"]);
    }
}
