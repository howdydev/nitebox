//! Per-user directories.

use std::path::{Path, PathBuf};

/// Folder name used under the OS config, data and cache directories.
pub const APP_DIR: &str = "Nitebox";

/// Folder names used by earlier builds, newest first: `Ardeo`, then
/// `MediaPlayer` for settings, library and caches and `media-player` (local
/// data dir) for the add-on list, thumbnails and response caches.
pub const LEGACY_APP_DIRS: [&str; 3] = ["Ardeo", "MediaPlayer", "media-player"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// Settings and the optional app config file.
    pub config_dir: PathBuf,
    /// Library database, skip-detection cache, torrent state.
    pub data_dir: PathBuf,
    /// Torrent pieces and other disposable files.
    pub cache_dir: PathBuf,
}

impl Paths {
    /// The OS defaults, e.g. `%APPDATA%\Nitebox` and
    /// `%LOCALAPPDATA%\Nitebox` on Windows. `MP_HOME` puts everything
    /// under one folder instead (portable installs, tests).
    pub fn from_env() -> Self {
        if let Some(home) = std::env::var_os("MP_HOME") {
            return Self::under(home);
        }
        let fallback = || std::env::temp_dir().join(APP_DIR);
        Self {
            config_dir: dirs::config_dir()
                .map(|d| d.join(APP_DIR))
                .unwrap_or_else(fallback),
            data_dir: dirs::data_local_dir()
                .map(|d| d.join(APP_DIR))
                .unwrap_or_else(fallback),
            cache_dir: dirs::cache_dir()
                .map(|d| d.join(APP_DIR))
                .unwrap_or_else(fallback),
        }
    }

    /// Everything under one root. Android passes its app files dir here.
    pub fn under(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
        }
    }

    /// Move files from the older folders (Ardeo, MediaPlayer) into the current ones, so
    /// settings, add-ons, library and caches survive the rename. Files that
    /// already exist in the new folder win. Does nothing under `MP_HOME`
    /// or `MP_DATA_DIR`. Call once at startup, before anything is opened.
    pub fn migrate_legacy() {
        if std::env::var_os("MP_HOME").is_some() || std::env::var_os("MP_DATA_DIR").is_some() {
            return;
        }
        for base in [
            dirs::config_dir(),
            dirs::data_local_dir(),
            dirs::cache_dir(),
        ]
        .into_iter()
        .flatten()
        {
            for old in LEGACY_APP_DIRS {
                let from = base.join(old);
                if from.is_dir() {
                    match move_merge(&from, &base.join(APP_DIR)) {
                        Ok(()) => tracing::info!(from = %from.display(), "moved data to {APP_DIR}"),
                        Err(e) => tracing::warn!(from = %from.display(), "moving old data: {e}"),
                    }
                }
            }
        }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    /// Guest mode or the cloud account ([`crate::account`]).
    pub fn account_file(&self) -> PathBuf {
        self.config_dir.join(crate::account::ACCOUNT_FILE_NAME)
    }

    pub fn app_config_file(&self) -> PathBuf {
        self.config_dir.join(crate::config::CONFIG_FILE_NAME)
    }
}

/// Move `from` into `to`, merging folders; entries already in `to` are kept
/// and their old copies left behind. `from` is removed once empty.
pub fn move_merge(from: &Path, to: &Path) -> std::io::Result<()> {
    if !to.exists() {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        return std::fs::rename(from, to);
    }
    if !(from.is_dir() && to.is_dir()) {
        return Ok(());
    }
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        move_merge(&entry.path(), &to.join(entry.file_name()))?;
    }
    let _ = std::fs::remove_dir(from); // fails if something was left behind
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_old_folders_without_overwriting() {
        let root = std::env::temp_dir().join(format!("nitebox-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let old = root.join("media-player");
        let new = root.join("Nitebox");
        std::fs::create_dir_all(old.join("cache")).unwrap();
        std::fs::create_dir_all(new.join("cache")).unwrap();
        std::fs::write(old.join("addons.json"), "old").unwrap();
        std::fs::write(old.join("cache/a"), "old").unwrap();
        std::fs::write(old.join("cache/b"), "old").unwrap();
        std::fs::write(new.join("cache/b"), "new").unwrap();

        move_merge(&old, &new).unwrap();
        assert_eq!(
            std::fs::read_to_string(new.join("addons.json")).unwrap(),
            "old"
        );
        assert_eq!(std::fs::read_to_string(new.join("cache/a")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(new.join("cache/b")).unwrap(), "new");

        // Whole-folder rename when the new one doesn't exist yet.
        let other = root.join("MediaPlayer");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("settings.json"), "{}").unwrap();
        let fresh = root.join("fresh");
        move_merge(&other, &fresh).unwrap();
        assert!(fresh.join("settings.json").exists() && !other.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
