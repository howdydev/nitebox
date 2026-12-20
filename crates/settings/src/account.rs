//! The Nitebox account: Guest mode or signed in to cloud sync.
//!
//! Guest mode is the default and needs no sign-in: everything stays on this
//! device and nothing is sent to a sync server. Signing in to the free
//! cloud sync account is optional (see the cloud sync plan).
//!
//! Kept in its own file (`account.json`), not in `settings.json`, because
//! settings sync between devices and the account state must not.
//! The sign-in token and encryption key never go in this file: they belong
//! in the OS credential store.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const ACCOUNT_FILE_NAME: &str = "account.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountMode {
    /// No account, everything local.
    #[default]
    Guest,
    /// Signed in to cloud sync.
    Cloud,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    pub mode: AccountMode,
    /// The signed-in email address (cloud only).
    pub email: Option<String>,
    /// A self-hosted sync server; `None` uses the default one.
    pub server: Option<String>,
    /// The self-hosted server's access code, if it needs one. Kept on this
    /// device only, like the rest of this file.
    pub access_code: Option<String>,
    /// This device's id in synced data (tags its plays); set at sign-in.
    pub device_uid: Option<String>,
    /// Also sync debrid, OpenSubtitles and metadata sign-ins (encrypted).
    /// Off until turned on here, or until another device of the account
    /// shares its sign-ins (then this device joins in by itself).
    pub sync_signins: bool,
    /// The user turned "Sync sign-ins" off on this device, so it doesn't
    /// join in when another device shares sign-ins.
    pub signins_opt_out: bool,
    /// The first-run "Continue as guest / Sign in" choice was made (or this
    /// install predates it).
    pub welcome_done: bool,
}

impl Account {
    pub fn is_guest(&self) -> bool {
        self.mode == AccountMode::Guest
    }
}

/// The account state, loaded from and saved to one file.
#[derive(Debug)]
pub struct AccountStore {
    path: PathBuf,
    account: Account,
}

impl AccountStore {
    /// Load `path`. With no file yet the account is Guest; `existing_install`
    /// (settings were already there) skips the first-run choice, so people
    /// updating stay in Guest mode without being asked. An unreadable file
    /// also means Guest.
    pub fn open(path: impl Into<PathBuf>, existing_install: bool) -> Self {
        let path = path.into();
        let account = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!("account file unreadable, using Guest mode: {e}");
                Account {
                    welcome_done: true,
                    ..Default::default()
                }
            }),
            Err(_) => Account {
                welcome_done: existing_install,
                ..Default::default()
            },
        };
        Self { path, account }
    }

    pub fn get(&self) -> &Account {
        &self.account
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Change and save.
    pub fn update(&mut self, f: impl FnOnce(&mut Account)) -> io::Result<()> {
        let mut next = self.account.clone();
        f(&mut next);
        let bytes = serde_json::to_vec_pretty(&next).map_err(io::Error::other)?;
        crate::settings::write_atomic(&self.path, &bytes)?;
        self.account = next;
        Ok(())
    }

    /// Back to Guest mode; local data is kept.
    pub fn sign_out(&mut self) -> io::Result<()> {
        self.update(|a| {
            a.mode = AccountMode::Guest;
            a.email = None;
            a.device_uid = None;
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_install_is_guest_and_asks() {
        let dir = std::env::temp_dir().join(format!("nitebox-acct-{}", std::process::id()));
        let s = AccountStore::open(dir.join("a.json"), false);
        assert!(s.get().is_guest());
        assert!(!s.get().welcome_done);
        let s = AccountStore::open(dir.join("b.json"), true);
        assert!(s.get().is_guest());
        assert!(s.get().welcome_done);
    }

    #[test]
    fn saves_and_reloads() {
        let dir = std::env::temp_dir().join(format!("nitebox-acct2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(ACCOUNT_FILE_NAME);
        let mut s = AccountStore::open(&path, false);
        s.update(|a| {
            a.mode = AccountMode::Cloud;
            a.email = Some("a@b.c".into());
            a.welcome_done = true;
        })
        .unwrap();
        let s2 = AccountStore::open(&path, false);
        assert_eq!(s2.get(), s.get());
        let mut s2 = s2;
        s2.sign_out().unwrap();
        assert!(AccountStore::open(&path, false).get().is_guest());
        let _ = std::fs::remove_dir_all(dir);
    }
}
