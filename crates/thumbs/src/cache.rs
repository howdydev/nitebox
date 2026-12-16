//! Disk cache: one folder per title, one small JPEG per slot.
//!
//! Layout: `<root>/<key hash>/<interval in ms>-<slot>.jpg`. The interval is
//! part of the name so a title whose grid changes never mixes frames. Only
//! the most recently opened titles are kept.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Titles kept on disk.
pub const KEEP_TITLES: usize = 40;
const JPEG_QUALITY: u8 = 82;

/// 64-bit FNV-1a: stable across builds and platforms, unlike `DefaultHasher`.
pub fn key_hash(key: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

#[derive(Debug, Clone)]
pub struct DiskCache {
    dir: PathBuf,
}

impl DiskCache {
    /// The folder for `key` under `root`. Creates it, marks it as just used
    /// and drops the least recently used titles beyond [`KEEP_TITLES`].
    pub fn open(root: &Path, key: &str) -> io::Result<Self> {
        let dir = root.join(key_hash(key));
        fs::create_dir_all(&dir)?;
        // The marker's mtime is the "last used" time.
        fs::write(dir.join(".used"), b"")?;
        prune(root, KEEP_TITLES);
        Ok(Self { dir })
    }

    fn path(&self, interval: f64, slot: u32) -> PathBuf {
        let ms = (interval * 1000.0).round() as u64;
        self.dir.join(format!("{ms}-{slot}.jpg"))
    }

    /// A cached frame as (width, height, RGBA).
    pub fn load(&self, interval: f64, slot: u32) -> Option<(u32, u32, Vec<u8>)> {
        let bytes = fs::read(self.path(interval, slot)).ok()?;
        let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).ok()?;
        let rgba = img.to_rgba8();
        Some((rgba.width(), rgba.height(), rgba.into_raw()))
    }

    /// Store an RGBA frame. Written to a temporary name first so a crash
    /// never leaves a half-written JPEG behind.
    pub fn store(&self, interval: f64, slot: u32, w: u32, h: u32, rgba: &[u8]) -> io::Result<()> {
        let rgb: Vec<u8> = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        let mut out = Vec::with_capacity(rgb.len() / 8);
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
            .encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
            .map_err(io::Error::other)?;
        let path = self.path(interval, slot);
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, out)?;
        fs::rename(tmp, path)
    }
}

/// Remove all but the `keep` most recently used title folders.
fn prune(root: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| {
            let used = fs::metadata(e.path().join(".used"))
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (used, e.path())
        })
        .collect();
    if dirs.len() <= keep {
        return;
    }
    dirs.sort_by_key(|d| std::cmp::Reverse(d.0));
    for (_, dir) in dirs.drain(keep..) {
        if let Err(e) = fs::remove_dir_all(&dir) {
            tracing::debug!(dir = %dir.display(), "thumbs: prune: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_stable() {
        assert_eq!(key_hash(""), "cbf29ce484222325");
        assert_eq!(key_hash("a"), "af63dc4c8601ec8c");
        assert_ne!(key_hash("x:1"), key_hash("x:2"));
    }

    #[test]
    fn round_trip_and_miss() {
        let root = tempfile::tempdir().unwrap();
        let c = DiskCache::open(root.path(), "tt123").unwrap();
        assert!(c.load(4.4, 3).is_none());
        let (w, h) = (16, 8);
        let rgba: Vec<u8> = (0..w * h).flat_map(|_| [200u8, 40, 40, 255]).collect();
        c.store(4.4, 3, w, h, &rgba).unwrap();
        let (lw, lh, px) = c.load(4.4, 3).unwrap();
        assert_eq!((lw, lh), (w, h));
        // JPEG is lossy: close to the red we stored.
        assert!(px[0] > 180 && px[1] < 70 && px[3] == 255);
        // Another grid is another file.
        assert!(c.load(4.5, 3).is_none());
    }

    #[test]
    fn keeps_only_recent_titles() {
        let root = tempfile::tempdir().unwrap();
        for i in 0..5 {
            DiskCache::open(root.path(), &format!("t{i}")).unwrap();
            // Distinct mtimes on coarse filesystems.
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        prune(root.path(), 2);
        let left: Vec<_> = fs::read_dir(root.path()).unwrap().flatten().collect();
        assert_eq!(left.len(), 2);
        assert!(root.path().join(key_hash("t4")).exists());
        assert!(root.path().join(key_hash("t3")).exists());
    }
}
