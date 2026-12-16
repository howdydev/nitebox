//! Per-user directories.

use std::path::{Path, PathBuf};

/// Folder name used under the OS config, data and cache directories.
pub const APP_DIR: &str = "MediaPlayer";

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
    /// The OS defaults, e.g. `%APPDATA%\MediaPlayer` and
    /// `%LOCALAPPDATA%\MediaPlayer` on Windows. `MP_HOME` puts everything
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

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    pub fn app_config_file(&self) -> PathBuf {
        self.config_dir.join(crate::config::CONFIG_FILE_NAME)
    }
}
