//! User settings, app-level config and credential storage.
//!
//! - [`settings`]: typed user preferences in a versioned JSON file, migrated
//!   forward on load ([`SettingsStore`]).
//! - [`secrets`]: account tokens in the OS credential store behind the
//!   [`SecretStore`] trait (Windows Credential Manager now; Android can
//!   bring its own implementation), with typed [`Accounts`] on top.
//! - [`config`]: developer-supplied API keys ([`AppConfig`]) from the
//!   environment or an untracked config file, never from the repository.
//! - [`paths`]: where all of it lives on disk.
//! - [`account`]: Guest mode or the cloud sync account (local only).

pub mod account;
pub mod config;
pub mod paths;
pub mod secrets;
pub mod settings;

pub use account::{Account, AccountMode, AccountStore};
pub use config::AppConfig;
pub use paths::Paths;
pub use secrets::{Accounts, MemoryStore, SecretError, SecretStore};
pub use settings::{Settings, SettingsError, SettingsStore};
