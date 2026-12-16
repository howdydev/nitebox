//! Disk cache for provider responses: one JSON file per logical key
//! (`tmdb:movie:tt0111161:en-US`). Keys never contain API keys, so the
//! cache stays valid when a key changes and leaks nothing.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub key: String,
    /// Unix seconds.
    pub fetched_at: u64,
    /// `None` records a "not found" answer.
    pub body: Option<serde_json::Value>,
}

impl Entry {
    pub fn is_fresh(&self, now: u64, ttl: Duration, not_found_ttl: Duration) -> bool {
        let ttl = if self.body.is_some() {
            ttl
        } else {
            not_found_ttl
        };
        now.saturating_sub(self.fetched_at) < ttl.as_secs()
    }
}

#[derive(Debug, Clone)]
pub struct MetaCache {
    dir: PathBuf,
}

impl MetaCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path_for(&self, key: &str) -> PathBuf {
        self.dir
            .join(format!("{:016x}.json", fnv1a64(key.as_bytes())))
    }

    pub fn load(&self, key: &str) -> Option<Entry> {
        let bytes = std::fs::read(self.path_for(key)).ok()?;
        let e: Entry = serde_json::from_slice(&bytes).ok()?;
        (e.key == key).then_some(e)
    }

    pub fn store(&self, key: &str, body: Option<serde_json::Value>) {
        let entry = Entry {
            key: key.to_owned(),
            fetched_at: unix_now(),
            body,
        };
        if let Err(e) = self.write(key, &entry) {
            tracing::warn!(%key, error = %e, "could not write metadata cache");
        }
    }

    /// Write an entry as is (keeps its `fetched_at`).
    pub fn put(&self, entry: &Entry) {
        if let Err(e) = self.write(&entry.key, entry) {
            tracing::warn!(key = %entry.key, error = %e, "could not write metadata cache");
        }
    }

    fn write(&self, key: &str, entry: &Entry) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.path_for(key);
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&tmp, serde_json::to_vec(entry)?)?;
        std::fs::rename(&tmp, &path)
    }

    /// Delete everything (Settings > Clear metadata cache).
    pub fn clear(&self) -> std::io::Result<()> {
        match std::fs::remove_dir_all(&self.dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
