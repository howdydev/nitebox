//! "My files": the local library (folders on this PC or a network share)
//! wired into the app. The library logic lives in `mp-localfiles`; this
//! module keeps the folder list and the index on disk, turns files into
//! add-on style streams, metas and catalog rows, and runs scans.
//!
//! How it fits in: matched files carry the title's IMDb id, so they show
//! up as sources of that title (first in the source picker, marked "On
//! this PC") next to add-on streams, and progress / Continue watching work
//! as for any title. Unmatched files get a `local:` id; their page is built
//! here from the files themselves.

use mp_core::addons::{
    AddonStream, CatalogPage, InstalledAddon, MetaItem, MetaPreview, Stream, StreamBehaviorHints,
    StreamSource, Video,
};
use mp_localfiles::{Index, Lookup, TitleKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// Add-on id and name used for local streams and catalogs.
pub const ADDON_ID: &str = "nitebox.local";
pub const ADDON_NAME: &str = "My files";
/// Route label in the source picker.
pub const ROUTE_LABEL: &str = "On this PC";
const MOVIES_CATALOG: &str = "local-movies";
const SERIES_CATALOG: &str = "local-series";
/// Titles per Discover / See all page.
const PAGE: usize = 50;
/// Lookups running at once while matching.
const LOOKUPS: usize = 4;

fn folders_path() -> PathBuf {
    crate::sources::data_dir().join("local-folders.json")
}

fn index_path() -> PathBuf {
    crate::sources::data_dir().join("local-library.json")
}

/// The library folders, in the order added.
pub fn folders() -> Vec<String> {
    std::fs::read(folders_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_folders(list: &[String]) -> Result<(), String> {
    let path = folders_path();
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_vec_pretty(list).map_err(|e| e.to_string())?;
    std::fs::write(path, body).map_err(|e| e.to_string())
}

/// Add a folder typed or pasted by the user. Returns its cleaned path.
pub fn add_folder(typed: &str) -> Result<String, String> {
    let t = typed.trim().trim_matches('"').trim();
    if t.is_empty() {
        return Err("Type the folder's path".into());
    }
    let trimmed = t.trim_end_matches(['/', '\\']);
    // Keep "C:\" and "/" as they are.
    let path = if trimmed.is_empty() || trimmed.ends_with(':') {
        t.to_owned()
    } else {
        trimmed.to_owned()
    };
    match std::fs::metadata(&path) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err("That is a file. Pick the folder it is in".into()),
        Err(e) => return Err(format!("Can't open that folder: {e}")),
    }
    let mut list = folders();
    if list.iter().any(|f| f.eq_ignore_ascii_case(&path)) {
        return Err("That folder is in the library already".into());
    }
    list.push(path.clone());
    save_folders(&list)?;
    Ok(path)
}

pub fn remove_folder(path: &str) -> Result<(), String> {
    let mut list = folders();
    list.retain(|f| f != path);
    save_folders(&list)
}

/// The index, cached and re-read when the file changes.
static CACHE: Mutex<Option<(Option<SystemTime>, Arc<Index>)>> = Mutex::new(None);

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

pub fn index() -> Arc<Index> {
    let path = index_path();
    let now = mtime(&path);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, ix)) = cache.as_ref()
        && *t == now
    {
        return ix.clone();
    }
    let ix = Arc::new(Index::load(&path));
    *cache = Some((now, ix.clone()));
    ix
}

fn store(ix: Index) {
    let path = index_path();
    if let Err(e) = ix.save(&path) {
        tracing::warn!("local library: can't save the index: {e}");
    }
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *cache = Some((mtime(&path), Arc::new(ix)));
}

/// Whether a title id is a local-only one.
pub fn is_local(id: &str) -> bool {
    id.starts_with(mp_localfiles::LOCAL_PREFIX)
}

/// Whether the library has files of this title (or episode).
pub fn has(id: &str) -> bool {
    index().has(id)
}

fn size_label(bytes: u64) -> String {
    mp_core::addons::ranking::format_size(bytes)
}

/// Local files of a movie or episode, as add-on streams.
pub fn streams(type_: &str, video_id: &str) -> Vec<AddonStream> {
    let ix = index();
    ix.files_for(type_, video_id)
        .into_iter()
        .map(|f| {
            let folder = Path::new(&f.path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            AddonStream {
                addon_id: ADDON_ID.into(),
                addon_name: ADDON_NAME.into(),
                stream: Stream {
                    source: StreamSource::Url {
                        url: f.path.clone(),
                    },
                    name: Some(ADDON_NAME.into()),
                    title: Some(format!(
                        "{}\n💾 {}\n{folder}",
                        f.file_name(),
                        size_label(f.size)
                    )),
                    description: None,
                    subtitles: Vec::new(),
                    behavior_hints: StreamBehaviorHints {
                        filename: Some(f.file_name().to_owned()),
                        video_size: Some(f.size),
                        ..Default::default()
                    },
                },
            }
        })
        .collect()
}

/// Put local files first (stable: the ranking among them is kept).
pub fn local_first<T>(list: &mut [T], addon_id: impl Fn(&T) -> &str) {
    list.sort_by_key(|c| addon_id(c) != ADDON_ID);
}

/// The page of a `local:` title, built from its files.
pub fn meta(id: &str) -> Option<MetaItem> {
    let ix = index();
    let (key, t) = ix.local_title(id)?;
    let base = ix.title_id(key);
    let videos = match t.kind {
        TitleKind::Movie => Vec::new(),
        TitleKind::Series => ix
            .episodes(key)
            .into_iter()
            .map(|(s, e, f)| Video {
                id: format!("{base}:{s}:{e}"),
                title: Some(format!("Episode {e}")),
                released: None,
                season: Some(s),
                episode: Some(e),
                thumbnail: None,
                overview: Some(f.file_name().to_owned()),
            })
            .collect(),
    };
    let files = ix.files.iter().filter(|f| f.title == key).count();
    Some(MetaItem {
        id: base,
        type_: t.kind.stremio_type().into(),
        name: t.name.clone(),
        poster: None,
        background: None,
        logo: None,
        description: Some(format!(
            "From your files ({files} {}). Nitebox couldn't find this title online, so it shows the name from the file.",
            if files == 1 { "video" } else { "videos" }
        )),
        release_info: t.year.map(|y| y.to_string()),
        runtime: None,
        genres: Vec::new(),
        videos,
        imdb_rating: None,
        cast: Vec::new(),
        director: Vec::new(),
        links: Vec::new(),
        trailers: Vec::new(),
    })
}

fn previews(ix: &Index, kind: TitleKind) -> Vec<MetaPreview> {
    ix.titles_by_recent(kind)
        .into_iter()
        .map(|(key, t)| {
            let m = t.matched.as_ref();
            MetaPreview {
                id: ix.title_id(key),
                type_: kind.stremio_type().into(),
                name: t.display_name().to_owned(),
                poster: m.and_then(|m| m.poster.clone()),
                poster_shape: None,
                description: m.and_then(|m| m.description.clone()),
                release_info: m
                    .and_then(|m| m.release_info.clone())
                    .or_else(|| t.year.map(|y| y.to_string())),
                imdb_rating: None,
                genres: Vec::new(),
                background: m.and_then(|m| m.background.clone()),
                logo: None,
                runtime: None,
            }
        })
        .collect()
}

/// Browsable catalogs of the library (only kinds it has).
pub fn catalog_sources() -> Vec<crate::catalog::CatalogSource> {
    let ix = index();
    [
        (TitleKind::Movie, MOVIES_CATALOG, "My movies"),
        (TitleKind::Series, SERIES_CATALOG, "My series"),
    ]
    .into_iter()
    .filter(|(k, _, _)| ix.titles.values().any(|t| t.kind == *k))
    .map(|(k, id, name)| crate::catalog::CatalogSource {
        addon_id: ADDON_ID.into(),
        addon_name: ADDON_NAME.into(),
        type_: k.stremio_type().into(),
        id: id.into(),
        name: name.into(),
        genres: Vec::new(),
        genre_required: false,
        paged: true,
    })
    .collect()
}

/// Home rows for the library: (title, catalog id, first page).
pub fn home_pages() -> Vec<(String, String, CatalogPage)> {
    let ix = index();
    catalog_sources()
        .into_iter()
        .map(|s| {
            let kind = if s.id == MOVIES_CATALOG {
                TitleKind::Movie
            } else {
                TitleKind::Series
            };
            let metas = previews(&ix, kind);
            (
                s.name.clone(),
                s.id.clone(),
                CatalogPage {
                    catalog_id: s.id,
                    catalog_name: Some(s.name),
                    metas,
                },
            )
        })
        .filter(|(_, _, p)| !p.metas.is_empty())
        .collect()
}

/// One Discover / See all page of a library catalog.
pub fn browse(catalog_id: &str, skip: usize) -> Vec<MetaPreview> {
    let kind = if catalog_id == SERIES_CATALOG {
        TitleKind::Series
    } else {
        TitleKind::Movie
    };
    previews(&index(), kind)
        .into_iter()
        .skip(skip)
        .take(PAGE)
        .collect()
}

/// A scan in progress, for the settings line.
static SCANNING: AtomicBool = AtomicBool::new(false);
/// Another scan was asked for while one ran.
static AGAIN: AtomicBool = AtomicBool::new(false);
static PROGRESS: Mutex<String> = Mutex::new(String::new());

fn set_progress(s: impl Into<String>) {
    *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = s.into();
}

pub fn scanning() -> bool {
    SCANNING.load(Ordering::Relaxed)
}

/// One line for Settings: what the library holds, or the scan's progress.
pub fn status() -> String {
    if scanning() {
        let p = PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        return if p.is_empty() {
            "Scanning…".into()
        } else {
            p
        };
    }
    let ix = index();
    let (videos, titles, matched) = ix.counts();
    if ix.scanned_at == 0 {
        return "Not scanned yet".into();
    }
    let mut s = format!(
        "{videos} {} · {titles} {} · {matched} found online",
        if videos == 1 { "video" } else { "videos" },
        if titles == 1 { "title" } else { "titles" },
    );
    if !ix.errors.is_empty() {
        s.push_str(&format!(
            " · {} {} unreachable",
            ix.errors.len(),
            if ix.errors.len() == 1 {
                "folder"
            } else {
                "folders"
            }
        ));
    }
    s
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Search hits as match candidates.
fn candidates(hits: &[mp_search::SearchHit]) -> Vec<mp_localfiles::Candidate> {
    hits.iter()
        .map(|h| mp_localfiles::Candidate {
            id: mp_search::merge::imdb_id(&h.id).unwrap_or(&h.id).to_owned(),
            type_: h.type_.clone(),
            name: h.name.clone(),
            year: h.year(),
            poster: h.poster.clone(),
            background: h.background.clone(),
            description: h.description.clone(),
            release_info: h.release_info.clone(),
        })
        .collect()
}

/// Scan the folders and look up new titles. `full` (Scan now) also
/// retries titles that found nothing before. Returns whether the library
/// changed (the home rows need a reload). A second call while a scan runs
/// makes it run once more at the end.
pub async fn scan(
    engine: &mp_search::SearchEngine,
    addons: &[InstalledAddon],
    full: bool,
    notify: &(dyn Fn() + Send + Sync),
) -> bool {
    if SCANNING.swap(true, Ordering::SeqCst) {
        AGAIN.store(true, Ordering::SeqCst);
        return false;
    }
    let mut changed = false;
    let mut full = full;
    loop {
        changed |= scan_once(engine, addons, full, notify).await;
        if !AGAIN.swap(false, Ordering::SeqCst) {
            break;
        }
        full = false;
    }
    set_progress("");
    SCANNING.store(false, Ordering::SeqCst);
    changed
}

async fn scan_once(
    engine: &mp_search::SearchEngine,
    addons: &[InstalledAddon],
    full: bool,
    notify: &(dyn Fn() + Send + Sync),
) -> bool {
    use futures_util::StreamExt;
    let list = folders();
    let prev = (*index()).clone();
    set_progress("Looking for videos…");
    let report = tokio::task::spawn_blocking(move || {
        mp_localfiles::scan(&list, &prev, unix_now(), &|| false)
    })
    .await;
    let Ok(report) = report else {
        return false;
    };
    let before = index();
    let mut ix = report.index;
    let mut changed =
        report.added > 0 || report.removed > 0 || ix.titles.len() != before.titles.len();
    tracing::info!(
        files = ix.files.len(),
        added = report.added,
        removed = report.removed,
        "local library scanned"
    );
    store(ix.clone());
    notify();

    // Look up the titles not matched yet, a few at a time.
    let keys = ix.to_look_up(full);
    let total = keys.len();
    if total == 0 {
        return changed;
    }
    let jobs: Vec<(String, mp_localfiles::Title)> = keys
        .into_iter()
        .filter_map(|k| {
            let t = ix.titles.get(&k)?.clone();
            Some((k, t))
        })
        .collect();
    let mut done = 0usize;
    let mut results = futures_util::stream::iter(jobs)
        .map(|(key, title)| async move {
            let query = match title.year {
                Some(y) => format!("{} {y}", title.name),
                None => title.name.clone(),
            };
            let hits = engine.search(addons, &query, |_| {}).await;
            let outcome = match hits {
                // Nothing could be asked (offline, no search source): try
                // again on the next scan.
                Some(r) if r.sources == 0 || (r.hits.is_empty() && r.errors.len() >= r.sources) => {
                    Err(())
                }
                Some(r) => Ok(mp_localfiles::choose(&title, &candidates(&r.hits))),
                None => Ok(None),
            };
            (key, outcome)
        })
        .buffer_unordered(LOOKUPS);
    while let Some((key, outcome)) = results.next().await {
        done += 1;
        set_progress(format!("Finding titles online… {done} of {total}"));
        notify();
        let Some(t) = ix.titles.get_mut(&key) else {
            continue;
        };
        match outcome {
            Ok(Some(m)) => {
                t.matched = Some(m);
                t.lookup = Lookup::Found;
                changed = true;
            }
            Ok(None) => t.lookup = Lookup::NotFound,
            Err(()) => t.lookup = Lookup::Failed,
        }
        // Save now and then, so a long first scan shows progress.
        if done.is_multiple_of(25) {
            store(ix.clone());
        }
    }
    store(ix);
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_streams_go_first() {
        let mut v = vec![("a", 1), (ADDON_ID, 2), ("b", 3), (ADDON_ID, 4)];
        local_first(&mut v, |x| x.0);
        assert_eq!(v.iter().map(|x| x.1).collect::<Vec<_>>(), vec![2, 4, 1, 3]);
    }
}
