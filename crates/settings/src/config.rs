//! Developer-supplied API credentials: the Trakt app's client id and
//! secret and the OpenSubtitles API key.
//!
//! These identify the app, not the user, so they come from whoever builds
//! or runs it and are never committed. Sources, first match wins per key:
//!
//! 1. Environment: `MP_TRAKT_CLIENT_ID`, `MP_TRAKT_CLIENT_SECRET`,
//!    `MP_OPENSUBTITLES_API_KEY`.
//! 2. A TOML file: the path in `MP_APP_CONFIG`, else `app-config.toml` in
//!    the config folder (see [`crate::Paths`]). `app-config.example.toml`
//!    at the repository root shows the format; `app-config.toml` is
//!    git-ignored.
//!
//! A missing value turns its feature off (no Trakt sync, no online
//! subtitle search) rather than failing.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const CONFIG_FILE_NAME: &str = "app-config.toml";
pub const ENV_CONFIG_PATH: &str = "MP_APP_CONFIG";
pub const ENV_TRAKT_CLIENT_ID: &str = "MP_TRAKT_CLIENT_ID";
pub const ENV_TRAKT_CLIENT_SECRET: &str = "MP_TRAKT_CLIENT_SECRET";
pub const ENV_OPENSUBTITLES_API_KEY: &str = "MP_OPENSUBTITLES_API_KEY";

#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppConfig {
    pub trakt: TraktApp,
    pub opensubtitles: OpenSubtitlesApp,
}

#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TraktApp {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
}

#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OpenSubtitlesApp {
    pub api_key: Option<String>,
    /// Sent as the User-Agent, which OpenSubtitles requires to name the app.
    pub user_agent: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: {message}")]
    Parse { path: PathBuf, message: String },
}

fn present(v: &Option<String>) -> &'static str {
    if v.is_some() { "set" } else { "missing" }
}

// Never print the values.
impl fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppConfig")
            .field("trakt.client_id", &present(&self.trakt.client_id))
            .field("trakt.client_secret", &present(&self.trakt.client_secret))
            .field(
                "opensubtitles.api_key",
                &present(&self.opensubtitles.api_key),
            )
            .field("opensubtitles.user_agent", &self.opensubtitles.user_agent)
            .finish()
    }
}

impl AppConfig {
    /// Load from the process environment and the default file location.
    pub fn load(config_dir: &Path) -> Result<Self, ConfigError> {
        let file = std::env::var_os(ENV_CONFIG_PATH)
            .map(PathBuf::from)
            .unwrap_or_else(|| config_dir.join(CONFIG_FILE_NAME));
        Self::load_from(Some(&file), |k| std::env::var(k).ok())
    }

    /// Load with an explicit file (missing is fine) and environment lookup.
    pub fn load_from(
        file: Option<&Path>,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, ConfigError> {
        let mut cfg = match file {
            Some(path) => match std::fs::read_to_string(path) {
                Ok(text) => toml::from_str::<AppConfig>(&text).map_err(|e| ConfigError::Parse {
                    path: path.into(),
                    message: e.to_string(),
                })?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => AppConfig::default(),
                Err(source) => {
                    return Err(ConfigError::Read {
                        path: path.into(),
                        source,
                    });
                }
            },
            None => AppConfig::default(),
        };
        let over = |slot: &mut Option<String>, key: &str| {
            if let Some(v) = env(key) {
                *slot = Some(v);
            }
        };
        over(&mut cfg.trakt.client_id, ENV_TRAKT_CLIENT_ID);
        over(&mut cfg.trakt.client_secret, ENV_TRAKT_CLIENT_SECRET);
        over(&mut cfg.opensubtitles.api_key, ENV_OPENSUBTITLES_API_KEY);
        cfg.normalize();
        Ok(cfg)
    }

    /// Blank or placeholder values count as missing.
    fn normalize(&mut self) {
        for v in [
            &mut self.trakt.client_id,
            &mut self.trakt.client_secret,
            &mut self.opensubtitles.api_key,
            &mut self.opensubtitles.user_agent,
        ] {
            if let Some(s) = v {
                let t = s.trim();
                *v = if t.is_empty() || t.starts_with('<') || t.eq_ignore_ascii_case("changeme") {
                    None
                } else {
                    Some(t.to_owned())
                };
            }
        }
    }

    /// The Trakt app's client id, and its secret if it has one (apps made
    /// since October 2026 don't).
    pub fn trakt(&self) -> Option<(&str, Option<&str>)> {
        Some((
            self.trakt.client_id.as_deref()?,
            self.trakt.client_secret.as_deref(),
        ))
    }

    pub fn opensubtitles_api_key(&self) -> Option<&str> {
        self.opensubtitles.api_key.as_deref()
    }

    /// The User-Agent for OpenSubtitles: configured, or `Nitebox v<version>`.
    pub fn opensubtitles_user_agent(&self) -> String {
        self.opensubtitles
            .user_agent
            .clone()
            .unwrap_or_else(|| format!("Nitebox v{}", env!("CARGO_PKG_VERSION")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn file_then_env_override() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        std::fs::write(
            &path,
            "[trakt]\nclient_id = \"file-id\"\nclient_secret = \"file-secret\"\n\n[opensubtitles]\napi_key = \"<your key>\"\n",
        )
        .unwrap();

        let cfg = AppConfig::load_from(Some(&path), env(&[])).unwrap();
        assert_eq!(cfg.trakt(), Some(("file-id", Some("file-secret"))));
        assert_eq!(
            cfg.opensubtitles_api_key(),
            None,
            "placeholder counts as missing"
        );

        let cfg = AppConfig::load_from(
            Some(&path),
            env(&[
                (ENV_TRAKT_CLIENT_ID, "env-id"),
                (ENV_OPENSUBTITLES_API_KEY, " os-key "),
            ]),
        )
        .unwrap();
        assert_eq!(cfg.trakt(), Some(("env-id", Some("file-secret"))));
        assert_eq!(cfg.opensubtitles_api_key(), Some("os-key"));
    }

    #[test]
    fn trakt_needs_only_a_client_id() {
        let cfg = AppConfig::load_from(None, env(&[(ENV_TRAKT_CLIENT_ID, "id")])).unwrap();
        assert_eq!(cfg.trakt(), Some(("id", None)));
        let cfg = AppConfig::load_from(None, env(&[(ENV_TRAKT_CLIENT_SECRET, "s")])).unwrap();
        assert_eq!(cfg.trakt(), None);
    }

    #[test]
    fn missing_file_is_empty_and_bad_file_errors() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig::load_from(Some(&dir.path().join("nope.toml")), env(&[])).unwrap();
        assert_eq!(cfg, AppConfig::default());
        assert!(cfg.trakt().is_none());
        assert!(cfg.opensubtitles_user_agent().starts_with("Nitebox v"));

        let bad = dir.path().join("bad.toml");
        std::fs::write(&bad, "[trakt]\nclient_idd = \"typo\"\n").unwrap();
        assert!(matches!(
            AppConfig::load_from(Some(&bad), env(&[])),
            Err(ConfigError::Parse { .. })
        ));
    }

    #[test]
    fn debug_hides_values() {
        let cfg =
            AppConfig::load_from(None, env(&[(ENV_TRAKT_CLIENT_SECRET, "super-secret")])).unwrap();
        let shown = format!("{cfg:?}");
        assert!(!shown.contains("super-secret"));
        assert!(shown.contains("\"set\""));
    }
}
