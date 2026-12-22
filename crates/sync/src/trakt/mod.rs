//! Trakt (<https://trakt.tv>) integration.
//!
//! * [`DeviceAuth`]: sign in by showing a code the user enters at
//!   trakt.tv/activate, which suits a TV remote.
//! * [`TraktClient`]: authenticated API calls with automatic token refresh,
//!   scrobbling and the sync endpoints.
//! * [`TraktSync`]: two-way sync between Trakt and the local library.
//!
//! Trakt needs an application registered at
//! <https://developer.trakt.tv/apps>. New apps only get a client id; apps
//! made before October 2026 may also have a secret, which is sent when
//! known. The app supplies them through [`TraktConfig`]; none are bundled
//! here.
//!
//! Since July 2026 Trakt pages the `/sync/watched/*` endpoints and only
//! includes season progress with `extended=progress`; the client follows
//! the `X-Pagination-Page-Count` header.

mod auth;
mod client;
mod models;
mod sync;

pub use auth::{DeviceAuth, DeviceCode, TraktToken};
pub use client::{ScrobbleAction, ScrobbleTarget, TraktClient};
pub use models::*;
pub use sync::{SyncReport, TraktSync};

use std::time::Duration;

pub const DEFAULT_BASE: &str = "https://api.trakt.tv";
/// Every `/oauth` route lives here, the rest on [`DEFAULT_BASE`].
pub const DEFAULT_AUTH_BASE: &str = "https://auth.trakt.tv";

/// The registered Trakt application.
#[derive(Debug, Clone)]
pub struct TraktConfig {
    pub client_id: String,
    /// Only older Trakt apps have one.
    pub client_secret: Option<String>,
    pub base_url: String,
    pub auth_url: String,
}

impl TraktConfig {
    pub fn new(client_id: impl Into<String>, client_secret: Option<&str>) -> Self {
        Self {
            client_id: client_id.into(),
            client_secret: client_secret.map(str::to_owned),
            base_url: DEFAULT_BASE.into(),
            auth_url: DEFAULT_AUTH_BASE.into(),
        }
    }

    /// Use one server for both the API and sign-in.
    pub fn with_base_url(mut self, base: impl Into<String>) -> Self {
        let mut b = base.into();
        while b.ends_with('/') {
            b.pop();
        }
        self.auth_url = b.clone();
        self.base_url = b;
        self
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TraktError {
    #[error("not signed in to Trakt")]
    Unauthenticated,
    #[error("waiting for the user to approve the code")]
    AuthorizationPending,
    #[error("polling too fast")]
    SlowDown,
    #[error("the code expired")]
    AuthorizationExpired,
    #[error("the user denied access")]
    AuthorizationDenied,
    #[error("the code is invalid or was already used")]
    InvalidCode,
    #[error("rate limited by Trakt")]
    RateLimited { retry_after: Option<Duration> },
    #[error("Trakt answered {status}: {message}")]
    Api { status: u16, message: String },
    #[error("http error: {0}")]
    Http(String),
    #[error("unexpected response: {0}")]
    Decode(String),
    #[error(transparent)]
    Library(#[from] mp_library::LibraryError),
}

impl From<reqwest::Error> for TraktError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_decode() {
            TraktError::Decode(e.to_string())
        } else {
            TraktError::Http(e.to_string())
        }
    }
}

pub(crate) const USER_AGENT: &str = concat!("Nitebox/", env!("CARGO_PKG_VERSION"));

pub(crate) fn default_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap_or_default()
}

/// Trakt timestamps (RFC 3339) to Unix milliseconds.
pub fn parse_time(s: &str) -> Option<i64> {
    let t = time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()?;
    Some((t.unix_timestamp_nanos() / 1_000_000) as i64)
}

/// Unix milliseconds to a Trakt timestamp, e.g. `2026-12-16T14:00:00.000Z`.
pub fn format_time(ms: i64) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp_nanos(ms as i128 * 1_000_000)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn time_roundtrip() {
        let ms = super::parse_time("2026-02-27T22:17:00.000Z").unwrap();
        assert_eq!(ms, 1_772_230_620_000);
        assert_eq!(super::format_time(ms), "2026-02-27T22:17:00.000Z");
        assert_eq!(super::parse_time("2026-02-27T22:17:00Z"), Some(ms));
        assert_eq!(super::parse_time("garbage"), None);
    }
}
