//! Walking the library folders.

use crate::index::{FileEntry, Index, Lookup, Title, TitleKind, title_key};
use crate::parse::{ParsedKind, is_video, parse};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Smaller videos are samples, trailers or thumbnails.
pub const MIN_SIZE: u64 = 20 * 1024 * 1024;
/// Folders deeper than this are not walked (and symlink loops end).
const MAX_DEPTH: usize = 12;

/// Folder names never walked into.
fn skipped_dir(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    name.starts_with('.')
        || name.starts_with('$')
        || name.starts_with('@')
        || name.starts_with('#')
        || [
            "system volume information",
            "sample",
            "samples",
            "extras",
            "featurettes",
            "behind the scenes",
            "deleted scenes",
            "interviews",
            "trailers",
            "other",
        ]
        .contains(&l.as_str())
}

fn is_sample(path: &Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .is_some_and(|s| {
            s == "sample"
                || s.ends_with("-sample")
                || s.ends_with(".sample")
                || s.starts_with("sample-")
                || s.ends_with("-trailer")
        })
}

/// What a scan found.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScanReport {
    pub index: Index,
    /// Files not in the previous index.
    pub added: usize,
    /// Files gone since then.
    pub removed: usize,
}

struct Found {
    path: PathBuf,
    size: u64,
    modified: u64,
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<Found>, stop: &dyn Fn() -> bool) {
    if depth > MAX_DEPTH || stop() {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut dirs = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if ft.is_dir() || (ft.is_symlink() && path.is_dir()) {
            if !skipped_dir(&name) {
                dirs.push(path);
            }
            continue;
        }
        if !is_video(&path) || is_sample(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.len() < MIN_SIZE {
            continue;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        out.push(Found {
            path,
            size: meta.len(),
            modified,
        });
    }
    dirs.sort();
    for d in dirs {
        walk(&d, depth + 1, out, stop);
    }
}

fn under(path: &str, folder: &str) -> bool {
    let f = folder.trim_end_matches(['/', '\\']);
    path.len() > f.len()
        && path.as_bytes()[..f.len()].eq_ignore_ascii_case(f.as_bytes())
        && matches!(path.as_bytes()[f.len()], b'/' | b'\\')
}

/// Scan `folders`, reusing what `prev` knows about unchanged files and
/// titles. A folder that can't be read (a NAS that is off) keeps its files
/// from `prev`, so they don't vanish until it is reachable again. `stop`
/// is polled to give up early (the result is then partial).
pub fn scan(folders: &[String], prev: &Index, now: u64, stop: &dyn Fn() -> bool) -> ScanReport {
    let old: HashMap<&str, &FileEntry> = prev.files.iter().map(|f| (f.path.as_str(), f)).collect();
    let mut files: Vec<FileEntry> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut errors = Vec::new();
    let mut added = 0;
    for folder in folders {
        let root = Path::new(folder);
        if let Err(e) = std::fs::read_dir(root) {
            errors.push(format!("{folder}: {e}"));
            for f in prev.files.iter().filter(|f| under(&f.path, folder)) {
                if seen.insert(f.path.clone()) {
                    files.push(f.clone());
                }
            }
            continue;
        }
        let mut found = Vec::new();
        walk(root, 0, &mut found, stop);
        for f in found {
            let path = f.path.to_string_lossy().into_owned();
            if !seen.insert(path.clone()) {
                continue; // nested folders both in the list
            }
            if let Some(o) = old.get(path.as_str())
                && o.size == f.size
                && o.modified == f.modified
            {
                files.push((*o).clone());
                continue;
            }
            let parsed = parse(&f.path);
            let (kind, season, episode) = match parsed.kind {
                ParsedKind::Movie => (TitleKind::Movie, None, None),
                ParsedKind::Episode { season, episode } => {
                    (TitleKind::Series, Some(season), Some(episode))
                }
            };
            let key = title_key(kind, &parsed.title, parsed.year);
            let first_seen = old.get(path.as_str()).map(|o| o.added);
            if first_seen.is_none() {
                added += 1;
            }
            files.push(FileEntry {
                path,
                size: f.size,
                modified: f.modified,
                added: first_seen.unwrap_or(now),
                title: key,
                season,
                episode,
            });
        }
    }

    // Titles: keep what is known, add new ones from the files' parses.
    let mut titles: BTreeMap<String, Title> = BTreeMap::new();
    for f in &files {
        if titles.contains_key(&f.title) {
            continue;
        }
        let t = match prev.titles.get(&f.title) {
            Some(t) => t.clone(),
            None => {
                let p = parse(Path::new(&f.path));
                Title {
                    kind: if f.season.is_some() {
                        TitleKind::Series
                    } else {
                        TitleKind::Movie
                    },
                    name: p.title,
                    year: p.year,
                    lookup: Lookup::Pending,
                    matched: None,
                }
            }
        };
        titles.insert(f.title.clone(), t);
    }
    let removed = prev
        .files
        .iter()
        .filter(|f| !seen.contains(&f.path))
        .count();
    ScanReport {
        index: Index {
            files,
            titles,
            scanned_at: now,
            errors,
            ..Index::default()
        },
        added,
        removed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(dir: &Path, rel: &str, size: u64) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let f = std::fs::File::create(p).unwrap();
        f.set_len(size).unwrap(); // sparse: no real disk use
    }

    #[test]
    fn finds_movies_and_episodes_and_skips_junk() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        video(
            d,
            "Movies/Inception (2010)/Inception.2010.1080p.mkv",
            MIN_SIZE,
        );
        video(d, "Movies/Inception (2010)/Sample/sample.mkv", MIN_SIZE);
        video(d, "Movies/Tiny.2001.mkv", 10);
        video(d, "TV/Severance/Season 1/Severance.S01E01.mkv", MIN_SIZE);
        video(d, "TV/Severance/Season 1/Severance.S01E02.mkv", MIN_SIZE);
        video(d, "TV/Severance/Season 1/notes.txt", MIN_SIZE);
        let folders = vec![d.to_string_lossy().into_owned()];
        let r = scan(&folders, &Index::default(), 100, &|| false);
        assert_eq!(r.added, 3);
        assert_eq!(r.index.files.len(), 3);
        assert_eq!(r.index.titles.len(), 2);
        let s = &r.index.titles["series:severance"];
        assert_eq!(s.kind, TitleKind::Series);
        assert_eq!(r.index.episodes("series:severance").len(), 2);
        assert!(r.index.titles.contains_key("movie:inception-2010"));

        // Rescan: same files, matches kept, nothing added.
        let mut prev = r.index;
        prev.titles.get_mut("movie:inception-2010").unwrap().lookup = Lookup::Found;
        let r2 = scan(&folders, &prev, 200, &|| false);
        assert_eq!(r2.added, 0);
        assert_eq!(r2.removed, 0);
        assert_eq!(
            r2.index.titles["movie:inception-2010"].lookup,
            Lookup::Found
        );
        assert_eq!(r2.index.files[0].added, 100);
    }

    #[test]
    fn unreachable_folder_keeps_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        video(d, "nas/Film.2000.mkv", MIN_SIZE);
        let folder = d.join("nas").to_string_lossy().into_owned();
        let r = scan(std::slice::from_ref(&folder), &Index::default(), 1, &|| {
            false
        });
        assert_eq!(r.index.files.len(), 1);
        std::fs::remove_dir_all(d.join("nas")).unwrap();
        let r2 = scan(std::slice::from_ref(&folder), &r.index, 2, &|| false);
        assert_eq!(r2.index.files.len(), 1, "kept while offline");
        assert_eq!(r2.index.errors.len(), 1);
    }

    #[test]
    fn paths_under_a_folder() {
        assert!(under("C:\\Movies\\a.mkv", "C:\\Movies"));
        assert!(under("c:\\movies\\a.mkv", "C:\\Movies\\"));
        assert!(!under("C:\\Movies2\\a.mkv", "C:\\Movies"));
        assert!(under("/srv/tv/a.mkv", "/srv/tv"));
    }
}
