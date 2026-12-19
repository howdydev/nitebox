//! What gets synced, as flat [`SyncData`], and how it is read from and
//! written back to the app.
//!
//! Keys:
//!
//! - `settings/<path>`: one leaf of [`Settings`], e.g.
//!   `settings/playback/seek_step_secs`. Device-specific settings
//!   ([`LOCAL_ONLY_SETTINGS`]) are never synced.
//! - `addon/<id>`: one installed add-on (URL, manifest, enabled flag);
//!   `addons/order`: the list order, as ids.
//! - `secret/<account>`: a debrid or OpenSubtitles sign-in, only when both
//!   devices agreed to share sign-ins. Trakt is left out on purpose: Trakt
//!   rotates its refresh token, so two devices sharing one would sign each
//!   other out. Each device signs in to Trakt itself.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use mp_addons::{AddonManager, InstalledAddon, OnDuplicate};
use mp_library::{Library, LibraryState, MergeStats};
use mp_settings::secrets::{Account, DebridService, MetadataService};
use mp_settings::{Accounts, Settings, SettingsStore};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::merge::{Changes, SyncData};

pub const SETTINGS_PREFIX: &str = "settings/";
pub const ADDON_PREFIX: &str = "addon/";
pub const ADDON_ORDER_KEY: &str = "addons/order";
pub const SECRET_PREFIX: &str = "secret/";

/// Settings that only make sense on the device they were set on.
pub const LOCAL_ONLY_SETTINGS: &[&str] = &[
    "settings/version",
    "settings/torrent/cache_dir",
    "settings/torrent/max_cache_bytes",
    "settings/playback/pause_on_minimize",
    "settings/integrations/discord_presence",
    "settings/updates/check_on_start",
    "settings/updates/send_crash_reports",
    "settings/updates/send_crash_reports_since",
    "settings/profiles/active",
    // PC and TV want different defaults (off and on).
    "settings/interface/sounds",
    "settings/interface/sound_volume",
];

/// Whether a `settings/...` key stays on this device. The subtitle
/// settings in use belong to the profile in use here; each profile's own
/// copy syncs with the profile list instead.
pub fn is_local_only(key: &str) -> bool {
    LOCAL_ONLY_SETTINGS.contains(&key)
        || key.starts_with("settings/subtitles/")
        || key == "settings/languages/subtitles"
}

/// Sign-ins that can be copied to another device.
pub fn syncable_accounts() -> impl Iterator<Item = Account> {
    DebridService::ALL
        .into_iter()
        .map(Account::Debrid)
        .chain([Account::OpenSubtitles])
        .chain(MetadataService::ALL.into_iter().map(Account::Metadata))
}

/// The groups of data a sync can cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    Settings,
    Addons,
    /// Debrid and OpenSubtitles sign-ins, metadata API keys.
    Credentials,
    /// My List, resume points, watched marks, continue-watching hides
    /// (an `mp_library::LibraryState`, merged as a CRDT, not key by key).
    Library,
}

impl Section {
    pub const ALL: [Section; 4] = [
        Section::Settings,
        Section::Addons,
        Section::Credentials,
        Section::Library,
    ];

    /// The section a key belongs to.
    pub fn of(key: &str) -> Option<Section> {
        if key.starts_with(SETTINGS_PREFIX) {
            Some(Section::Settings)
        } else if key.starts_with(ADDON_PREFIX) || key == ADDON_ORDER_KEY {
            Some(Section::Addons)
        } else if key.starts_with(SECRET_PREFIX) {
            Some(Section::Credentials)
        } else {
            None
        }
    }
}

/// Keep only the keys of `section`.
pub fn section_of(data: &SyncData, section: Section) -> SyncData {
    data.iter()
        .filter(|(k, _)| Section::of(k) == Some(section))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct SourceError(pub String);

impl SourceError {
    pub fn new(e: impl std::fmt::Display) -> Self {
        Self(e.to_string())
    }
}

/// The app's side of a sync: read the current state, write merged changes.
///
/// [`AppSource`] implements it over the real settings file, add-on list and
/// credential store; tests use an in-memory one.
pub trait SyncSource: Send + Sync + 'static {
    /// Current data for `sections`.
    fn export(&self, sections: &[Section]) -> Result<SyncData, SourceError>;
    /// Apply changes (only keys of agreed sections are passed).
    fn apply(&self, changes: &Changes) -> Result<(), SourceError>;
    /// [`mp_settings::settings::CURRENT_VERSION`] of this build: settings
    /// only sync between builds that agree on it.
    fn settings_version(&self) -> u32 {
        mp_settings::settings::CURRENT_VERSION
    }
    /// The library to sync, if this source has one. `me` is this device's
    /// id (see [`mp_library::Library::export_state`]).
    fn library_state(&self, me: &str) -> Result<Option<LibraryState>, SourceError> {
        let _ = me;
        Ok(None)
    }
    /// Join another device's library into ours.
    fn merge_library(&self, remote: &LibraryState, me: &str) -> Result<MergeStats, SourceError> {
        let _ = (remote, me);
        Ok(MergeStats::default())
    }
}

/// Flatten `Settings` into `settings/...` leaves.
pub fn settings_to_data(settings: &Settings) -> SyncData {
    let mut out = SyncData::new();
    if let Ok(v) = serde_json::to_value(settings) {
        flatten("settings", &v, &mut out);
    }
    out.retain(|k, _| !is_local_only(k));
    out
}

fn flatten(prefix: &str, v: &Value, out: &mut SyncData) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                flatten(&format!("{prefix}/{}", escape(k)), child, out);
            }
        }
        leaf => {
            out.insert(prefix.to_owned(), leaf.clone());
        }
    }
}

fn escape(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

fn unescape(segment: &str) -> String {
    segment.replace("~1", "/").replace("~0", "~")
}

/// Apply `settings/...` changes to `settings`. Unknown or invalid values
/// are dropped (the setting keeps its local value).
pub fn apply_settings(settings: &Settings, changes: &Changes) -> Settings {
    let mut doc = serde_json::to_value(settings).unwrap_or(Value::Null);
    for (key, value) in changes {
        let Some(path) = key.strip_prefix(SETTINGS_PREFIX) else {
            continue;
        };
        if is_local_only(key) {
            continue;
        }
        let parts: Vec<String> = path.split('/').map(unescape).collect();
        // A removed leaf means the peer's build no longer has it: leave ours.
        if let Some(v) = value {
            let mut trial = doc.clone();
            set_path(&mut trial, &parts, v.clone());
            if serde_json::from_value::<Settings>(trial.clone()).is_ok() {
                doc = trial;
            } else {
                tracing::warn!(key, "ignoring a synced setting this build can't read");
            }
        }
    }
    let mut out = serde_json::from_value::<Settings>(doc).unwrap_or_else(|_| settings.clone());
    // Another device changed the subtitle settings of the profile in use.
    let theirs = |s: &Settings| {
        s.profiles
            .list
            .iter()
            .find(|p| p.id == s.profiles.active)
            .and_then(|p| p.subtitles.clone())
    };
    if theirs(&out) != theirs(settings) {
        out.load_profile_subtitles();
    }
    out.sanitize();
    out
}

fn set_path(doc: &mut Value, parts: &[String], v: Value) {
    let Some((first, rest)) = parts.split_first() else {
        *doc = v;
        return;
    };
    if !doc.is_object() {
        *doc = Value::Object(Default::default());
    }
    let map = doc.as_object_mut().expect("just made an object");
    let child = map.entry(first.clone()).or_insert(Value::Null);
    set_path(child, rest, v);
}

/// `addon/<id>` and `addons/order` for an add-on list.
pub fn addons_to_data(addons: &[InstalledAddon]) -> SyncData {
    let mut out = SyncData::new();
    for a in addons {
        if let Ok(v) = serde_json::to_value(a) {
            out.insert(format!("{ADDON_PREFIX}{}", a.id()), v);
        }
    }
    let order: Vec<Value> = addons
        .iter()
        .map(|a| Value::String(a.id().to_owned()))
        .collect();
    out.insert(ADDON_ORDER_KEY.into(), Value::Array(order));
    out
}

/// The order to apply: ids from `wanted` that are installed, then any
/// installed ids it missed, in their current order.
pub fn normalize_order(wanted: &[String], installed: &[String]) -> Vec<String> {
    let present: HashSet<&str> = installed.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    let mut out: Vec<String> = wanted
        .iter()
        .filter(|id| present.contains(id.as_str()) && seen.insert(id.as_str()))
        .cloned()
        .collect();
    for id in installed {
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}

/// The real app: settings file, add-on list and credential store.
///
/// Each export and apply opens the files afresh, the way the app itself
/// does, so it never works on a stale copy. After an incoming sync the app
/// should reload what it shows (see [`crate::SyncEvent::Synced`]).
pub struct AppSource {
    settings_file: PathBuf,
    addons_dir: PathBuf,
    accounts: Accounts,
    library: Option<Arc<Library>>,
    http: reqwest::Client,
    lock: Mutex<()>,
}

impl AppSource {
    pub fn new(settings_file: PathBuf, addons_dir: PathBuf, accounts: Accounts) -> Self {
        Self {
            settings_file,
            addons_dir,
            accounts,
            library: None,
            http: reqwest::Client::new(),
            lock: Mutex::new(()),
        }
    }

    /// Also sync the library (My List, progress, watched).
    pub fn with_library(mut self, library: Arc<Library>) -> Self {
        self.library = Some(library);
        self
    }
}

impl SyncSource for AppSource {
    fn library_state(&self, me: &str) -> Result<Option<LibraryState>, SourceError> {
        match &self.library {
            Some(lib) => lib.export_state(me).map(Some).map_err(SourceError::new),
            None => Ok(None),
        }
    }

    fn merge_library(&self, remote: &LibraryState, me: &str) -> Result<MergeStats, SourceError> {
        match &self.library {
            Some(lib) => lib.merge_state(remote, me).map_err(SourceError::new),
            None => Ok(MergeStats::default()),
        }
    }

    fn export(&self, sections: &[Section]) -> Result<SyncData, SourceError> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = SyncData::new();
        if sections.contains(&Section::Settings) {
            let store = SettingsStore::open(&self.settings_file).map_err(SourceError::new)?;
            out.extend(settings_to_data(store.get()));
        }
        if sections.contains(&Section::Addons) {
            let mgr = AddonManager::open(&self.addons_dir, self.http.clone())
                .map_err(SourceError::new)?;
            out.extend(addons_to_data(mgr.addons()));
        }
        if sections.contains(&Section::Credentials) {
            for account in syncable_accounts() {
                if let Some(token) = self.accounts.token(account).map_err(SourceError::new)? {
                    out.insert(
                        format!("{SECRET_PREFIX}{}", account.key()),
                        Value::String(token),
                    );
                }
            }
        }
        Ok(out)
    }

    fn apply(&self, changes: &Changes) -> Result<(), SourceError> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let has = |s: Section| changes.keys().any(|k| Section::of(k) == Some(s));

        if has(Section::Settings) {
            let mut store = SettingsStore::open(&self.settings_file).map_err(SourceError::new)?;
            let next = apply_settings(store.get(), changes);
            store.update(|s| *s = next).map_err(SourceError::new)?;
        }

        if has(Section::Addons) {
            let mut mgr = AddonManager::open(&self.addons_dir, self.http.clone())
                .map_err(SourceError::new)?;
            for (key, value) in changes {
                let Some(id) = key.strip_prefix(ADDON_PREFIX) else {
                    continue;
                };
                match value {
                    None => {
                        if mgr.get(id).is_some() {
                            mgr.uninstall(id).map_err(SourceError::new)?;
                        }
                    }
                    Some(v) => {
                        let Ok(addon) = serde_json::from_value::<InstalledAddon>(v.clone()) else {
                            tracing::warn!(id, "skipping a synced add-on that can't be read");
                            continue;
                        };
                        if addon.id() != id {
                            continue;
                        }
                        let enabled = addon.enabled;
                        if let Err(e) = mgr.install_manifest(
                            &addon.transport_url,
                            addon.manifest,
                            OnDuplicate::Update,
                        ) {
                            tracing::warn!(id, error = %e, "skipping a synced add-on");
                            continue;
                        }
                        mgr.set_enabled(id, enabled).map_err(SourceError::new)?;
                    }
                }
            }
            if let Some(Some(Value::Array(order))) = changes.get(ADDON_ORDER_KEY) {
                let wanted: Vec<String> = order
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect();
                let installed: Vec<String> =
                    mgr.addons().iter().map(|a| a.id().to_owned()).collect();
                let order = normalize_order(&wanted, &installed);
                if order != installed {
                    mgr.reorder(&order).map_err(SourceError::new)?;
                }
            }
        }

        for account in syncable_accounts() {
            match changes.get(&format!("{SECRET_PREFIX}{}", account.key())) {
                Some(Some(Value::String(token))) => self
                    .accounts
                    .set_token(account, token)
                    .map_err(SourceError::new)?,
                Some(None) => self.accounts.sign_out(account).map_err(SourceError::new)?,
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_round_trip_through_leaves() {
        let mut s = Settings::default();
        s.playback.seek_step_secs = 30;
        s.languages.audio = vec!["ja".into(), "en".into()];
        let data = settings_to_data(&s);
        assert_eq!(data["settings/playback/seek_step_secs"], json!(30));
        assert_eq!(data["settings/languages/audio"], json!(["ja", "en"]));
        assert!(!data.contains_key("settings/torrent/cache_dir"));
        assert!(!data.contains_key("settings/version"));

        let changes: Changes = data.into_iter().map(|(k, v)| (k, Some(v))).collect();
        let back = apply_settings(&Settings::default(), &changes);
        assert_eq!(back, s);
    }

    #[test]
    fn local_only_and_invalid_settings_are_ignored() {
        let mut local = Settings::default();
        local.torrent.max_cache_bytes = 50 << 30;
        let changes: Changes = [
            (
                "settings/torrent/max_cache_bytes".to_string(),
                Some(json!(3u64 << 30)),
            ),
            (
                "settings/playback/seek_step_secs".to_string(),
                Some(json!("not a number")),
            ),
            (
                "settings/playback/autoplay_next".to_string(),
                Some(json!(false)),
            ),
            ("settings/future/thing".to_string(), Some(json!(1))),
        ]
        .into_iter()
        .collect();
        let out = apply_settings(&local, &changes);
        assert_eq!(out.torrent.max_cache_bytes, 50 << 30);
        assert_eq!(out.playback.seek_step_secs, local.playback.seek_step_secs);
        assert!(!out.playback.autoplay_next);
    }

    #[test]
    fn order_normalizes() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            normalize_order(&s(&["c", "x", "a", "c"]), &s(&["a", "b", "c"])),
            s(&["c", "a", "b"])
        );
    }

    #[test]
    fn sections_by_key() {
        assert_eq!(Section::of("settings/a"), Some(Section::Settings));
        assert_eq!(Section::of("addon/x"), Some(Section::Addons));
        assert_eq!(Section::of(ADDON_ORDER_KEY), Some(Section::Addons));
        assert_eq!(Section::of("secret/trakt"), Some(Section::Credentials));
        assert_eq!(Section::of("other"), None);
    }
}
