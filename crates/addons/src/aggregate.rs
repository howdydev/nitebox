//! Fan-out requests across every enabled add-on that supports a resource.
//!
//! Each add-on is queried in parallel with its own timeout. Results are
//! tagged with the add-on that produced them and returned in the user's
//! add-on order; failures are collected per add-on and never fail the
//! whole request.

use crate::cache::{Freshness, ResponseCache, unix_now};
use crate::client::{AddonClient, AddonError, resource_path};
use crate::manager::InstalledAddon;
use crate::models::*;
use futures_util::future::join_all;
use serde::de::DeserializeOwned;
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// A value produced by one add-on.
#[derive(Debug, Clone, PartialEq)]
pub struct Tagged<T> {
    pub addon_id: String,
    pub addon_name: String,
    pub value: T,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailureKind {
    Timeout(Duration),
    Request(String),
}

impl fmt::Display for FailureKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FailureKind::Timeout(d) => write!(f, "timed out after {} ms", d.as_millis()),
            FailureKind::Request(e) => f.write_str(e),
        }
    }
}

/// One add-on that failed to answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddonFailure {
    pub addon_id: String,
    pub addon_name: String,
    /// What was asked, e.g. `catalog/movie/top`.
    pub request: String,
    pub kind: FailureKind,
}

impl fmt::Display for AddonFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}): {}", self.addon_id, self.request, self.kind)
    }
}

/// Results and per-add-on errors of one aggregated request.
#[derive(Debug, Clone, PartialEq)]
pub struct Aggregated<T> {
    pub results: Vec<Tagged<T>>,
    pub errors: Vec<AddonFailure>,
}

impl<T> Default for Aggregated<T> {
    fn default() -> Self {
        Self {
            results: Vec::new(),
            errors: Vec::new(),
        }
    }
}

/// One page of one catalog.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogPage {
    pub catalog_id: String,
    pub catalog_name: Option<String>,
    pub metas: Vec<MetaPreview>,
}

/// A stream together with the add-on that returned it.
#[derive(Debug, Clone, PartialEq)]
pub struct AddonStream {
    pub addon_id: String,
    pub addon_name: String,
    pub stream: Stream,
}

impl Aggregated<Vec<Stream>> {
    /// Flatten into one list, add-on order first, then each add-on's order.
    pub fn flatten_streams(&self) -> Vec<AddonStream> {
        self.results
            .iter()
            .flat_map(|t| {
                t.value.iter().map(|s| AddonStream {
                    addon_id: t.addon_id.clone(),
                    addon_name: t.addon_name.clone(),
                    stream: s.clone(),
                })
            })
            .collect()
    }
}

#[derive(Debug, Clone)]
pub struct Aggregator {
    http: reqwest::Client,
    timeout: Duration,
    cache: Option<Arc<ResponseCache>>,
}

struct Job {
    addon_id: String,
    addon_name: String,
    request: String,
    client: Result<AddonClient, AddonError>,
    resource: &'static str,
    path: String,
}

impl Aggregator {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            timeout: DEFAULT_TIMEOUT,
            cache: None,
        }
    }

    /// Per-add-on timeout (default 5 s).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_cache(mut self, cache: ResponseCache) -> Self {
        self.cache = Some(Arc::new(cache));
        self
    }

    fn job(
        &self,
        addon: &InstalledAddon,
        resource: &'static str,
        type_: &str,
        id: &str,
        extra: &[(&str, &str)],
    ) -> Job {
        let path = resource_path(resource, type_, id, Some(extra));
        Job {
            addon_id: addon.manifest.id.clone(),
            addon_name: addon.manifest.name.clone(),
            request: path.trim_end_matches(".json").to_owned(),
            client: addon.client(self.http.clone()),
            resource,
            path,
        }
    }

    /// Run all jobs concurrently and split successes from failures.
    async fn run<T, U, F, Fut>(&self, jobs: Vec<(Job, F)>) -> Aggregated<U>
    where
        T: DeserializeOwned,
        F: FnOnce(T) -> Fut,
        Fut: Future<Output = U>,
    {
        let timeout = self.timeout;
        let cache = self.cache.clone();
        let futs = jobs.into_iter().map(|(job, map)| {
            let cache = cache.clone();
            async move {
                let outcome = match &job.client {
                    Ok(client) => {
                        let fetch =
                            fetch_cached::<T>(client, cache.as_deref(), job.resource, &job.path);
                        match tokio::time::timeout(timeout, fetch).await {
                            Ok(Ok(v)) => Ok(map(v).await),
                            Ok(Err(e)) => Err(FailureKind::Request(e.to_string())),
                            Err(_) => Err(FailureKind::Timeout(timeout)),
                        }
                    }
                    Err(e) => Err(FailureKind::Request(e.to_string())),
                };
                (job, outcome)
            }
        });
        let mut out = Aggregated::default();
        for (job, outcome) in join_all(futs).await {
            match outcome {
                Ok(value) => out.results.push(Tagged {
                    addon_id: job.addon_id,
                    addon_name: job.addon_name,
                    value,
                }),
                Err(kind) => {
                    tracing::debug!(addon = %job.addon_id, request = %job.request, error = %kind, "add-on failed");
                    out.errors.push(AddonFailure {
                        addon_id: job.addon_id,
                        addon_name: job.addon_name,
                        request: job.request,
                        kind,
                    })
                }
            }
        }
        out
    }

    /// Query catalogs of `type_`.
    ///
    /// With `catalog_id`, only catalogs with that id are queried; without,
    /// every catalog of the type whose required extras are satisfied. A
    /// catalog is skipped when `extra` names a property it does not declare.
    pub async fn catalogs(
        &self,
        addons: &[InstalledAddon],
        type_: &str,
        catalog_id: Option<&str>,
        extra: &[(&str, &str)],
    ) -> Aggregated<CatalogPage> {
        let mut jobs = Vec::new();
        for addon in addons
            .iter()
            .filter(|a| a.enabled && a.manifest.supports("catalog", type_, None))
        {
            for cat in addon.manifest.catalogs.iter().filter(|c| c.type_ == type_) {
                if catalog_id.is_some_and(|id| id != cat.id) || !extras_match(cat, extra) {
                    continue;
                }
                let mut job = self.job(addon, "catalog", type_, &cat.id, extra);
                job.request = format!("catalog/{type_}/{}", cat.id);
                let (cid, cname) = (cat.id.clone(), cat.name.clone());
                jobs.push((job, move |r: CatalogResponse| async move {
                    CatalogPage {
                        catalog_id: cid,
                        catalog_name: cname,
                        metas: r.metas,
                    }
                }));
            }
        }
        self.run(jobs).await
    }

    /// Meta for one item from every add-on that can describe it.
    pub async fn meta(
        &self,
        addons: &[InstalledAddon],
        type_: &str,
        id: &str,
    ) -> Aggregated<MetaItem> {
        let jobs = self
            .supporting(addons, "meta", type_, id)
            .map(|a| {
                (
                    self.job(a, "meta", type_, id, &[]),
                    |r: MetaResponse| async move { r.meta },
                )
            })
            .collect();
        self.run(jobs).await
    }

    /// Streams for one item from every add-on that offers them.
    pub async fn streams(
        &self,
        addons: &[InstalledAddon],
        type_: &str,
        id: &str,
    ) -> Aggregated<Vec<Stream>> {
        let jobs = self
            .supporting(addons, "stream", type_, id)
            .map(|a| {
                (
                    self.job(a, "stream", type_, id, &[]),
                    |r: StreamResponse| async move { r.streams },
                )
            })
            .collect();
        self.run(jobs).await
    }

    /// Subtitles for one item. `extra` may carry e.g. `videoHash`, `videoSize`.
    pub async fn subtitles(
        &self,
        addons: &[InstalledAddon],
        type_: &str,
        id: &str,
        extra: &[(&str, &str)],
    ) -> Aggregated<Vec<Subtitle>> {
        let jobs = self
            .supporting(addons, "subtitles", type_, id)
            .map(|a| {
                (
                    self.job(a, "subtitles", type_, id, extra),
                    |r: SubtitlesResponse| async move { r.subtitles },
                )
            })
            .collect();
        self.run(jobs).await
    }

    fn supporting<'a>(
        &self,
        addons: &'a [InstalledAddon],
        resource: &'a str,
        type_: &'a str,
        id: &'a str,
    ) -> impl Iterator<Item = &'a InstalledAddon> + 'a {
        addons
            .iter()
            .filter(move |a| a.enabled && a.manifest.supports(resource, type_, Some(id)))
    }
}

fn extras_match(cat: &ManifestCatalog, extra: &[(&str, &str)]) -> bool {
    let all_known = extra
        .iter()
        .all(|(k, _)| cat.extra.iter().any(|e| e.name == *k));
    let required_given = cat
        .extra
        .iter()
        .filter(|e| e.is_required)
        .all(|e| extra.iter().any(|(k, _)| *k == e.name));
    all_known && required_given
}

/// GET with the response cache in front, if there is one.
async fn fetch_cached<T: DeserializeOwned>(
    client: &AddonClient,
    cache: Option<&ResponseCache>,
    resource: &str,
    path: &str,
) -> Result<T, AddonError> {
    let Some(cache) = cache else {
        return Ok(serde_json::from_slice(&client.get_bytes(path).await?)?);
    };
    let url = client.url_for(path)?.to_string();
    let cached = cache.load(&url);
    let freshness = cached.as_ref().map(|e| e.freshness(unix_now()));
    if let (Some(entry), Some(Freshness::Fresh | Freshness::StaleRevalidate)) = (&cached, freshness)
        && let Ok(v) = serde_json::from_value::<T>(entry.body.clone())
    {
        if freshness == Some(Freshness::StaleRevalidate) {
            spawn_revalidate(
                client.clone(),
                cache.clone(),
                resource.to_owned(),
                path.to_owned(),
                url,
            );
        }
        return Ok(v);
    }
    match client.get_bytes(path).await {
        Ok(body) => {
            let value = serde_json::from_slice(&body)?;
            cache.store(&url, resource, &body, unix_now());
            Ok(value)
        }
        Err(e) => match (cached, freshness) {
            (Some(entry), Some(Freshness::StaleIfError)) => {
                tracing::debug!(%url, error = %e, "serving stale response after error");
                serde_json::from_value(entry.body).map_err(|_| e)
            }
            _ => Err(e),
        },
    }
}

fn spawn_revalidate(
    client: AddonClient,
    cache: ResponseCache,
    resource: String,
    path: String,
    url: String,
) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            if let Ok(body) = client.get_bytes(&path).await {
                cache.store(&url, &resource, &body, unix_now());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat(extra: &[(&str, bool)]) -> ManifestCatalog {
        ManifestCatalog {
            type_: "movie".into(),
            id: "c".into(),
            name: None,
            extra: extra
                .iter()
                .map(|(n, r)| CatalogExtra {
                    name: (*n).into(),
                    is_required: *r,
                    options: None,
                    options_limit: None,
                })
                .collect(),
        }
    }

    #[test]
    fn extras_matching() {
        assert!(extras_match(&cat(&[]), &[]));
        assert!(!extras_match(&cat(&[]), &[("search", "x")]));
        assert!(extras_match(&cat(&[("search", false)]), &[]));
        assert!(extras_match(&cat(&[("search", false)]), &[("search", "x")]));
        assert!(!extras_match(&cat(&[("search", true)]), &[]));
        assert!(extras_match(
            &cat(&[("search", true), ("skip", false)]),
            &[("search", "x"), ("skip", "20")]
        ));
    }
}
