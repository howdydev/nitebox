//! Recent searches, newest first, saved as a small JSON file.

use crate::query::Query;
use std::path::PathBuf;

pub const MAX_RECENT: usize = 10;

#[derive(Debug, Clone)]
pub struct RecentSearches {
    path: Option<PathBuf>,
    items: Vec<String>,
}

impl RecentSearches {
    /// Load from `path`; a missing or broken file starts empty.
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let items = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok())
            .unwrap_or_default();
        let mut me = Self {
            path: Some(path),
            items: Vec::new(),
        };
        for q in items.into_iter().rev() {
            me.insert(&q);
        }
        me
    }

    /// Not saved anywhere (tests, mock mode).
    pub fn in_memory() -> Self {
        Self {
            path: None,
            items: Vec::new(),
        }
    }

    pub fn items(&self) -> &[String] {
        &self.items
    }

    /// Remember a query the user acted on (opened a result or pressed
    /// Enter). Repeats move to the top; case and spacing don't count.
    pub fn push(&mut self, raw: &str) {
        if self.insert(raw) {
            self.save();
        }
    }

    pub fn remove(&mut self, raw: &str) {
        let key = Query::parse(raw).map(|q| q.key());
        let before = self.items.len();
        self.items
            .retain(|i| Query::parse(i).map(|q| q.key()) != key);
        if self.items.len() != before {
            self.save();
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.save();
    }

    fn insert(&mut self, raw: &str) -> bool {
        let Some(q) = Query::parse(raw) else {
            return false;
        };
        let key = q.key();
        self.items
            .retain(|i| Query::parse(i).map(|p| p.key()).as_ref() != Some(&key));
        self.items.insert(0, q.text);
        self.items.truncate(MAX_RECENT);
        true
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("json.tmp");
        let ok = serde_json::to_vec_pretty(&self.items)
            .ok()
            .and_then(|b| std::fs::write(&tmp, b).ok())
            .and_then(|_| std::fs::rename(&tmp, path).ok());
        if ok.is_none() {
            tracing::warn!(path = %path.display(), "could not save recent searches");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_first_deduped_capped_and_persisted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("search").join("recent.json");
        let mut r = RecentSearches::load(&path);
        assert!(r.items().is_empty());
        r.push("matrix");
        r.push("  dune ");
        r.push("x");
        r.push("MATRIX ");
        r.push("Matrix");
        assert_eq!(r.items(), ["Matrix", "dune"]);
        for i in 0..20 {
            r.push(&format!("query {i}"));
        }
        assert_eq!(r.items().len(), MAX_RECENT);
        assert_eq!(r.items()[0], "query 19");

        let again = RecentSearches::load(&path);
        assert_eq!(again.items(), r.items());

        r.remove("QUERY 19");
        assert_eq!(r.items()[0], "query 18");
        r.clear();
        assert!(RecentSearches::load(&path).items().is_empty());
    }
}
