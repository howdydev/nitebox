//! Client side of the Nitebox cloud sync account.
//!
//! - [`client`]: the sync server's HTTP API (sign-in, encrypted blobs).
//! - [`crypto`]: end-to-end encryption. Every blob is compressed and
//!   encrypted with the account key before upload, so the server only
//!   ever holds data it can't read. The account key is stored on the
//!   server wrapped twice: by a key stretched from the password (normal
//!   sign-in) and by the recovery key the user saves (after a password
//!   reset, which can't open the first).
//! - [`sync`]: syncing the library through the server, using the CRDT
//!   join from `mp_library::sync`.
//!
//! Guest mode never uses any of this.

pub mod client;
pub mod crypto;
pub mod sync;

pub use client::{Blob, Client, LinkStatus, Put, SignIn};
pub use crypto::{AccountKey, DeviceKey, PasswordKeys, RecoveryKey};

/// The hosted server. Self-hosters set their own (Settings, or
/// `NITEBOX_SYNC_URL`).
pub const DEFAULT_SERVER: &str = "https://api.nitebox.app";
/// The same server at Railway's own address, tried when [`DEFAULT_SERVER`]
/// can't be reached (a DNS problem with the domain, for example).
pub const FALLBACK_SERVER: &str = "https://nitebox-production.up.railway.app";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("can't reach the sync server: {0}")]
    Network(#[from] reqwest::Error),
    #[error("{}", server_message(.0, .1))]
    Server(u16, String),
    #[error("that recovery key doesn't match this account")]
    WrongRecoveryKey,
    #[error("synced data couldn't be decrypted")]
    Decrypt,
    #[error("library: {0}")]
    Library(#[from] mp_library::LibraryError),
    #[error("data format: {0}")]
    Json(#[from] serde_json::Error),
    #[error("another device kept changing the data; try again")]
    Busy,
}

fn server_message(status: &u16, code: &str) -> String {
    match code {
        "invalid_email" => "That email address doesn't look right".into(),
        "no_account" => "No account with that email".into(),
        "wrong_password" => "Wrong password".into(),
        "locked" => "Too many wrong passwords. Try again in 15 minutes".into(),
        "email_taken" => "That email already has an account".into(),
        "wrong_or_expired_code" => {
            "Wrong or expired code. Check the email, or ask for a new code".into()
        }
        "no_such_code" => "The code expired. Make a new one".into(),
        "wait_before_resending" => "Wait a few seconds before asking for another code".into(),
        "too_many_codes" => "Too many codes asked for. Try again in an hour".into(),
        "email_failed" => "The code couldn't be emailed. Try again later".into(),
        "unauthorized" => "Signed out on the server. Sign in again".into(),
        "too_large" => "Too much data to sync".into(),
        "too_many_tries" => "Too many wrong codes. Try again in 10 minutes".into(),
        "expired" => "The code expired. Make a new one".into(),
        _ => format!("Sync server error {status} ({code})"),
    }
}

impl Error {
    /// The server no longer accepts this device's token.
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, Error::Server(401, c) if c == "unauthorized")
    }

    /// A password reset code that is wrong, expired or used up.
    pub fn is_wrong_code(&self) -> bool {
        matches!(self, Error::Server(401, c) if c == "wrong_or_expired_code")
    }

    /// Signing in to an email with no account.
    pub fn is_no_account(&self) -> bool {
        matches!(self, Error::Server(404, c) if c == "no_account")
    }
}

pub type Result<T> = std::result::Result<T, Error>;
