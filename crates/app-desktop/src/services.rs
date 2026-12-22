//! Shared app services: where files live, settings, signed-in accounts and
//! the library database. Created once at start-up and shared by the
//! workers.

use mp_core::debrid::{DebridProvider, ProviderKind, alldebrid, premiumize, realdebrid, torbox};
use mp_core::library::Library;
use mp_core::settings::account::AccountStore;
use mp_core::settings::secrets::{Account, DebridService, SecretStore, default_store};
use mp_core::settings::{Accounts, AppConfig, Paths, Settings, SettingsStore};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Services {
    pub paths: Paths,
    pub settings: Arc<Mutex<SettingsStore>>,
    pub accounts: Accounts,
    /// The credential store behind `accounts` (also holds the pairing key).
    pub store: Arc<dyn SecretStore>,
    /// Whether sign-ins are kept in the OS credential store (false: memory).
    pub accounts_persistent: bool,
    /// App keys from `app-config.toml` and the environment only; use
    /// [`Services::app_config`] for the keys in effect.
    pub config: AppConfig,
    pub library: Option<Arc<Library>>,
    /// Guest mode (default, everything local) or the cloud sync account.
    pub account: Arc<Mutex<AccountStore>>,
}

/// A profile's library database: the original `library.db` for the main
/// profile, `profiles/<id>/library.db` for the others.
pub fn library_path(paths: &Paths, profile: &str) -> std::path::PathBuf {
    if profile == mp_core::settings::settings::MAIN_PROFILE {
        paths.data_dir.join("library.db")
    } else {
        paths
            .data_dir
            .join("profiles")
            .join(profile)
            .join("library.db")
    }
}

impl Services {
    pub fn open() -> Self {
        let paths = Paths::from_env();
        for d in [&paths.config_dir, &paths.data_dir, &paths.cache_dir] {
            if let Err(e) = std::fs::create_dir_all(d) {
                tracing::warn!("create {}: {e}", d.display());
            }
        }
        let settings = match SettingsStore::open(paths.settings_file()) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!("settings: {e}; using defaults in a temporary file");
                SettingsStore::open(std::env::temp_dir().join("nitebox-settings.json"))
                    .expect("temporary settings file")
            }
        };
        let existing_install = !matches!(
            settings.outcome(),
            mp_core::settings::settings::LoadOutcome::Fresh
        );
        let account = AccountStore::open(paths.account_file(), existing_install);
        let (store, accounts_persistent) = default_store();
        let config = AppConfig::load(&paths.config_dir).unwrap_or_else(|e| {
            tracing::warn!("app config: {e}");
            AppConfig::default()
        });
        let profile = settings.get().profiles.current().id.clone();
        let lib_path = library_path(&paths, &profile);
        if let Some(d) = lib_path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let library = match Library::open(lib_path) {
            Ok(l) => Some(Arc::new(l)),
            Err(e) => {
                tracing::error!("library: {e}");
                None
            }
        };
        Self {
            paths,
            settings: Arc::new(Mutex::new(settings)),
            accounts: Accounts::new(store.clone()),
            store,
            accounts_persistent,
            config,
            library,
            account: Arc::new(Mutex::new(account)),
        }
    }

    /// The profile in use on this device.
    pub fn profile(&self) -> mp_core::settings::settings::Profile {
        self.settings().profiles.current().clone()
    }

    /// Switch to another profile: its own watchlist, progress and history.
    pub fn switch_profile(&self, id: &str) -> Result<(), String> {
        let Some(lib) = &self.library else {
            return Err("The library isn't available".into());
        };
        if !self.settings().profiles.list.iter().any(|p| p.id == id) {
            return Err("That profile no longer exists".into());
        }
        let path = library_path(&self.paths, id);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        lib.switch_to(&path).map_err(|e| e.to_string())?;
        self.update_settings(|s| s.use_profile(id));
        Ok(())
    }

    /// The account state (Guest unless signed in to cloud sync).
    pub fn account(&self) -> mp_core::settings::account::Account {
        self.account
            .lock()
            .map(|a| a.get().clone())
            .unwrap_or_default()
    }

    pub fn settings(&self) -> Settings {
        self.settings
            .lock()
            .map(|s| s.get().clone())
            .unwrap_or_default()
    }

    /// Read the settings file again (another device synced it).
    pub fn reload_settings(&self) {
        match SettingsStore::open(self.paths.settings_file()) {
            Ok(fresh) => {
                if let Ok(mut s) = self.settings.lock() {
                    *s = fresh;
                }
            }
            Err(e) => tracing::warn!("reload settings: {e}"),
        }
    }

    pub fn update_settings(&self, f: impl FnOnce(&mut Settings)) {
        if let Ok(mut s) = self.settings.lock()
            && let Err(e) = s.update(f)
        {
            tracing::error!("save settings: {e}");
        }
    }

    /// The signed-in debrid service, if any (first in the usual order).
    pub fn debrid_service(&self) -> Option<DebridService> {
        DebridService::ALL.into_iter().find(|s| {
            self.accounts
                .is_signed_in(Account::Debrid(*s))
                .unwrap_or(false)
        })
    }

    /// A client for the signed-in debrid service.
    pub fn debrid_provider(&self) -> Option<Arc<dyn DebridProvider>> {
        let service = self.debrid_service()?;
        let token = self
            .accounts
            .token(Account::Debrid(service))
            .ok()
            .flatten()?;
        Some(provider_from_token(kind_of(service), &token))
    }
}

pub fn kind_of(s: DebridService) -> ProviderKind {
    match s {
        DebridService::RealDebrid => ProviderKind::RealDebrid,
        DebridService::AllDebrid => ProviderKind::AllDebrid,
        DebridService::Premiumize => ProviderKind::Premiumize,
        DebridService::TorBox => ProviderKind::TorBox,
    }
}

/// Build a provider from what is stored for it: a bare API key, or for
/// Real-Debrid the JSON credentials of a device sign-in.
pub fn provider_from_token(kind: ProviderKind, token: &str) -> Arc<dyn DebridProvider> {
    match kind {
        ProviderKind::RealDebrid => {
            let creds = serde_json::from_str::<realdebrid::Credentials>(token)
                .unwrap_or_else(|_| realdebrid::Credentials::ApiToken(token.trim().to_owned()));
            Arc::new(realdebrid::RealDebrid::new(creds))
        }
        ProviderKind::AllDebrid => Arc::new(alldebrid::AllDebrid::new(token.trim())),
        ProviderKind::Premiumize => Arc::new(premiumize::Premiumize::new(token.trim())),
        ProviderKind::TorBox => Arc::new(torbox::TorBox::new(token.trim())),
    }
}

impl Services {
    /// The app keys in effect now: `app-config.toml` and the environment,
    /// then keys typed in Settings > API keys (read each time, so a key
    /// saved there works without a restart), then keys built in.
    pub fn app_config(&self) -> AppConfig {
        let mut config = self.config.clone();
        apply_stored_app_keys(&mut config, self.store.as_ref());
        let builtin = |slot: &mut Option<String>, v: Option<&str>| {
            if slot.is_none()
                && let Some(v) = v.map(str::trim).filter(|v| !v.is_empty())
            {
                *slot = Some(v.to_owned());
            }
        };
        // The built-in secret belongs to the built-in id, never to one the
        // user typed.
        if config.trakt.client_id.is_none() {
            config.trakt.client_secret = None;
            builtin(
                &mut config.trakt.client_id,
                option_env!("NITEBOX_TRAKT_CLIENT_ID").or(option_env!("ARDEO_TRAKT_CLIENT_ID")),
            );
            builtin(
                &mut config.trakt.client_secret,
                option_env!("NITEBOX_TRAKT_CLIENT_SECRET")
                    .or(option_env!("ARDEO_TRAKT_CLIENT_SECRET")),
            );
        }
        config
    }

    /// The Discord application id for Rich Presence: Settings > API keys,
    /// `MP_DISCORD_CLIENT_ID`, or the one built in.
    pub fn discord_client_id(&self) -> Option<String> {
        use mp_settings::secrets::APP_DISCORD_CLIENT_ID;
        self.store
            .get(APP_DISCORD_CLIENT_ID)
            .ok()
            .flatten()
            .or_else(|| std::env::var("MP_DISCORD_CLIENT_ID").ok())
            .or_else(|| {
                option_env!("NITEBOX_DISCORD_CLIENT_ID")
                    .or(option_env!("ARDEO_DISCORD_CLIENT_ID"))
                    .map(str::to_owned)
            })
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    }
}

/// Keys typed in Settings > API keys fill what `app-config.toml` and the
/// environment leave empty.
fn apply_stored_app_keys(config: &mut AppConfig, store: &dyn SecretStore) {
    use mp_settings::secrets::{
        APP_OPENSUBTITLES_API_KEY, APP_TRAKT_CLIENT_ID, APP_TRAKT_CLIENT_SECRET,
    };
    let fill = |slot: &mut Option<String>, key: &str| {
        if slot.as_deref().is_none_or(|v| v.trim().is_empty())
            && let Ok(Some(v)) = store.get(key)
            && !v.trim().is_empty()
        {
            *slot = Some(v.trim().to_owned());
        }
    };
    fill(&mut config.trakt.client_id, APP_TRAKT_CLIENT_ID);
    fill(&mut config.trakt.client_secret, APP_TRAKT_CLIENT_SECRET);
    fill(&mut config.opensubtitles.api_key, APP_OPENSUBTITLES_API_KEY);
}
