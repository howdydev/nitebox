//! The saved library: every video found, the titles they belong to, and
//! what each title matched.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Ids of titles that matched nothing start with this, e.g.
/// `local:movie:big-buck-bunny` or `local:series:the-office` (an episode:
/// `local:series:the-office:2:3`).
pub const LOCAL_PREFIX: &str = "local:";

const VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TitleKind {
    Movie,
    Series,
}

impl TitleKind {
    /// Add-on type: "movie" or "series".
    pub fn stremio_type(self) -> &'static str {
        match self {
            TitleKind::Movie => "movie",
            TitleKind::Series => "series",
        }
    }
}

/// What a title matched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Match {
    /// IMDb id, e.g. `tt1375666`.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub release_info: Option<String>,
}

/// Where the lookup of a title stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Lookup {
    /// Not looked up yet.
    #[default]
    Pending,
    Found,
    /// Looked up, nothing fitted. Tried again only on a manual scan.
    NotFound,
    /// The lookup failed (offline...). Tried again on every scan.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Title {
    pub kind: TitleKind,
    /// As parsed from the file names.
    pub name: String,
    #[serde(default)]
    pub year: Option<u16>,
    #[serde(default)]
    pub lookup: Lookup,
    #[serde(default)]
    pub matched: Option<Match>,
}

impl Title {
    /// The name to show: the match's, else the parsed one.
    pub fn display_name(&self) -> &str {
        self.matched.as_ref().map_or(&self.name, |m| &m.name)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
    /// Modification time, unix seconds.
    pub modified: u64,
    /// When the file was first found, unix seconds.
    pub added: u64,
    /// Key of its title in [`Index::titles`].
    pub title: String,
    #[serde(default)]
    pub season: Option<u32>,
    #[serde(default)]
    pub episode: Option<u32>,
}

impl FileEntry {
    pub fn file_name(&self) -> &str {
        self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Index {
    pub version: u32,
    pub files: Vec<FileEntry>,
    /// By key: `movie:<slug>` or `series:<slug>`.
    pub titles: BTreeMap<String, Title>,
    /// Last finished scan, unix seconds (0: never).
    #[serde(default)]
    pub scanned_at: u64,
    /// Folders that could not be read on the last scan, with why.
    #[serde(default)]
    pub errors: Vec<String>,
}

impl Default for Index {
    fn default() -> Self {
        Self {
            version: VERSION,
            files: Vec::new(),
            titles: BTreeMap::new(),
            scanned_at: 0,
            errors: Vec::new(),
        }
    }
}

/// Lowercase ASCII words joined by '-', e.g. "the-office-us".
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// Key of a title. Movies keep the year apart (remakes); series don't
/// (their file names rarely carry one).
pub fn title_key(kind: TitleKind, name: &str, year: Option<u16>) -> String {
    match (kind, year) {
        (TitleKind::Movie, Some(y)) => format!("movie:{}-{y}", slug(name)),
        (TitleKind::Movie, None) => format!("movie:{}", slug(name)),
        (TitleKind::Series, _) => format!("series:{}", slug(name)),
    }
}

impl Index {
    /// Read the saved index; empty when missing or unreadable.
    pub fn load(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!("local library index unreadable, starting over: {e}");
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    /// Write atomically (temp file, then rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(self)?)?;
        std::fs::rename(tmp, path)
    }

    /// The id a title is opened with: its IMDb id, else `local:<key>`.
    pub fn title_id(&self, key: &str) -> String {
        match self.titles.get(key).and_then(|t| t.matched.as_ref()) {
            Some(m) => m.id.clone(),
            None => format!("{LOCAL_PREFIX}{key}"),
        }
    }

    /// The title of a `local:` id (series episodes ids too).
    pub fn local_title(&self, id: &str) -> Option<(&str, &Title)> {
        let rest = id.strip_prefix(LOCAL_PREFIX)?;
        let mut parts = rest.splitn(3, ':');
        let key = format!("{}:{}", parts.next()?, parts.next()?);
        self.titles
            .get_key_value(&key)
            .map(|(k, t)| (k.as_str(), t))
    }

    /// Keys of the titles opened with `id` (an IMDb or a `local:` id).
    fn keys_for(&self, id: &str) -> Vec<&str> {
        if id.starts_with(LOCAL_PREFIX) {
            return self
                .local_title(id)
                .map(|(k, _)| vec![k])
                .unwrap_or_default();
        }
        self.titles
            .iter()
            .filter(|(_, t)| t.matched.as_ref().is_some_and(|m| m.id == id))
            .map(|(k, _)| k.as_str())
            .collect()
    }

    /// Whether any file belongs to the title (or episode) `id`.
    pub fn has(&self, id: &str) -> bool {
        let base = base_id(id);
        !self.keys_for(base).is_empty()
    }

    /// The files of a movie (`video_id` = its id) or an episode
    /// (`<id>:<season>:<episode>`), biggest first.
    pub fn files_for(&self, type_: &str, video_id: &str) -> Vec<&FileEntry> {
        let (base, ep) = split_episode(video_id);
        let keys = self.keys_for(base);
        if keys.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<&FileEntry> = self
            .files
            .iter()
            .filter(|f| keys.contains(&f.title.as_str()))
            .filter(|f| match (type_, ep) {
                ("movie", _) => f.season.is_none(),
                (_, Some((s, e))) => f.season == Some(s) && f.episode == Some(e),
                _ => false,
            })
            .collect();
        out.sort_by_key(|f| std::cmp::Reverse(f.size));
        out
    }

    /// A series' episodes: (season, episode, file), sorted, one per episode.
    pub fn episodes(&self, key: &str) -> Vec<(u32, u32, &FileEntry)> {
        let mut eps: Vec<(u32, u32, &FileEntry)> = self
            .files
            .iter()
            .filter(|f| f.title == key)
            .filter_map(|f| Some((f.season?, f.episode?, f)))
            .collect();
        eps.sort_by(|a, b| (a.0, a.1, b.2.size).cmp(&(b.0, b.1, a.2.size)));
        eps.dedup_by_key(|e| (e.0, e.1));
        eps
    }

    /// Titles of a kind, newest file first, one per opened id (two folders
    /// with the same film show once).
    pub fn titles_by_recent(&self, kind: TitleKind) -> Vec<(&str, &Title)> {
        let mut newest: BTreeMap<&str, u64> = BTreeMap::new();
        for f in &self.files {
            let e = newest.entry(f.title.as_str()).or_default();
            *e = (*e).max(f.added.max(f.modified));
        }
        let mut list: Vec<(&str, &Title, u64)> = self
            .titles
            .iter()
            .filter(|(_, t)| t.kind == kind)
            .filter_map(|(k, t)| Some((k.as_str(), t, *newest.get(k.as_str())?)))
            .collect();
        list.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.name.cmp(&b.1.name)));
        let mut seen = std::collections::HashSet::new();
        list.into_iter()
            .filter(|(k, _, _)| seen.insert(self.title_id(k)))
            .map(|(k, t, _)| (k, t))
            .collect()
    }

    /// Titles to look up: never tried, failed before, and (when `retry_all`)
    /// the ones that found nothing.
    pub fn to_look_up(&self, retry_all: bool) -> Vec<String> {
        self.titles
            .iter()
            .filter(|(_, t)| match t.lookup {
                Lookup::Pending | Lookup::Failed => true,
                Lookup::NotFound => retry_all,
                Lookup::Found => false,
            })
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// Counts for the settings line: (videos, titles, matched titles).
    pub fn counts(&self) -> (usize, usize, usize) {
        let matched = self.titles.values().filter(|t| t.matched.is_some()).count();
        (self.files.len(), self.titles.len(), matched)
    }
}

/// `tt1:2:3` -> `tt1`, `local:series:x:2:3` -> `local:series:x`.
pub fn base_id(id: &str) -> &str {
    split_episode(id).0
}

/// Split `<id>:<season>:<episode>` (when the last two parts are numbers).
pub fn split_episode(video_id: &str) -> (&str, Option<(u32, u32)>) {
    let mut it = video_id.rsplitn(3, ':');
    let (e, s, base) = (it.next(), it.next(), it.next());
    if let (Some(e), Some(s), Some(base)) = (e, s, base)
        && let (Ok(e), Ok(s)) = (e.parse(), s.parse())
    {
        return (base, Some((s, e)));
    }
    (video_id, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, title: &str, ep: Option<(u32, u32)>, size: u64) -> FileEntry {
        FileEntry {
            path: path.into(),
            size,
            modified: 1,
            added: 1,
            title: title.into(),
            season: ep.map(|e| e.0),
            episode: ep.map(|e| e.1),
        }
    }

    fn index() -> Index {
        let mut ix = Index::default();
        ix.titles.insert(
            "movie:inception-2010".into(),
            Title {
                kind: TitleKind::Movie,
                name: "Inception".into(),
                year: Some(2010),
                lookup: Lookup::Found,
                matched: Some(Match {
                    id: "tt1375666".into(),
                    name: "Inception".into(),
                    poster: None,
                    background: None,
                    description: None,
                    release_info: Some("2010".into()),
                }),
            },
        );
        ix.titles.insert(
            "series:home-movies".into(),
            Title {
                kind: TitleKind::Series,
                name: "Home Movies".into(),
                year: None,
                lookup: Lookup::NotFound,
                matched: None,
            },
        );
        ix.files = vec![
            file("/m/Inception.mkv", "movie:inception-2010", None, 10),
            file("/m/Inception.4k.mkv", "movie:inception-2010", None, 50),
            file("/t/hm.S01E02.mkv", "series:home-movies", Some((1, 2)), 5),
            file("/t/hm.S01E01.mkv", "series:home-movies", Some((1, 1)), 5),
        ];
        ix
    }

    #[test]
    fn slugs_and_keys() {
        assert_eq!(slug("The Office (US)!"), "the-office-us");
        assert_eq!(
            title_key(TitleKind::Movie, "Inception", Some(2010)),
            "movie:inception-2010"
        );
        assert_eq!(
            title_key(TitleKind::Series, "Dr Who", Some(2005)),
            "series:dr-who"
        );
    }

    #[test]
    fn episode_ids_split() {
        assert_eq!(split_episode("tt1:2:3"), ("tt1", Some((2, 3))));
        assert_eq!(
            split_episode("local:series:x:2:3"),
            ("local:series:x", Some((2, 3)))
        );
        assert_eq!(split_episode("local:movie:x"), ("local:movie:x", None));
        assert_eq!(split_episode("tt1"), ("tt1", None));
    }

    #[test]
    fn files_by_imdb_and_local_ids() {
        let ix = index();
        let m = ix.files_for("movie", "tt1375666");
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].size, 50, "biggest first");
        assert!(ix.has("tt1375666"));
        assert!(!ix.has("tt0000001"));
        let id = ix.title_id("series:home-movies");
        assert_eq!(id, "local:series:home-movies");
        let e = ix.files_for("series", &format!("{id}:1:2"));
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].file_name(), "hm.S01E02.mkv");
        assert!(ix.has(&format!("{id}:1:2")));
        assert_eq!(ix.episodes("series:home-movies").len(), 2);
        assert_eq!(ix.episodes("series:home-movies")[0].1, 1);
    }

    #[test]
    fn lookups_to_retry() {
        let ix = index();
        assert!(ix.to_look_up(false).is_empty());
        assert_eq!(ix.to_look_up(true), vec!["series:home-movies".to_owned()]);
    }

    #[test]
    fn saves_and_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.json");
        let ix = index();
        ix.save(&path).unwrap();
        assert_eq!(Index::load(&path), ix);
        assert_eq!(Index::load(&dir.path().join("none.json")), Index::default());
    }
}
