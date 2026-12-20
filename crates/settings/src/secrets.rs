//! Account tokens in the OS credential store.
//!
//! [`SecretStore`] is the seam: [`KeyringStore`] uses any `keyring-core`
//! store (via [`KeyringStore::os`]: Windows Credential Manager, or on
//! Android SharedPreferences encrypted with a Keystore key), and
//! [`MemoryStore`] is for tests and for running with no credential store
//! at all. [`Accounts`] puts typed accounts on top.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Prefix of every entry, so the app's entries group together in
/// Credential Manager ("Nitebox/trakt").
pub const SERVICE: &str = "Nitebox";

/// Prefixes used by earlier builds, newest first. Entries found only there
/// are moved to [`SERVICE`] the first time they are read.
pub const LEGACY_SERVICES: [&str; 2] = ["Ardeo", "MediaPlayer"];

/// Windows limits a credential blob to 2560 bytes; stay under it everywhere
/// so behaviour doesn't differ by platform.
pub const MAX_SECRET_BYTES: usize = 2560;

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    /// The store is locked, missing or refused access.
    #[error("credential store unavailable: {0}")]
    Unavailable(String),
    #[error("secret too large ({0} bytes, max {MAX_SECRET_BYTES})")]
    TooLarge(usize),
    #[error("stored secret is not valid: {0}")]
    Corrupt(String),
    #[error("credential store error: {0}")]
    Backend(String),
}

/// A place to keep small secrets by name.
pub trait SecretStore: Send + Sync {
    /// `None` when nothing is stored under `key`.
    fn get(&self, key: &str) -> Result<Option<String>, SecretError>;
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError>;
    /// Removing a missing key is not an error.
    fn delete(&self, key: &str) -> Result<(), SecretError>;
}

/// Secrets in memory only, gone when the app exits.
#[derive(Debug, Default, Clone)]
pub struct MemoryStore {
    map: Arc<Mutex<HashMap<String, String>>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
        Ok(self
            .map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned())
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError> {
        check_size(secret)?;
        self.map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.into(), secret.into());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), SecretError> {
        self.map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        Ok(())
    }
}

fn check_size(secret: &str) -> Result<(), SecretError> {
    if secret.len() > MAX_SECRET_BYTES {
        Err(SecretError::TooLarge(secret.len()))
    } else {
        Ok(())
    }
}

/// Secrets in a `keyring-core` credential store.
pub struct KeyringStore {
    store: Arc<keyring_core::CredentialStore>,
    service: String,
    legacy: Vec<String>,
}

impl std::fmt::Debug for KeyringStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyringStore")
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

impl KeyringStore {
    pub fn new(store: Arc<keyring_core::CredentialStore>, service: impl Into<String>) -> Self {
        Self {
            store,
            service: service.into(),
            legacy: Vec::new(),
        }
    }

    /// Also look under an older service prefix: a secret found only there
    /// is copied to the current prefix and the old entry removed.
    pub fn with_legacy(mut self, service: impl Into<String>) -> Self {
        self.legacy.push(service.into());
        self
    }

    /// The operating system's store: Windows Credential Manager.
    #[cfg(windows)]
    pub fn os() -> Result<Self, SecretError> {
        let store = windows_native_keyring_store::Store::new().map_err(map_err)?;
        Ok(LEGACY_SERVICES
            .iter()
            .fold(Self::new(store, SERVICE), |s, l| s.with_legacy(*l)))
    }

    /// Android: SharedPreferences encrypted with a Keystore key. Needs
    /// ndk-context, which the NativeActivity glue (android-activity) sets up.
    #[cfg(target_os = "android")]
    pub fn os() -> Result<Self, SecretError> {
        let store = android_native_keyring_store::Store::new().map_err(map_err)?;
        Ok(LEGACY_SERVICES
            .iter()
            .fold(Self::new(store, SERVICE), |s, l| s.with_legacy(*l)))
    }

    /// Linux: the freedesktop Secret Service (GNOME Keyring, KWallet,
    /// KeePassXC). Without one running, sign-ins last only for the session.
    #[cfg(target_os = "linux")]
    pub fn os() -> Result<Self, SecretError> {
        let store = zbus_secret_service_keyring_store::Store::new().map_err(map_err)?;
        Ok(LEGACY_SERVICES
            .iter()
            .fold(Self::new(store, SERVICE), |s, l| s.with_legacy(*l)))
    }

    /// macOS: the user's login Keychain.
    #[cfg(target_os = "macos")]
    pub fn os() -> Result<Self, SecretError> {
        let store = apple_native_keyring_store::keychain::Store::new().map_err(map_err)?;
        Ok(LEGACY_SERVICES
            .iter()
            .fold(Self::new(store, SERVICE), |s, l| s.with_legacy(*l)))
    }

    /// No OS store is wired up on this platform yet.
    #[cfg(not(any(
        windows,
        target_os = "android",
        target_os = "linux",
        target_os = "macos"
    )))]
    pub fn os() -> Result<Self, SecretError> {
        Err(SecretError::Unavailable(
            "no credential store for this platform".into(),
        ))
    }

    fn entry(&self, key: &str) -> Result<keyring_core::Entry, SecretError> {
        Self::entry_in(&self.store, &self.service, key)
    }

    fn entry_in(
        store: &Arc<keyring_core::CredentialStore>,
        service: &str,
        key: &str,
    ) -> Result<keyring_core::Entry, SecretError> {
        keyring_core::Entry::new_in_store(store, &format!("{service}/{key}"), key).map_err(map_err)
    }

    /// A secret stored only under the legacy prefix, moved to the current one.
    fn migrate(&self, key: &str) -> Result<Option<String>, SecretError> {
        for legacy in &self.legacy {
            let old = Self::entry_in(&self.store, legacy, key)?;
            let secret = match old.get_password() {
                Ok(s) => s,
                Err(keyring_core::Error::NoEntry) => continue,
                Err(e) => return Err(map_err(e)),
            };
            // Best effort: if the copy fails the old entry is still read next time.
            if self.entry(key)?.set_password(&secret).is_ok() {
                let _ = old.delete_credential();
            }
            return Ok(Some(secret));
        }
        Ok(None)
    }
}

fn map_err(e: keyring_core::Error) -> SecretError {
    use keyring_core::Error as E;
    match e {
        E::NoStorageAccess(p) => SecretError::Unavailable(p.to_string()),
        E::TooLong(_, max) => SecretError::TooLarge(max as usize + 1),
        E::BadEncoding(_) => SecretError::Corrupt("not UTF-8".into()),
        other => SecretError::Backend(other.to_string()),
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
        match self.entry(key)?.get_password() {
            Ok(s) => Ok(Some(s)),
            Err(keyring_core::Error::NoEntry) => self.migrate(key),
            Err(e) => Err(map_err(e)),
        }
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError> {
        check_size(secret)?;
        self.entry(key)?.set_password(secret).map_err(map_err)
    }
    fn delete(&self, key: &str) -> Result<(), SecretError> {
        for legacy in &self.legacy {
            let _ = Self::entry_in(&self.store, legacy, key)?.delete_credential();
        }
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(map_err(e)),
        }
    }
}

/// The OS store if it works, else memory (sign-ins then last only until
/// exit). The flag says which one you got.
pub fn default_store() -> (Arc<dyn SecretStore>, bool) {
    match KeyringStore::os() {
        Ok(s) => (Arc::new(s), true),
        Err(e) => {
            tracing::warn!(error = %e, "no OS credential store; sign-ins won't be remembered");
            (Arc::new(MemoryStore::new()), false)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DebridService {
    RealDebrid,
    AllDebrid,
    Premiumize,
    TorBox,
}

impl DebridService {
    pub const ALL: [Self; 4] = [
        Self::RealDebrid,
        Self::AllDebrid,
        Self::Premiumize,
        Self::TorBox,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::RealDebrid => "realdebrid",
            Self::AllDebrid => "alldebrid",
            Self::Premiumize => "premiumize",
            Self::TorBox => "torbox",
        }
    }
}

/// Optional metadata services, enabled with the user's own API key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MetadataService {
    Tmdb,
    Omdb,
    MdbList,
    FanartTv,
}

impl MetadataService {
    pub const ALL: [Self; 4] = [Self::Tmdb, Self::Omdb, Self::MdbList, Self::FanartTv];

    pub fn id(self) -> &'static str {
        match self {
            Self::Tmdb => "tmdb",
            Self::Omdb => "omdb",
            Self::MdbList => "mdblist",
            Self::FanartTv => "fanart",
        }
    }
}

/// App keys typed in Settings (used when `app-config.toml` and the
/// environment have none), by their name in the credential store.
pub const APP_TRAKT_CLIENT_ID: &str = "app.trakt_client_id";
pub const APP_TRAKT_CLIENT_SECRET: &str = "app.trakt_client_secret";
pub const APP_OPENSUBTITLES_API_KEY: &str = "app.opensubtitles_api_key";
pub const APP_DISCORD_CLIENT_ID: &str = "app.discord_client_id";

/// An account the app can sign in to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Account {
    Debrid(DebridService),
    Trakt,
    OpenSubtitles,
    /// API key for a metadata service.
    Metadata(MetadataService),
}

impl Account {
    pub fn all() -> impl Iterator<Item = Account> {
        DebridService::ALL
            .into_iter()
            .map(Account::Debrid)
            .chain([Account::Trakt, Account::OpenSubtitles])
            .chain(MetadataService::ALL.into_iter().map(Account::Metadata))
    }

    /// Name of the entry in the store.
    pub fn key(self) -> String {
        match self {
            Account::Debrid(s) => format!("debrid.{}", s.id()),
            Account::Trakt => "trakt".into(),
            Account::OpenSubtitles => "opensubtitles".into(),
            Account::Metadata(s) => format!("metadata.{}", s.id()),
        }
    }
}

/// Typed access to account credentials. What is stored is up to the
/// owning crate: a bare API key, or a JSON token with a refresh token.
#[derive(Clone)]
pub struct Accounts {
    store: Arc<dyn SecretStore>,
}

impl std::fmt::Debug for Accounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Accounts { .. }")
    }
}

impl Accounts {
    pub fn new(store: Arc<dyn SecretStore>) -> Self {
        Self { store }
    }

    pub fn token(&self, account: Account) -> Result<Option<String>, SecretError> {
        self.store.get(&account.key())
    }

    pub fn set_token(&self, account: Account, token: &str) -> Result<(), SecretError> {
        self.store.set(&account.key(), token)
    }

    /// A stored JSON value, e.g. an OAuth token with expiry.
    pub fn get_json<T: DeserializeOwned>(
        &self,
        account: Account,
    ) -> Result<Option<T>, SecretError> {
        match self.token(account)? {
            None => Ok(None),
            Some(s) => serde_json::from_str(&s)
                .map(Some)
                .map_err(|e| SecretError::Corrupt(e.to_string())),
        }
    }

    pub fn set_json<T: Serialize>(&self, account: Account, value: &T) -> Result<(), SecretError> {
        let s = serde_json::to_string(value).map_err(|e| SecretError::Corrupt(e.to_string()))?;
        self.set_token(account, &s)
    }

    pub fn is_signed_in(&self, account: Account) -> Result<bool, SecretError> {
        Ok(self.token(account)?.is_some())
    }

    pub fn sign_out(&self, account: Account) -> Result<(), SecretError> {
        self.store.delete(&account.key())
    }

    /// Remove every account's credentials (the "sign out everywhere" and
    /// uninstall path).
    pub fn sign_out_all(&self) -> Result<(), SecretError> {
        for a in Account::all() {
            self.sign_out(a)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Token {
        access: String,
        expires: u64,
    }

    fn exercise(store: Arc<dyn SecretStore>) {
        let acc = Accounts::new(store);
        let rd = Account::Debrid(DebridService::RealDebrid);
        assert!(!acc.is_signed_in(rd).unwrap());
        acc.set_token(rd, "key-1").unwrap();
        assert_eq!(acc.token(rd).unwrap().as_deref(), Some("key-1"));
        assert!(
            acc.token(Account::Debrid(DebridService::TorBox))
                .unwrap()
                .is_none()
        );

        let t = Token {
            access: "abc".into(),
            expires: 99,
        };
        acc.set_json(Account::Trakt, &t).unwrap();
        assert_eq!(acc.get_json::<Token>(Account::Trakt).unwrap(), Some(t));
        acc.set_token(Account::OpenSubtitles, "not json").unwrap();
        assert!(matches!(
            acc.get_json::<Token>(Account::OpenSubtitles),
            Err(SecretError::Corrupt(_))
        ));

        assert!(matches!(
            acc.set_token(rd, &"x".repeat(MAX_SECRET_BYTES + 1)),
            Err(SecretError::TooLarge(_))
        ));
        acc.sign_out(rd).unwrap();
        acc.sign_out(rd).unwrap(); // twice is fine
        assert!(!acc.is_signed_in(rd).unwrap());
        acc.sign_out_all().unwrap();
        assert!(!acc.is_signed_in(Account::Trakt).unwrap());
    }

    #[test]
    fn memory_store() {
        exercise(Arc::new(MemoryStore::new()));
    }

    #[test]
    fn keyring_store_with_mock_backend() {
        let store = keyring_core::mock::Store::new().unwrap();
        exercise(Arc::new(KeyringStore::new(store, "MediaPlayerTest")));
    }

    #[test]
    fn keyring_store_moves_legacy_secrets() {
        let store = keyring_core::mock::Store::new().unwrap();
        let old = KeyringStore::new(store.clone(), "OldTest");
        old.set("debrid.torbox", "key-1").unwrap();
        let new = KeyringStore::new(store, "NewTest").with_legacy("OldTest");
        assert_eq!(new.get("debrid.torbox").unwrap().as_deref(), Some("key-1"));
        assert_eq!(old.get("debrid.torbox").unwrap(), None);
        assert_eq!(new.get("debrid.torbox").unwrap().as_deref(), Some("key-1"));
        assert_eq!(new.get("trakt").unwrap(), None);
    }

    #[test]
    fn keys_are_distinct() {
        let keys: std::collections::HashSet<_> = Account::all().map(Account::key).collect();
        assert_eq!(keys.len(), Account::all().count());
    }

    /// Writes to the real Windows Credential Manager under a test name and
    /// removes it again. `cargo test -p mp-settings -- --ignored`
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn windows_credential_manager() {
        let store = windows_native_keyring_store::Store::new().unwrap();
        exercise(Arc::new(KeyringStore::new(store, "MediaPlayerTest")));
    }
}
