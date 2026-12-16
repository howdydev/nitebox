//! The on-disk download cache: one folder per torrent (named by info hash)
//! under the cache root, evicted least-recently-used first when the total
//! grows past the limit.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Marker file whose modification time records when a torrent folder was
/// last streamed from.
const MARKER: &str = ".mp-last-used";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntry {
    /// Folder name, which is the torrent's info hash.
    pub key: String,
    pub path: PathBuf,
    /// Bytes on disk (logical file sizes).
    pub size: u64,
    pub last_used: SystemTime,
}

/// What a cleanup pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanupReport {
    pub removed: Vec<String>,
    pub freed_bytes: u64,
    pub remaining_bytes: u64,
}

/// List the torrent folders in `root`. A missing root is an empty cache.
pub fn scan(root: &Path) -> io::Result<Vec<CacheEntry>> {
    let rd = match std::fs::read_dir(root) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    for entry in rd {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let path = entry.path();
        let key = entry.file_name().to_string_lossy().into_owned();
        let last_used = std::fs::metadata(path.join(MARKER))
            .and_then(|m| m.modified())
            .or_else(|_| entry.metadata().and_then(|m| m.modified()))
            .unwrap_or(SystemTime::UNIX_EPOCH);
        out.push(CacheEntry {
            key,
            size: dir_size(&path)?,
            path,
            last_used,
        });
    }
    Ok(out)
}

fn dir_size(path: &Path) -> io::Result<u64> {
    let mut total = 0;
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_dir() {
            total += dir_size(&entry.path())?;
        } else if ft.is_file() {
            total += entry.metadata()?.len();
        }
    }
    Ok(total)
}

/// Record that `key` was just used.
pub fn touch(root: &Path, key: &str) -> io::Result<()> {
    let dir = root.join(key);
    std::fs::create_dir_all(&dir)?;
    // Rewriting the file updates its modification time on every platform.
    std::fs::write(dir.join(MARKER), b"")
}

/// Which entries to delete, oldest first, so the rest fit in `max_bytes`.
/// Entries in `keep` (torrents being streamed right now) are never chosen.
pub fn plan_eviction<'a>(
    entries: &'a [CacheEntry],
    max_bytes: u64,
    keep: &HashSet<String>,
) -> Vec<&'a CacheEntry> {
    let mut total: u64 = entries.iter().map(|e| e.size).sum();
    if total <= max_bytes {
        return Vec::new();
    }
    let mut candidates: Vec<&CacheEntry> =
        entries.iter().filter(|e| !keep.contains(&e.key)).collect();
    candidates.sort_by_key(|e| e.last_used);
    let mut out = Vec::new();
    for e in candidates {
        if total <= max_bytes {
            break;
        }
        total -= e.size;
        out.push(e);
    }
    out
}

/// Delete least-recently-used folders until the cache fits in `max_bytes`.
pub fn enforce_limit(
    root: &Path,
    max_bytes: u64,
    keep: &HashSet<String>,
) -> io::Result<CleanupReport> {
    let entries = scan(root)?;
    let total: u64 = entries.iter().map(|e| e.size).sum();
    let mut report = CleanupReport {
        remaining_bytes: total,
        ..Default::default()
    };
    for e in plan_eviction(&entries, max_bytes, keep) {
        match std::fs::remove_dir_all(&e.path) {
            Ok(()) => {
                tracing::info!(key = %e.key, bytes = e.size, "evicted torrent from cache");
                report.removed.push(e.key.clone());
                report.freed_bytes += e.size;
                report.remaining_bytes -= e.size;
            }
            // A file still open elsewhere (Windows); try again next time.
            Err(err) => tracing::warn!(key = %e.key, %err, "could not evict torrent folder"),
        }
    }
    Ok(report)
}

/// Delete every folder not in `keep`.
pub fn clear(root: &Path, keep: &HashSet<String>) -> io::Result<CleanupReport> {
    enforce_limit(root, 0, keep)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn entry(key: &str, size: u64, age_secs: u64) -> CacheEntry {
        CacheEntry {
            key: key.into(),
            path: PathBuf::from(key),
            size,
            last_used: SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 - age_secs),
        }
    }

    #[test]
    fn evicts_oldest_until_under_limit() {
        let entries = [
            entry("new", 40, 1),
            entry("old", 40, 100),
            entry("mid", 40, 50),
        ];
        let plan = plan_eviction(&entries, 80, &HashSet::new());
        assert_eq!(
            plan.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(),
            ["old"]
        );
        let plan = plan_eviction(&entries, 10, &HashSet::new());
        assert_eq!(
            plan.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(),
            ["old", "mid", "new"]
        );
    }

    #[test]
    fn never_evicts_active() {
        let entries = [entry("playing", 100, 1000), entry("other", 10, 1)];
        let keep = HashSet::from(["playing".to_string()]);
        let plan = plan_eviction(&entries, 50, &keep);
        assert_eq!(
            plan.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(),
            ["other"]
        );
    }

    #[test]
    fn under_limit_does_nothing() {
        let entries = [entry("a", 10, 1)];
        assert!(plan_eviction(&entries, 10, &HashSet::new()).is_empty());
    }

    #[test]
    fn scan_touch_and_enforce_on_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert!(scan(&root.join("missing")).unwrap().is_empty());

        for (key, bytes) in [("aaa", 300usize), ("bbb", 200)] {
            std::fs::create_dir_all(root.join(key).join("sub")).unwrap();
            std::fs::write(root.join(key).join("sub").join("f.bin"), vec![0u8; bytes]).unwrap();
        }
        // A stray file at the root is ignored.
        std::fs::write(root.join("dht.json"), b"{}").unwrap();

        touch(root, "aaa").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        touch(root, "bbb").unwrap();

        let mut entries = scan(root).unwrap();
        entries.sort_by(|a, b| a.key.cmp(&b.key));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].size, 300);
        assert!(entries[0].last_used < entries[1].last_used);

        let report = enforce_limit(root, 250, &HashSet::new()).unwrap();
        assert_eq!(report.removed, ["aaa"]);
        assert_eq!(report.freed_bytes, 300);
        assert_eq!(report.remaining_bytes, 200);
        assert!(!root.join("aaa").exists());
        assert!(root.join("bbb").exists());

        let report = clear(root, &HashSet::from(["bbb".to_string()])).unwrap();
        assert!(report.removed.is_empty());
        clear(root, &HashSet::new()).unwrap();
        assert!(!root.join("bbb").exists());
        assert!(root.join("dht.json").exists());
    }
}
