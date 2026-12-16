//! Fan a query out to every searchable catalog and TMDB, merging as
//! results arrive.

use crate::merge::{Candidate, Group, Merger, SearchHit};
use crate::query::Query;
use crate::tmdb::TmdbSearch;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use mp_addons::{Aggregator, InstalledAddon};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Finished searches are reused for this long.
pub const CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const CACHE_ENTRIES: usize = 32;
/// Per-source time limit. Slow add-ons don't hold back the others, since
/// results show as each source answers.
pub const SOURCE_TIMEOUT: Duration = Duration::from_secs(8);
/// Source name used for TMDB results.
pub const TMDB_SOURCE: &str = "TMDB";

/// One searchable catalog of one add-on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchTarget {
    /// Index in the user's add-on list; earlier add-ons rank first.
    pub addon_index: usize,
    pub addon_name: String,
    pub type_: String,
    pub catalog_id: String,
}

/// Every enabled catalog that accepts `search` and needs nothing else.
pub fn search_targets(addons: &[InstalledAddon]) -> Vec<SearchTarget> {
    let mut out = Vec::new();
    for (addon_index, addon) in addons.iter().enumerate().filter(|(_, a)| a.enabled) {
        for cat in &addon.manifest.catalogs {
            let searchable = cat.extra.iter().any(|e| e.name == "search");
            let needs_other = cat
                .extra
                .iter()
                .any(|e| e.is_required && e.name != "search");
            if searchable && !needs_other {
                out.push(SearchTarget {
                    addon_index,
                    addon_name: addon.manifest.name.clone(),
                    type_: cat.type_.clone(),
                    catalog_id: cat.id.clone(),
                });
            }
        }
    }
    out
}

/// The state of one search, complete or still arriving.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchResults {
    /// The query as typed (normalised).
    pub query: String,
    /// All hits, best first.
    pub hits: Vec<SearchHit>,
    /// Sources still being waited for.
    pub pending: usize,
    /// Number of sources asked.
    pub sources: usize,
    /// One line per source that failed, e.g. "Cinemeta: timed out".
    pub errors: Vec<String>,
    /// Served from the in-memory cache.
    pub cached: bool,
}

impl SearchResults {
    pub fn is_complete(&self) -> bool {
        self.pending == 0
    }

    /// Hits in display rows: Movies, Series, then More; empty rows left out.
    pub fn groups(&self) -> Vec<(Group, Vec<&SearchHit>)> {
        [Group::Movies, Group::Series, Group::Other]
            .into_iter()
            .map(|g| (g, self.hits.iter().filter(|h| h.group() == g).collect()))
            .filter(|(_, v): &(Group, Vec<&SearchHit>)| !v.is_empty())
            .collect()
    }

    /// Whether nothing can be searched at all (no searchable add-on, no
    /// TMDB key), so the UI can say how to fix it.
    pub fn no_sources(&self) -> bool {
        self.sources == 0
    }
}

type SourceFuture<'a> = Pin<Box<dyn Future<Output = SourceOutcome> + Send + 'a>>;

struct SourceOutcome {
    name: String,
    rank: usize,
    result: Result<Vec<Candidate>, String>,
}

pub struct SearchEngine {
    aggregator: Aggregator,
    tmdb: Option<TmdbSearch>,
    cache: Mutex<VecDeque<(String, Instant, SearchResults)>>,
}

impl SearchEngine {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            aggregator: Aggregator::new(http).with_timeout(SOURCE_TIMEOUT),
            tmdb: None,
            cache: Mutex::default(),
        }
    }

    /// Use a configured aggregator, e.g. one sharing the disk cache.
    pub fn with_aggregator(mut self, aggregator: Aggregator) -> Self {
        self.aggregator = aggregator;
        self
    }

    /// Also search TMDB. Clears cached results, which lacked TMDB.
    pub fn set_tmdb(&mut self, tmdb: Option<TmdbSearch>) {
        self.tmdb = tmdb;
        self.clear_cache();
    }

    pub fn clear_cache(&self) {
        if let Ok(mut c) = self.cache.lock() {
            c.clear();
        }
    }

    fn cache_key(&self, query: &Query, addons: &[InstalledAddon]) -> String {
        let mut key = query.key();
        for a in addons.iter().filter(|a| a.enabled) {
            key.push('|');
            key.push_str(&a.transport_url);
            key.push('@');
            key.push_str(&a.manifest.version);
        }
        if let Some(t) = &self.tmdb {
            key.push('|');
            key.push_str(&t.fingerprint());
        }
        key
    }

    fn cached(&self, key: &str) -> Option<SearchResults> {
        let mut cache = self.cache.lock().ok()?;
        cache.retain(|(_, at, _)| at.elapsed() < CACHE_TTL);
        cache.iter().find(|(k, _, _)| k == key).map(|(_, _, r)| {
            let mut r = r.clone();
            r.cached = true;
            r
        })
    }

    fn remember(&self, key: String, results: &SearchResults) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.retain(|(k, _, _)| *k != key);
            cache.push_front((key, Instant::now(), results.clone()));
            cache.truncate(CACHE_ENTRIES);
        }
    }

    /// Search everything. `on_update` is called with the merged results
    /// each time a source answers (and once at the start), so the UI can
    /// show results as they come in. Returns `None` when the query is too
    /// short to search.
    ///
    /// Dropping the future cancels the search; callers drop stale searches
    /// when the user keeps typing.
    pub async fn search(
        &self,
        addons: &[InstalledAddon],
        raw_query: &str,
        mut on_update: impl FnMut(&SearchResults),
    ) -> Option<SearchResults> {
        let query = Query::parse(raw_query)?;
        let key = self.cache_key(&query, addons);
        if let Some(hit) = self.cached(&key) {
            on_update(&hit);
            return Some(hit);
        }

        let mut pending: FuturesUnordered<SourceFuture<'_>> = FuturesUnordered::new();
        for t in search_targets(addons) {
            let addon = &addons[t.addon_index];
            let q = query.text.clone();
            let aggregator = &self.aggregator;
            pending.push(Box::pin(async move {
                let extra = [("search", q.as_str())];
                let got = aggregator
                    .catalogs(
                        std::slice::from_ref(addon),
                        &t.type_,
                        Some(&t.catalog_id),
                        &extra,
                    )
                    .await;
                let result = match (got.results.into_iter().next(), got.errors.first()) {
                    (Some(page), _) => Ok(page
                        .value
                        .metas
                        .into_iter()
                        .enumerate()
                        .map(|(position, meta)| Candidate {
                            meta,
                            imdb_id: None,
                            position,
                        })
                        .collect()),
                    (None, Some(e)) => Err(e.kind.to_string()),
                    (None, None) => Ok(Vec::new()),
                };
                SourceOutcome {
                    name: t.addon_name,
                    rank: t.addon_index,
                    result,
                }
            }));
        }
        if let Some(tmdb) = &self.tmdb {
            let q = query.text.clone();
            let rank = addons.len();
            pending.push(Box::pin(async move {
                SourceOutcome {
                    name: TMDB_SOURCE.to_owned(),
                    rank,
                    result: tmdb.search(&q).await,
                }
            }));
        }

        let mut results = SearchResults {
            query: query.text.clone(),
            pending: pending.len(),
            sources: pending.len(),
            ..Default::default()
        };
        on_update(&results);
        let mut merger = Merger::new();
        let mut any_ok = false;
        while let Some(outcome) = pending.next().await {
            results.pending -= 1;
            match outcome.result {
                Ok(cands) => {
                    any_ok = true;
                    merger.add(&query, &outcome.name, outcome.rank, cands);
                    results.hits = merger.ranked();
                }
                Err(e) => {
                    tracing::debug!(source = %outcome.name, error = %e, "search source failed");
                    results.errors.push(format!("{}: {e}", outcome.name));
                }
            }
            on_update(&results);
        }
        // Results with every source failing (e.g. offline) are not kept.
        if any_ok {
            self.remember(key, &results);
        }
        Some(results)
    }
}
