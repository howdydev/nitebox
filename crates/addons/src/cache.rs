//! On-disk cache for add-on responses.
//!
//! Add-on responses may carry `cacheMaxAge`, `staleRevalidate` and
//! `staleError` (all in seconds), mirroring HTTP `Cache-Control`. Entries are
//! stored as one JSON file per request URL.
//!
//! - age < max_age: fresh, served without a request.
//! - age < max_age + staleRevalidate: served stale, refreshed in the background.
//! - age < max_age + staleError: served only if the live request fails.
//! - `cacheMaxAge: 0` disables caching for that response.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Cache lifetimes used when a response does not say.
#[derive(Debug, Clone)]
pub struct CachePolicy {
    pub catalog_ttl: Duration,
    pub meta_ttl: Duration,
    pub stream_ttl: Duration,
    pub subtitles_ttl: Duration,
    /// Upper bound applied to any `cacheMaxAge`, so a bogus value cannot pin
    /// an entry forever.
    pub max_ttl: Duration,
    /// How long past its lifetime a catalog or meta response is still
    /// shown at once (and refreshed in the background), when the add-on
    /// doesn't say. Makes Home appear instantly at startup.
    pub browse_stale: Duration,
}

impl Default for CachePolicy {
    fn default() -> Self {
        Self {
            catalog_ttl: Duration::from_secs(60 * 60),
            meta_ttl: Duration::from_secs(6 * 60 * 60),
            stream_ttl: Duration::from_secs(10 * 60),
            subtitles_ttl: Duration::from_secs(60 * 60),
            max_ttl: Duration::from_secs(30 * 24 * 60 * 60),
            browse_stale: Duration::from_secs(14 * 24 * 60 * 60),
        }
    }
}

impl CachePolicy {
    pub fn default_ttl(&self, resource: &str) -> Duration {
        match resource {
            "catalog" => self.catalog_ttl,
            "meta" => self.meta_ttl,
            "stream" => self.stream_ttl,
            "subtitles" => self.subtitles_ttl,
            _ => self.catalog_ttl,
        }
    }

    /// Stale-while-revalidate window when the add-on gives none: catalogs
    /// and metas only (streams must be fresh: links expire).
    pub fn default_stale(&self, resource: &str) -> Duration {
        match resource {
            "catalog" | "meta" => self.browse_stale,
            _ => Duration::ZERO,
        }
    }
}

/// Cache fields an add-on may put next to its payload.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheHints {
    #[serde(default)]
    pub cache_max_age: Option<u64>,
    #[serde(default)]
    pub stale_revalidate: Option<u64>,
    #[serde(default)]
    pub stale_error: Option<u64>,
}

impl CacheHints {
    /// Read the hints from a response body; malformed bodies give no hints.
    pub fn from_body(body: &[u8]) -> Self {
        serde_json::from_slice(body).unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheEntry {
    pub url: String,
    /// Unix seconds.
    pub fetched_at: u64,
    pub max_age: u64,
    pub stale_revalidate: u64,
    pub stale_error: u64,
    pub body: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Fresh,
    /// Usable now; should be refreshed in the background.
    StaleRevalidate,
    /// Usable only if a live request fails.
    StaleIfError,
    Expired,
}

impl CacheEntry {
    pub fn freshness(&self, now: u64) -> Freshness {
        // A clock that went backwards counts as age 0.
        let age = now.saturating_sub(self.fetched_at);
        if age < self.max_age {
            Freshness::Fresh
        } else if age < self.max_age.saturating_add(self.stale_revalidate) {
            Freshness::StaleRevalidate
        } else if age < self.max_age.saturating_add(self.stale_error) {
            Freshness::StaleIfError
        } else {
            Freshness::Expired
        }
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
pub struct ResponseCache {
    dir: PathBuf,
    policy: CachePolicy,
}

impl ResponseCache {
    pub fn new(dir: impl Into<PathBuf>, policy: CachePolicy) -> Self {
        Self {
            dir: dir.into(),
            policy,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path_for(&self, url: &str) -> PathBuf {
        self.dir
            .join(format!("{:016x}.json", fnv1a64(url.as_bytes())))
    }

    /// Look up an entry regardless of freshness.
    pub fn load(&self, url: &str) -> Option<CacheEntry> {
        let bytes = std::fs::read(self.path_for(url)).ok()?;
        let entry: CacheEntry = serde_json::from_slice(&bytes).ok()?;
        // Guard against hash collisions.
        (entry.url == url).then_some(entry)
    }

    /// Store a raw response body. Returns `None` (and stores nothing) when
    /// the body is not JSON or the add-on asked for no caching.
    pub fn store(&self, url: &str, resource: &str, body: &[u8], now: u64) -> Option<CacheEntry> {
        let value: serde_json::Value = serde_json::from_slice(body).ok()?;
        let hints = CacheHints::from_body(body);
        let max_ttl = self.policy.max_ttl.as_secs();
        let max_age = hints
            .cache_max_age
            .unwrap_or_else(|| self.policy.default_ttl(resource).as_secs())
            .min(max_ttl);
        if max_age == 0 {
            let _ = std::fs::remove_file(self.path_for(url));
            return None;
        }
        let entry = CacheEntry {
            url: url.to_owned(),
            fetched_at: now,
            max_age,
            stale_revalidate: hints
                .stale_revalidate
                .unwrap_or_else(|| self.policy.default_stale(resource).as_secs())
                .min(max_ttl),
            stale_error: hints
                .stale_error
                .unwrap_or_else(|| self.policy.default_stale(resource).as_secs())
                .min(max_ttl),
            body: value,
        };
        if let Err(e) = self.write(url, &entry) {
            tracing::warn!(%url, error = %e, "could not write cache entry");
        }
        Some(entry)
    }

    fn write(&self, url: &str, entry: &CacheEntry) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.path_for(url);
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&tmp, serde_json::to_vec(entry)?)?;
        std::fs::rename(&tmp, &path)
    }

    /// Delete every cached response.
    pub fn clear(&self) -> std::io::Result<()> {
        match std::fs::remove_dir_all(&self.dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// Stable 64-bit FNV-1a, used for cache file names.
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache(dir: &Path) -> ResponseCache {
        ResponseCache::new(dir, CachePolicy::default())
    }

    #[test]
    fn freshness_windows() {
        let e = CacheEntry {
            url: "u".into(),
            fetched_at: 1000,
            max_age: 10,
            stale_revalidate: 5,
            stale_error: 20,
            body: serde_json::Value::Null,
        };
        assert_eq!(e.freshness(1000), Freshness::Fresh);
        assert_eq!(e.freshness(1009), Freshness::Fresh);
        assert_eq!(e.freshness(1010), Freshness::StaleRevalidate);
        assert_eq!(e.freshness(1014), Freshness::StaleRevalidate);
        assert_eq!(e.freshness(1015), Freshness::StaleIfError);
        assert_eq!(e.freshness(1029), Freshness::StaleIfError);
        assert_eq!(e.freshness(1030), Freshness::Expired);
        assert_eq!(
            e.freshness(500),
            Freshness::Fresh,
            "clock skew counts as fresh"
        );
    }

    #[test]
    fn honours_cache_max_age_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let c = cache(dir.path());
        let e = c
            .store(
                "https://a.example/stream/movie/x.json",
                "stream",
                br#"{"streams":[],"cacheMaxAge":120,"staleError":600}"#,
                50,
            )
            .unwrap();
        assert_eq!(
            (e.max_age, e.stale_revalidate, e.stale_error),
            (120, 0, 600)
        );
        assert_eq!(c.load("https://a.example/stream/movie/x.json").unwrap(), e);

        let d = c
            .store(
                "https://a.example/meta/movie/x.json",
                "meta",
                br#"{"meta":{}}"#,
                50,
            )
            .unwrap();
        assert_eq!(d.max_age, CachePolicy::default().meta_ttl.as_secs());
        // Metas (and catalogs) show at once past their lifetime and
        // refresh in the background, so Home appears instantly.
        assert_eq!(
            d.stale_revalidate,
            CachePolicy::default().browse_stale.as_secs()
        );

        let huge = c
            .store(
                "https://a.example/c.json",
                "catalog",
                br#"{"cacheMaxAge":999999999999}"#,
                0,
            )
            .unwrap();
        assert_eq!(huge.max_age, CachePolicy::default().max_ttl.as_secs());
    }

    #[test]
    fn zero_max_age_disables_and_evicts() {
        let dir = tempfile::tempdir().unwrap();
        let c = cache(dir.path());
        let url = "https://a.example/catalog/movie/top.json";
        assert!(c.store(url, "catalog", br#"{"metas":[]}"#, 0).is_some());
        assert!(c.load(url).is_some());
        assert!(
            c.store(url, "catalog", br#"{"metas":[],"cacheMaxAge":0}"#, 0)
                .is_none()
        );
        assert!(c.load(url).is_none());
    }

    #[test]
    fn non_json_is_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        let c = cache(dir.path());
        assert!(
            c.store("https://a.example/x.json", "meta", b"<html>", 0)
                .is_none()
        );
        assert!(c.load("https://a.example/x.json").is_none());
        c.clear().unwrap();
        c.clear().unwrap();
    }
}
