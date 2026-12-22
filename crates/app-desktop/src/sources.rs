//! Background worker for everything that touches the network: the add-on
//! list, catalog rows and artwork. It runs its own tokio runtime on a
//! separate thread; the UI thread sends [`Request`]s and polls [`Event`]s, so
//! no network I/O or image decoding ever happens on the UI thread.

use crate::catalog::{self, Catalog, CatalogSource, ContinueEntry};
use crate::detail::StreamRow;
use futures_util::StreamExt;
use mp_core::addons::{
    AddonManager, Aggregator, CachePolicy, CatalogPage, MetaItem, OnDuplicate, RankingConfig,
    ResponseCache, StreamSource,
};
use mp_core::library::Library;
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::path::PathBuf;
use std::sync::mpsc;

/// Poster pixel size (2:3) at 1080p; cards are at most ~260 px wide there.
pub const POSTER_SIZE: (u32, u32) = (300, 450);
/// Backdrops are shown full-bleed under heavy scrims; 1280 px is plenty.
pub const BACKDROP_SIZE: (u32, u32) = (1280, 720);
/// Physical pixels per "TV pixel" of the layout (1.0 for a 1080p window at
/// 100 % scaling, 2.0 for 4K at 200 %), as f32 bits. The UI keeps it current
/// so artwork is decoded sharp on high-DPI screens instead of upscaled.
static ART_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

pub fn set_art_scale(k: f32) {
    ART_SCALE.store(
        k.clamp(0.5, 4.0).to_bits(),
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// `base` scaled for the current screen, never below `base` (small windows
/// still get full-quality art) and capped at 2x.
pub fn scaled(base: (u32, u32)) -> (u32, u32) {
    let k = f32::from_bits(ART_SCALE.load(std::sync::atomic::Ordering::Relaxed)).clamp(1.0, 2.0);
    (
        (base.0 as f32 * k).round() as u32,
        (base.1 as f32 * k).round() as u32,
    )
}

/// Posters downloaded at once.
const POSTER_CONCURRENCY: usize = 8;

pub enum Request {
    /// Load the add-on list and build the home rows.
    LoadHome,
    /// Install an add-on by manifest URL, then reload the home rows.
    Install(String),
    /// Fetch a backdrop for an item.
    Backdrop {
        item: u32,
        key: ItemKey,
        url: String,
    },
    /// Full meta (description, episodes) for the detail page.
    Meta {
        item: u32,
        type_: String,
        id: String,
    },
    /// Ranked streams for a movie (`key` None) or an episode (`key` = video id).
    Streams {
        item: u32,
        key: Option<String>,
        type_: String,
        id: String,
        /// The title's id (the series for an episode): for the source
        /// picked last time.
        meta_id: String,
    },
    /// One page of an add-on catalog for Discover / See all.
    Browse {
        /// Echoed back, so answers to an older query can be dropped.
        query: u64,
        source: CatalogSource,
        genre: Option<String>,
        skip: usize,
    },
    /// Posters for titles that appeared after the home load (Discover):
    /// item, its add-on id, poster URL.
    Posters(Vec<(u32, ItemKey, String)>),
    /// An episode thumbnail for the detail page.
    Thumb {
        item: u32,
        index: usize,
        url: String,
    },
    /// Ratings, cast, trailers... from the metadata providers the user
    /// enabled (nothing happens with none enabled).
    Enrich {
        item: u32,
        type_: String,
        id: String,
    },
    /// Community reviews of a title, from the Nitebox server.
    Reviews {
        item: u32,
        type_: String,
        id: String,
    },
    /// Artwork for the detail page's extras (logo, cast photo...).
    ExtraArt {
        item: u32,
        slot: ArtSlot,
        url: String,
    },
    /// Find the add-on id of a "More like this" title, then open it.
    OpenSimilar(mp_meta::SimilarTitle),
    /// Find streams for a YouTube trailer, to play in the app's player.
    Trailer { youtube: String },
    /// Search every searchable add-on (and TMDB with a key). Replaces any
    /// search still running; waits [`mp_search::DEBOUNCE`] first unless
    /// `now`, so typing doesn't fire a request per key.
    Search {
        generation: u64,
        query: String,
        now: bool,
    },
    /// Scan the local library folders and look up new titles; `full` also
    /// retries titles that found nothing before (Settings > Scan now).
    ScanLocal { full: bool },
}

/// Which extra image of the detail page an [`Event::ExtraArt`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtSlot {
    Logo,
    Cast(usize),
    Trailer(usize),
    Similar(usize),
}

impl ArtSlot {
    fn size(self) -> ((u32, u32), Fit) {
        match self {
            ArtSlot::Logo => ((800, 310), Fit::Contain),
            ArtSlot::Cast(_) => ((220, 220), Fit::Face),
            ArtSlot::Trailer(_) => (THUMB_SIZE, Fit::Cover),
            ArtSlot::Similar(_) => (POSTER_SIZE, Fit::Cover),
        }
    }
}

pub enum Event {
    /// No enabled add-ons: show the empty state.
    NoAddons,
    /// Home rows are ready, with every browsable catalog. Artwork follows
    /// as `Poster` events.
    Home(Catalog, Vec<CatalogSource>),
    /// A Discover page (empty at the end of the catalog).
    Browse {
        query: u64,
        result: Result<Vec<mp_core::addons::MetaPreview>, String>,
    },
    /// Every enabled add-on failed (offline, timeouts...).
    LoadFailed(String),
    /// My List from the library (item ids in the home catalog), sent right
    /// after `Home`.
    MyList(Vec<u32>),
    /// Upcoming and recent episodes of followed shows, sent after `MyList`:
    /// the Calendar tab's rows (items in the home catalog) and the episodes
    /// behind them (for the new-episode reminder).
    Calendar(Vec<catalog::Row>, Vec<crate::upcoming::CalendarEntry>),
    Installed {
        name: String,
    },
    InstallFailed(String),
    /// Art events carry the title's add-on id as well as its card id: card
    /// ids are handed out afresh with every home rebuild, so art fetched for
    /// an older catalog must not land on whichever title now has that id.
    Poster {
        item: u32,
        key: ItemKey,
        image: SharedPixelBuffer<Rgba8Pixel>,
    },
    /// 16:9 art for a Continue watching card.
    CardThumb {
        item: u32,
        key: ItemKey,
        image: SharedPixelBuffer<Rgba8Pixel>,
    },
    Backdrop {
        item: u32,
        key: ItemKey,
        image: SharedPixelBuffer<Rgba8Pixel>,
    },
    Meta {
        item: u32,
        result: Result<Box<MetaItem>, String>,
    },
    Streams {
        item: u32,
        key: Option<String>,
        result: Result<Vec<StreamRow>, String>,
    },
    Thumb {
        item: u32,
        index: usize,
        image: SharedPixelBuffer<Rgba8Pixel>,
    },
    Enriched {
        item: u32,
        extras: Box<mp_meta::Enrichment>,
    },
    /// No extras will come for this title (no providers enabled, or none
    /// had anything), so the detail page needn't wait for them.
    EnrichNone {
        item: u32,
    },
    /// A title's reviews (only sent when there are some).
    Reviews {
        item: u32,
        reviews: Vec<crate::reviews::Review>,
    },
    ExtraArt {
        item: u32,
        slot: ArtSlot,
        image: SharedPixelBuffer<Rgba8Pixel>,
    },
    /// A title to open that is not in the home rows ("More like this").
    OpenTitle(Box<catalog::Item>),
    /// Streams for a YouTube trailer (or why there are none).
    Trailer {
        youtube: String,
        result: Result<mp_meta::youtube::YouTubeStream, String>,
    },
    /// A search started (after the debounce).
    SearchStarted {
        generation: u64,
        query: String,
    },
    /// Search results so far; sent again as each source answers.
    Search {
        generation: u64,
        query: String,
        results: Box<mp_search::SearchResults>,
    },
    /// A search result's poster, by URL.
    SearchPoster {
        url: String,
        image: SharedPixelBuffer<Rgba8Pixel>,
    },
    /// The local library scan moved on (see `local::status`).
    LocalProgress,
    /// A local library scan finished; `changed` when the rows need a reload.
    LocalScanned {
        changed: bool,
    },
}

/// Episode thumbnails (16:9), drawn at most ~400 px wide at 1080p.
pub const THUMB_SIZE: (u32, u32) = (480, 270);

/// Where the add-on list and caches live. `MP_DATA_DIR` overrides it (used
/// for testing so a developer's real profile is left alone).
/// A manifest URL from what was pasted: `stremio://` links become
/// `https://`, and a bare add-on address gets `/manifest.json`.
pub fn manifest_url(pasted: &str) -> String {
    let t = pasted.trim();
    let url = match t.strip_prefix("stremio://") {
        Some(rest) => format!("https://{rest}"),
        None => t.to_owned(),
    };
    if url.ends_with("manifest.json") || url.contains("manifest.json?") {
        url
    } else {
        format!("{}/manifest.json", url.trim_end_matches('/'))
    }
}

pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("MP_DATA_DIR") {
        return PathBuf::from(d);
    }
    // Same folder as the library and settings data (%LOCALAPPDATA%\\Nitebox).
    mp_settings::Paths::from_env().data_dir
}

/// Start the worker. `wake` is called after each event is queued, so the UI
/// can poll right away instead of on a busy timer.
pub fn spawn(
    services: Option<crate::services::Services>,
    wake: impl Fn() + Send + Sync + 'static,
) -> (mpsc::Sender<Request>, mpsc::Receiver<Event>) {
    let (req_tx, req_rx) = mpsc::channel::<Request>();
    let (ev_tx, ev_rx) = mpsc::channel::<Event>();
    std::thread::Builder::new()
        .name("sources".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("tokio runtime");
            let wake = std::sync::Arc::new(wake);
            let send = {
                let wake = wake.clone();
                move |e: Event| {
                    let ok = ev_tx.send(e).is_ok();
                    wake();
                    ok
                }
            };
            let worker = Worker::new(data_dir(), services);
            // Requests are handled in order; artwork downloads run as
            // spawned tasks so they never block an install or reload.
            while let Ok(req) = req_rx.recv() {
                rt.block_on(worker.handle(req, &rt, send.clone()));
            }
        })
        .expect("spawn sources thread");
    (req_tx, ev_rx)
}

#[derive(Clone)]
struct Worker {
    dir: PathBuf,
    library: Option<std::sync::Arc<Library>>,
    /// Debrid sign-in and torrent setting, for the source picker's routes.
    services: Option<crate::services::Services>,
    http: reqwest::Client,
    agg: Aggregator,
    meta: mp_meta::Enricher,
    search: std::sync::Arc<SearchState>,
}

/// The search engine (with its result cache) and the running search.
struct SearchState {
    engine: tokio::sync::RwLock<mp_search::SearchEngine>,
    tmdb_key: std::sync::Mutex<Option<String>>,
    running: std::sync::Mutex<Option<tokio::task::AbortHandle>>,
}

/// The user's TMDB key, if any: Settings > API keys, else `MP_TMDB_KEY`.
fn tmdb_key() -> Option<String> {
    let (store, _) = mp_settings::secrets::default_store();
    let accounts = mp_settings::Accounts::new(store);
    crate::extras::load_keys(Some(&accounts))
        .get(mp_meta::Provider::Tmdb)
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty())
}

/// Posters of the first results are fetched; the rest rarely get seen.
const SEARCH_POSTERS: usize = 60;

impl Worker {
    fn new(dir: PathBuf, services: Option<crate::services::Services>) -> Self {
        let library = services.as_ref().and_then(|s| s.library.clone());
        let http = reqwest::Client::builder()
            .user_agent(concat!("Nitebox/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        let agg = Aggregator::new(http.clone()).with_cache(ResponseCache::new(
            dir.join("cache"),
            CachePolicy::default(),
        ));
        let meta = crate::extras::enricher(&dir);
        let engine = mp_search::SearchEngine::new(http.clone()).with_aggregator(
            Aggregator::new(http.clone())
                .with_timeout(mp_search::engine::SOURCE_TIMEOUT)
                .with_cache(ResponseCache::new(
                    dir.join("cache"),
                    CachePolicy::default(),
                )),
        );
        let search = std::sync::Arc::new(SearchState {
            engine: tokio::sync::RwLock::new(engine),
            tmdb_key: std::sync::Mutex::new(None),
            running: std::sync::Mutex::new(None),
        });
        Self {
            dir,
            library,
            services,
            http,
            agg,
            meta,
            search,
        }
    }

    /// Start a search, cancelling the previous one.
    fn search(
        &self,
        rt: &tokio::runtime::Runtime,
        generation: u64,
        query: String,
        now: bool,
        send: impl Fn(Event) -> bool + Clone + Send + Sync + 'static,
    ) {
        let w = self.clone();
        let task = rt.spawn(async move {
            if !now {
                tokio::time::sleep(mp_search::DEBOUNCE).await;
            }
            // Kids profiles search the family catalog only.
            let key = tmdb_key().filter(|_| !crate::builtin::kids(w.services.as_ref()));
            let changed = w
                .search
                .tmdb_key
                .lock()
                .map(|mut k| {
                    let changed = *k != key;
                    *k = key.clone();
                    changed
                })
                .unwrap_or(false);
            if changed {
                w.search
                    .engine
                    .write()
                    .await
                    .set_tmdb(key.map(|k| mp_search::TmdbSearch::new(w.http.clone(), k)));
            }
            // Add-ons are read fresh each time: installs and toggles apply
            // to the next search.
            let addons = match AddonManager::open(&w.dir, w.http.clone()) {
                Ok(m) => crate::builtin::with_builtin(m.addons().to_vec(), w.services.as_ref()),
                Err(e) => {
                    tracing::warn!("search: {e}");
                    Vec::new()
                }
            };
            send(Event::SearchStarted {
                generation,
                query: query.clone(),
            });
            let posters = std::sync::Arc::new(tokio::sync::Semaphore::new(POSTER_CONCURRENCY));
            let mut requested = std::collections::HashSet::new();
            let engine = w.search.engine.read().await;
            engine
                .search(&addons, &query, |r| {
                    send(Event::Search {
                        generation,
                        query: query.clone(),
                        results: Box::new(r.clone()),
                    });
                    for url in r
                        .hits
                        .iter()
                        .take(SEARCH_POSTERS)
                        .filter_map(|h| h.poster.clone())
                    {
                        if !requested.insert(url.clone()) {
                            continue;
                        }
                        let (http, send, posters) = (w.http.clone(), send.clone(), posters.clone());
                        tokio::spawn(async move {
                            let Ok(_permit) = posters.acquire().await else {
                                return;
                            };
                            if let Some(image) = fetch_image(&http, &url, scaled(POSTER_SIZE)).await
                            {
                                send(Event::SearchPoster { url, image });
                            }
                        });
                    }
                })
                .await;
        });
        if let Ok(mut running) = self.search.running.lock()
            && let Some(prev) = running.replace(task.abort_handle())
        {
            prev.abort();
        }
    }

    async fn handle(
        &self,
        req: Request,
        rt: &tokio::runtime::Runtime,
        send: impl Fn(Event) -> bool + Clone + Send + Sync + 'static,
    ) {
        match req {
            Request::LoadHome => self.load_home(rt, send).await,
            Request::ScanLocal { .. } if crate::builtin::kids(self.services.as_ref()) => {
                // Matching needs the full catalogs; the next normal profile scans.
                send(Event::LocalScanned { changed: false });
            }
            Request::ScanLocal { full } => {
                let w = self.clone();
                rt.spawn(async move {
                    // Its own search engine: a long scan must not hold the
                    // one the search screen uses.
                    let mut engine = mp_search::SearchEngine::new(w.http.clone());
                    engine.set_tmdb(
                        tmdb_key().map(|k| mp_search::TmdbSearch::new(w.http.clone(), k)),
                    );
                    let addons = w.enabled_addons().unwrap_or_default();
                    send(Event::LocalProgress);
                    let progress = {
                        let send = send.clone();
                        move || {
                            send(Event::LocalProgress);
                        }
                    };
                    let changed = crate::local::scan(&engine, &addons, full, &progress).await;
                    send(Event::LocalScanned { changed });
                });
            }
            Request::Install(url) => {
                let result = async {
                    let mut mgr = AddonManager::open(&self.dir, self.http.clone())
                        .map_err(|e| e.to_string())?;
                    let url = manifest_url(&url);
                    let (id, _) = mgr
                        .install(&url, OnDuplicate::Update)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok::<_, String>(mgr.get(&id).map_or(id, |a| a.manifest.name.clone()))
                }
                .await;
                match result {
                    Ok(name) => {
                        tracing::info!(%name, "add-on installed");
                        send(Event::Installed { name });
                        self.load_home(rt, send).await;
                    }
                    Err(e) => {
                        tracing::warn!("install failed: {e}");
                        send(Event::InstallFailed(e));
                    }
                }
            }
            Request::Meta { item, type_, id } => {
                let w = self.clone();
                rt.spawn(async move {
                    let result = w.meta(&type_, &id).await.map(Box::new);
                    send(Event::Meta { item, result });
                });
            }
            Request::Streams {
                item,
                key,
                type_,
                id,
                meta_id,
            } => {
                let w = self.clone();
                rt.spawn(async move {
                    let result = w.streams(&type_, &id, &meta_id).await;
                    send(Event::Streams { item, key, result });
                });
            }
            Request::Search {
                generation,
                query,
                now,
            } => self.search(rt, generation, query, now, send),
            Request::Browse {
                query,
                source,
                genre,
                skip,
            } => {
                let w = self.clone();
                rt.spawn(async move {
                    let result = w.browse(&source, genre.as_deref(), skip).await;
                    send(Event::Browse { query, result });
                });
            }
            Request::Posters(jobs) => {
                let http = self.http.clone();
                rt.spawn(async move {
                    futures_util::stream::iter(jobs)
                        .map(|(item, key, url)| {
                            let http = http.clone();
                            async move {
                                let image = fetch_image(&http, &url, scaled(POSTER_SIZE)).await;
                                (item, key, image)
                            }
                        })
                        .buffered(POSTER_CONCURRENCY)
                        .for_each(|(item, key, image)| {
                            if let Some(image) = image {
                                send(Event::Poster { item, key, image });
                            }
                            async {}
                        })
                        .await;
                });
            }
            Request::Thumb { item, index, url } => {
                let http = self.http.clone();
                rt.spawn(async move {
                    if let Some(image) = fetch_image(&http, &url, scaled(THUMB_SIZE)).await {
                        send(Event::Thumb { item, index, image });
                    }
                });
            }
            Request::Enrich { item, type_, id } => {
                let Some(req) = mp_meta::Request::from_stremio(&type_, &id) else {
                    send(Event::EnrichNone { item });
                    return;
                };
                // Keys saved in Settings take effect without a restart.
                let (store, _) = mp_settings::secrets::default_store();
                let accounts = mp_settings::Accounts::new(store);
                self.meta
                    .set_keys(crate::extras::load_keys(Some(&accounts)));
                if !self.meta.is_enabled() {
                    send(Event::EnrichNone { item });
                    return;
                }
                let meta = self.meta.clone();
                rt.spawn(async move {
                    let extras = meta.enrich(&req).await;
                    for (p, e) in &extras.errors {
                        tracing::warn!(provider = p.name(), "metadata: {e}");
                    }
                    if extras.is_empty() {
                        send(Event::EnrichNone { item });
                    } else {
                        send(Event::Enriched {
                            item,
                            extras: Box::new(extras),
                        });
                    }
                });
            }
            Request::Reviews { item, type_, id } => {
                let services = self.services.as_ref();
                if crate::builtin::kids(services) {
                    return;
                }
                let base = crate::builtin::server(services);
                let Some(url) = crate::reviews::url(&base, &type_, &id) else {
                    return;
                };
                let http = self.http.clone();
                rt.spawn(async move {
                    match crate::reviews::fetch(&http, &url).await {
                        Ok(reviews) if !reviews.is_empty() => {
                            send(Event::Reviews { item, reviews });
                        }
                        Ok(_) => {}
                        // The address can hold a server's access code.
                        Err(e) => tracing::warn!("reviews: {}", e.without_url()),
                    }
                });
            }
            Request::ExtraArt { item, slot, url } => {
                let http = self.http.clone();
                rt.spawn(async move {
                    let (size, fit) = slot.size();
                    if let Some(image) = fetch_image_as(&http, &url, scaled(size), fit).await {
                        send(Event::ExtraArt { item, slot, image });
                    }
                });
            }
            Request::Trailer { youtube } => {
                let http = self.http.clone();
                rt.spawn(async move {
                    // ExoPlayer takes one URL: no separate audio file there.
                    let split = !cfg!(target_os = "android");
                    let result = mp_meta::youtube::resolve(&http, &youtube, 1080, split).await;
                    if let Err(e) = &result {
                        tracing::warn!("trailer {youtube}: {e}");
                    }
                    send(Event::Trailer { youtube, result });
                });
            }
            Request::OpenSimilar(t) => {
                let meta = self.meta.clone();
                rt.spawn(async move {
                    let id = match meta.imdb_id(t.kind, t.tmdb_id).await {
                        Ok(Some(imdb)) => imdb,
                        Ok(None) => format!("tmdb:{}", t.tmdb_id),
                        Err(e) => {
                            tracing::warn!("similar title {}: {e}", t.tmdb_id);
                            format!("tmdb:{}", t.tmdb_id)
                        }
                    };
                    send(Event::OpenTitle(Box::new(crate::extras::similar_item(
                        &t, id,
                    ))));
                });
            }
            Request::Backdrop { item, key, url } => {
                let http = self.http.clone();
                rt.spawn(async move {
                    if let Some(image) = fetch_image(&http, &url, scaled(BACKDROP_SIZE)).await {
                        send(Event::Backdrop { item, key, image });
                    }
                });
            }
        }
    }

    fn enabled_addons(&self) -> Result<Vec<mp_core::addons::InstalledAddon>, String> {
        let mgr = AddonManager::open(&self.dir, self.http.clone()).map_err(|e| e.to_string())?;
        Ok(
            crate::builtin::with_builtin(mgr.addons().to_vec(), self.services.as_ref())
                .into_iter()
                .filter(|a| a.enabled)
                .collect(),
        )
    }

    /// The richest meta any add-on has for this item (most episodes, then
    /// add-on order).
    async fn meta(&self, type_: &str, id: &str) -> Result<MetaItem, String> {
        if crate::local::is_local(id) {
            return crate::local::meta(id)
                .ok_or_else(|| "this file is no longer in your library".into());
        }
        let addons = self.enabled_addons()?;
        let agg = self.agg.meta(&addons, type_, id).await;
        let best = agg
            .results
            .into_iter()
            .map(|t| t.value)
            .enumerate()
            .max_by_key(|(i, m)| (m.videos.len(), usize::MAX - i));
        match best {
            Some((_, m)) => Ok(m),
            None => Err(agg.errors.first().map_or_else(
                || "no add-on describes this title".to_owned(),
                ToString::to_string,
            )),
        }
    }

    /// One page of one add-on catalog.
    async fn browse(
        &self,
        src: &CatalogSource,
        genre: Option<&str>,
        skip: usize,
    ) -> Result<Vec<mp_core::addons::MetaPreview>, String> {
        if src.addon_id == crate::local::ADDON_ID {
            return Ok(crate::local::browse(&src.id, skip));
        }
        let mut addons: Vec<_> = self
            .enabled_addons()?
            .into_iter()
            .filter(|a| a.manifest.id == src.addon_id)
            .collect();
        // The person catalog (cast buttons) is not in the built-in manifest.
        if src.addon_id == crate::builtin::ID && src.id == crate::builtin::PERSON_CATALOG {
            let cat: mp_core::addons::ManifestCatalog = serde_json::from_value(serde_json::json!({
                "type": src.type_, "id": src.id, "name": src.name,
                "extra": [{ "name": "genre", "isRequired": true }],
            }))
            .map_err(|e| e.to_string())?;
            for a in &mut addons {
                a.manifest.catalogs.push(cat.clone());
            }
        }
        let skip_s = skip.to_string();
        let mut extra: Vec<(&str, &str)> = Vec::new();
        if let Some(g) = genre {
            extra.push(("genre", g));
        }
        if skip > 0 {
            if !src.paged {
                return Ok(Vec::new());
            }
            extra.push(("skip", &skip_s));
        }
        let agg = self
            .agg
            .catalogs(&addons, &src.type_, Some(&src.id), &extra)
            .await;
        match agg.results.into_iter().next() {
            Some(t) => Ok(t.value.metas),
            None => Err(agg.errors.first().map_or_else(
                || "this catalog returned nothing".to_owned(),
                ToString::to_string,
            )),
        }
    }

    /// The source picker's list: ranked like the playback worker ranks
    /// them (cached on the debrid service first), the source picked last
    /// time for this title on top, each with how it will play.
    async fn streams(
        &self,
        type_: &str,
        id: &str,
        meta_id: &str,
    ) -> Result<Vec<StreamRow>, String> {
        use mp_core::streams::{Capabilities, Resolver, Route, candidates};
        // Files from the local library come first, then the add-ons'.
        let mut flat = crate::local::streams(type_, id);
        let addons = match self.enabled_addons() {
            Ok(a) => a,
            Err(_) if !flat.is_empty() => Vec::new(),
            Err(e) => return Err(e),
        };
        let agg = self.agg.streams(&addons, type_, id).await;
        flat.extend(agg.flatten_streams());
        if flat.is_empty() {
            return match agg.errors.first() {
                Some(e) => Err(e.to_string()),
                None => Ok(Vec::new()),
            };
        }
        let (debrid, torrent_on) = match &self.services {
            Some(s) => (
                s.debrid_provider(),
                s.settings().torrent.enabled && mp_core::torrent::TorrentEngine::is_compiled_in(),
            ),
            None => (None, false),
        };
        let provider = debrid.as_ref().map(|d| d.display_name());
        let caps = Capabilities {
            debrid: debrid.is_some(),
            torrent_engine: torrent_on,
        };
        let resolver = Resolver {
            debrid,
            torrent: None,
            debrid_options: Default::default(),
        };
        let total = flat.len();
        let cached = resolver.cached_hashes(&flat).await;
        let mut list = candidates(flat, &cached, &RankingConfig::default(), caps);
        crate::local::local_first(&mut list, |c| &c.addon_id);
        if list.is_empty() {
            return Err(if caps.debrid || caps.torrent_engine {
                format!("None of the {total} sources can be played here.")
            } else {
                "These sources are torrents. Sign in to a debrid service, or turn on built-in torrent streaming in Settings.".into()
            });
        }
        let last = self.library.as_ref().and_then(|l| {
            l.kv_get(&crate::playback::last_source_kv(meta_id))
                .ok()
                .flatten()
        });
        let audio_langs = self
            .services
            .as_ref()
            .map(|s| s.settings().languages.audio)
            .unwrap_or_default();
        let last_i = last.and_then(|k| {
            list.iter()
                .position(|c| crate::playback::source_key(c) == k)
        });
        let mut rows: Vec<StreamRow> = list
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let mut badges = Vec::new();
                if Some(i) == last_i {
                    badges.push("Last used".to_owned());
                }
                match &c.route {
                    Route::Direct { .. } if c.addon_id == crate::local::ADDON_ID => {
                        badges.push(crate::local::ROUTE_LABEL.into())
                    }
                    Route::Direct { .. } => badges.push("Direct".into()),
                    Route::Debrid(_) => {
                        badges.push(provider.unwrap_or("Debrid").to_owned());
                        if c.attrs.cached {
                            badges.push("Cached".into());
                        }
                    }
                    Route::Torrent(_) => badges.push("P2P".into()),
                }
                badges.extend(c.attrs.badges().into_iter().filter(|b| b != "Cached"));
                let (name, detail) = stream_labels(&c.stream, &c.addon_name);
                let url = match &c.stream.source {
                    StreamSource::Url { url } => Some(url.clone()),
                    _ => None,
                };
                let mut info = stream_info(&c, provider, Some(i) == last_i);
                info.other_language =
                    crate::langs::is_other(&crate::langs::of_stream(&c.stream), &audio_langs);
                StreamRow {
                    addon: c.addon_name,
                    name,
                    detail,
                    badges,
                    url,
                    info,
                }
            })
            .collect();
        if let Some(i) = last_i.filter(|&i| i > 0) {
            let r = rows.remove(i);
            rows.insert(0, r);
        }
        Ok(rows)
    }

    /// "For you" Home rows from what this profile watched: one row from
    /// the most recent titles, and "Because you watched …" for the latest
    /// one. Titles already started are left out. Empty without a watch
    /// history or when the built-in catalog is off or fails.
    async fn for_you(
        &self,
        addons: &[mp_core::addons::InstalledAddon],
    ) -> Vec<(String, CatalogPage)> {
        let Some(lib) = self.library.as_ref() else {
            return Vec::new();
        };
        let Some(builtin) = addons
            .iter()
            .find(|a| a.enabled && a.manifest.id == crate::builtin::ID)
        else {
            return Vec::new();
        };
        let recent: Vec<_> = lib
            .recent_titles(crate::builtin::FOR_YOU_SEEDS)
            .map_err(|e| tracing::warn!("for you: {e}"))
            .unwrap_or_default()
            .into_iter()
            .filter(|(m, _)| {
                m.id.starts_with("tt") && matches!(m.kind.as_str(), "movie" | "series")
            })
            .collect();
        let Some((latest, _)) = recent.first() else {
            return Vec::new();
        };
        let started = lib.started_ids().unwrap_or_default();
        let mut addon = builtin.clone();
        addon.manifest.catalogs = vec![crate::builtin::for_you_catalog()];
        let addon = [addon];
        let fetch = |seeds: String| {
            let addon = &addon;
            let started = &started;
            async move {
                let agg = self
                    .agg
                    .catalogs(
                        addon,
                        "movie",
                        Some(crate::builtin::FOR_YOU_CATALOG),
                        &[("genre", seeds.as_str())],
                    )
                    .await;
                for e in &agg.errors {
                    tracing::warn!("for you: {e}");
                }
                let mut page = agg.results.into_iter().next()?.value;
                page.metas.retain(|m| !started.contains(&m.id));
                (page.metas.len() >= 3).then_some(page)
            }
        };
        let all: Vec<&str> = recent.iter().map(|(m, _)| m.id.as_str()).collect();
        let (mixed, because) = futures_util::join!(fetch(all.join(",")), async {
            if recent.len() < 2 {
                None
            } else {
                fetch(latest.id.clone()).await
            }
        });
        let mut rows = Vec::new();
        if let Some(p) = mixed {
            rows.push(("For you".to_owned(), p));
        }
        if let Some(p) = because {
            rows.push((format!("Because you watched {}", latest.name), p));
        }
        rows
    }

    async fn load_home(
        &self,
        rt: &tokio::runtime::Runtime,
        send: impl Fn(Event) -> bool + Clone + Send + Sync + 'static,
    ) {
        let mgr = match AddonManager::open(&self.dir, self.http.clone()) {
            Ok(m) => m,
            Err(e) => {
                send(Event::LoadFailed(e.to_string()));
                return;
            }
        };
        let addons = crate::builtin::with_builtin(mgr.addons().to_vec(), self.services.as_ref());
        // The local library's rows ("My movies", "My series").
        let local_pages = if crate::builtin::kids(self.services.as_ref()) {
            Vec::new()
        } else {
            crate::local::home_pages()
        };
        if !addons.iter().any(|a| a.enabled) && local_pages.is_empty() {
            send(Event::NoAddons);
            return;
        }

        // One aggregated request per content type, all types in parallel.
        let mut types: Vec<String> = Vec::new();
        for a in addons.iter().filter(|a| a.enabled) {
            for c in &a.manifest.catalogs {
                if !types.contains(&c.type_) {
                    types.push(c.type_.clone());
                }
            }
        }
        let (results, for_you) =
            futures_util::join!(
                futures_util::future::join_all(types.iter().map(|t| async {
                    (t.clone(), self.agg.catalogs(&addons, t, None, &[]).await)
                }),),
                self.for_you(&addons)
            );

        // Every browsable catalog, in add-on order (Discover, See all).
        let mut sources: Vec<CatalogSource> = addons
            .iter()
            .filter(|a| a.enabled)
            .flat_map(|a| {
                a.manifest.catalogs.iter().filter_map(|c| {
                    CatalogSource::from_manifest(&a.manifest.id, &a.manifest.name, c)
                })
            })
            .collect();

        // Order rows by add-on order, then the add-on's catalog order.
        let mut pages: Vec<(usize, usize, String, Option<usize>, CatalogPage)> = Vec::new();
        let mut errors = Vec::new();
        for (type_, agg) in results {
            errors.extend(agg.errors.iter().map(|e| e.to_string()));
            for tagged in agg.results {
                let Some(ai) = addons.iter().position(|a| a.manifest.id == tagged.addon_id) else {
                    continue;
                };
                let ci = addons[ai]
                    .manifest
                    .catalogs
                    .iter()
                    .position(|c| c.id == tagged.value.catalog_id && c.type_ == type_)
                    .unwrap_or(usize::MAX);
                let title = catalog::row_title(
                    tagged.value.catalog_name.as_deref(),
                    &type_,
                    &tagged.addon_name,
                );
                let src = sources.iter().position(|s| {
                    s.addon_id == tagged.addon_id
                        && s.id == tagged.value.catalog_id
                        && s.type_ == type_
                });
                pages.push((ai, ci, title, src, tagged.value));
            }
        }
        // The built-in catalog answered: Cinemeta's rows would repeat it.
        if pages
            .iter()
            .any(|(ai, ..)| addons[*ai].manifest.id == crate::builtin::ID)
        {
            pages.retain(|(ai, ..)| addons[*ai].manifest.id != crate::builtin::CINEMETA);
        }
        pages.sort_by_key(|(ai, ci, ..)| (*ai, *ci));
        // Local rows first, right after Continue watching; their catalogs
        // go last in Discover.
        let local_sources = if crate::builtin::kids(self.services.as_ref()) {
            Vec::new()
        } else {
            crate::local::catalog_sources()
        };
        let first = local_pages.len();
        for (i, (title, catalog_id, page)) in local_pages.into_iter().enumerate() {
            let src = local_sources
                .iter()
                .position(|s| s.id == catalog_id)
                .map(|j| sources.len() + j);
            pages.insert(i, (0, 0, title, src, page));
        }
        // "For you" rows right after the local ones (or Continue watching).
        for (i, (title, page)) in for_you.into_iter().enumerate() {
            pages.insert(first + i, (0, 0, title, None, page));
        }
        sources.extend(local_sources);
        for e in &errors {
            tracing::warn!("catalog: {e}");
        }
        let resume: Vec<ContinueEntry> = self
            .library
            .as_ref()
            .and_then(|l| {
                l.continue_watching(catalog::MAX_ROW_LEN)
                    .map_err(|e| tracing::warn!("continue watching: {e}"))
                    .ok()
            })
            .unwrap_or_default()
            .iter()
            .map(ContinueEntry::from_library)
            .collect();
        // Smart continue watching: "next episode" entries get the real next
        // episode that is out (cached meta); shows with nothing new to
        // watch drop off. A followed show whose new episode came out after
        // the user caught up (or removed it from the row) comes back with
        // a "New episode" badge, at the front.
        let today = crate::upcoming::today();
        let followed = self
            .library
            .as_ref()
            .and_then(|l| {
                l.followed_series(crate::upcoming::MAX_FOLLOWED)
                    .map_err(|e| tracing::warn!("followed series: {e}"))
                    .ok()
            })
            .unwrap_or_default();
        let mut want: Vec<(String, String)> = resume
            .iter()
            .filter(|c| c.next_after.is_some())
            .map(|c| (c.meta.kind.clone(), c.meta.id.clone()))
            .collect();
        for f in &followed {
            if !want.iter().any(|(_, id)| *id == f.item.id) {
                want.push((f.item.kind.clone(), f.item.id.clone()));
            }
        }
        let metas: std::collections::HashMap<String, MetaItem> =
            futures_util::future::join_all(want.into_iter().map(|(kind, id)| async move {
                let m = self.meta(&kind, &id).await.ok()?;
                Some((id, m))
            }))
            .await
            .into_iter()
            .flatten()
            .collect();
        let mut resume: Vec<ContinueEntry> = resume
            .into_iter()
            .filter_map(|mut c| match metas.get(&c.meta.id) {
                Some(m) if !c.resolve_next(m, today) => None,
                _ => Some(c),
            })
            .collect();
        for f in &followed {
            let (Some((last, at)), Some(dismissed)) = (&f.last, f.dismissed_at) else {
                continue;
            };
            if resume.iter().any(|c| c.meta.id == f.item.id) {
                continue;
            }
            let Some(m) = metas.get(&f.item.id) else {
                continue;
            };
            let mut c = ContinueEntry::from_library(&mp_core::library::ContinueWatching {
                item: f.item.clone(),
                kind: mp_core::library::ContinueKind::NextUp {
                    after: last.clone(),
                },
                updated_at: *at,
            });
            if !c.resolve_next(m, today) || !c.new_episode {
                continue;
            }
            // Only an episode that came out after it was removed.
            let out = crate::upcoming::episodes(m)
                .into_iter()
                .find(|e| Some((e.season, e.episode)) == c.episode)
                .and_then(|e| e.day);
            if out.is_some_and(|d| d > crate::upcoming::local_day(dismissed)) {
                resume.push(c);
            }
        }
        // New episodes first, the rest as before (most recent first).
        resume.sort_by_key(|c| !c.new_episode);
        resume.truncate(catalog::MAX_ROW_LEN);
        let shows: Vec<(mp_core::library::ItemMeta, MetaItem)> = followed
            .iter()
            .filter_map(|f| Some((f.item.clone(), metas.get(&f.item.id)?.clone())))
            .collect();
        let calendar = crate::upcoming::calendar(&shows, today);
        let catalog = Catalog::from_parts(
            resume,
            pages
                .into_iter()
                .map(|(_, _, t, src, p)| (t, src, p))
                .collect(),
        );
        if catalog.rows.is_empty() {
            let why = errors
                .first()
                .cloned()
                .unwrap_or_else(|| "the installed add-ons returned no catalogs".into());
            send(Event::LoadFailed(why));
            return;
        }

        // My List, saved in the library: its titles join the catalog.
        let mut catalog = catalog;
        let my_list: Vec<u32> = self
            .library
            .as_ref()
            .and_then(|l| l.library(None, Default::default()).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|it| {
                let m = it.meta;
                catalog.intern(mp_core::addons::MetaPreview {
                    id: m.id,
                    type_: m.kind,
                    name: m.name,
                    poster: m.poster,
                    poster_shape: None,
                    description: None,
                    release_info: m.year,
                    imdb_rating: None,
                    genres: Vec::new(),
                    background: m.background,
                    logo: None,
                    runtime: None,
                })
            })
            .collect();

        // The calendar's shows join the catalog too, one row per group
        // ("Today", "This week"...).
        let mut calendar_rows: Vec<catalog::Row> = crate::upcoming::GROUPS
            .iter()
            .map(|t| catalog::Row {
                title: (*t).to_owned(),
                style: catalog::RowStyle::Landscape,
                entries: Vec::new(),
                source: None,
            })
            .collect();
        for e in &calendar {
            let m = e.show.clone();
            let item = catalog.intern(mp_core::addons::MetaPreview {
                id: m.id,
                type_: m.kind,
                name: m.name,
                poster: m.poster,
                poster_shape: None,
                description: None,
                release_info: m.year,
                imdb_rating: None,
                genres: Vec::new(),
                background: m.background,
                logo: None,
                runtime: None,
            });
            let row = &mut calendar_rows[crate::upcoming::group(e.day, today)];
            if row.entries.len() < catalog::MAX_ROW_LEN {
                row.entries.push(catalog::Entry {
                    item,
                    episode: Some((e.season, e.episode)),
                    label: Some(e.label(today)),
                    ..Default::default()
                });
            }
        }
        calendar_rows.retain(|r| !r.entries.is_empty());

        // Poster jobs in row order, so the visible rows fill in first.
        let mut seen = std::collections::HashSet::new();
        let jobs: Vec<(u32, ItemKey, String)> = catalog
            .rows
            .iter()
            .flat_map(|r| r.entries.iter().map(|e| e.item))
            .chain(my_list.iter().copied())
            .chain(
                calendar_rows
                    .iter()
                    .flat_map(|r| r.entries.iter().map(|e| e.item)),
            )
            .filter(|id| seen.insert(*id))
            .filter_map(|id| {
                let i = catalog.item(id)?;
                Some((id, i.source.clone(), i.poster_url.clone()?))
            })
            .collect();
        tracing::info!(
            rows = catalog.rows.len(),
            items = catalog.items.len(),
            "home catalog loaded"
        );
        // Continue watching cards are 16:9: the title's backdrop, or (for
        // entries saved without one) the backdrop from the add-on meta,
        // else the poster.
        let mut thumb_seen = std::collections::HashSet::new();
        let thumb_jobs: Vec<CardThumbJob> = catalog
            .rows
            .iter()
            .chain(calendar_rows.iter())
            .filter(|r| r.style == catalog::RowStyle::Landscape)
            .flat_map(|r| r.entries.iter().map(|e| e.item))
            .filter(|id| thumb_seen.insert(*id))
            .filter_map(|id| catalog.item(id))
            .map(|i| {
                (
                    i.id,
                    i.backdrop_url.clone(),
                    i.poster_url.clone(),
                    i.source.clone(),
                )
            })
            .collect();
        if !send(Event::Home(catalog, sources))
            || !send(Event::MyList(my_list))
            || !send(Event::Calendar(calendar_rows, calendar))
        {
            return;
        }
        let w = self.clone();
        let send_thumbs = send.clone();
        rt.spawn(async move {
            futures_util::stream::iter(thumb_jobs)
                .map(|(item, backdrop, poster, source)| {
                    let w = w.clone();
                    async move {
                        let mut url = backdrop;
                        if url.is_none()
                            && let Some((type_, id)) = &source
                            && let Ok(m) = w.meta(type_, id).await
                        {
                            url = m.background.filter(|u| u.starts_with("http"));
                        }
                        let url = url.or(poster)?;
                        let image = fetch_image(&w.http, &url, scaled(THUMB_SIZE)).await?;
                        Some((item, source, image))
                    }
                })
                .buffered(POSTER_CONCURRENCY)
                .for_each(|r| {
                    if let Some((item, key, image)) = r {
                        send_thumbs(Event::CardThumb { item, key, image });
                    }
                    async {}
                })
                .await;
        });
        let http = self.http.clone();
        rt.spawn(async move {
            futures_util::stream::iter(jobs)
                .map(|(item, key, url)| {
                    let http = http.clone();
                    async move {
                        let image = fetch_image(&http, &url, scaled(POSTER_SIZE)).await;
                        (item, key, image)
                    }
                })
                .buffered(POSTER_CONCURRENCY)
                .for_each(|(item, key, image)| {
                    if let Some(image) = image {
                        send(Event::Poster { item, key, image });
                    }
                    async {}
                })
                .await;
        });
    }
}

/// A title's add-on id (type, id); `None` for titles without one.
pub type ItemKey = Option<(String, String)>;

/// A Continue watching card's art job: item, backdrop, poster, add-on id.
type CardThumbJob = (u32, Option<String>, Option<String>, ItemKey);

/// How an image is scaled to its target size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// Fill the size, cropping the centre.
    Cover,
    /// Fit inside the size, keeping transparency (logos).
    Contain,
    /// Square crop from the upper part of a portrait (faces).
    Face,
}

/// Download, decode and scale an image to cover `size`. Decoding runs on a
/// blocking thread.
async fn fetch_image(
    http: &reqwest::Client,
    url: &str,
    size: (u32, u32),
) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    fetch_image_as(http, url, size, Fit::Cover).await
}

async fn fetch_image_as(
    http: &reqwest::Client,
    url: &str,
    size: (u32, u32),
    fit: Fit,
) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let bytes = async {
        http.get(url)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await
    }
    .await
    .map_err(|e| tracing::debug!("image {url}: {e}"))
    .ok()?;
    let url = url.to_owned();
    tokio::task::spawn_blocking(move || {
        let img = image::load_from_memory(&bytes)
            .map_err(|e| tracing::debug!("decode {url}: {e}"))
            .ok()?;
        let filter = image::imageops::FilterType::Triangle;
        let img = match fit {
            Fit::Cover => img.resize_to_fill(size.0, size.1, filter),
            Fit::Contain => img.resize(size.0, size.1, filter),
            Fit::Face => {
                let (w, h) = (img.width(), img.height());
                let side = w.min(h);
                // Portraits: keep the top fifth of the spare height above.
                let y = h.saturating_sub(side) / 5;
                let x = w.saturating_sub(side) / 2;
                img.crop_imm(x, y, side, side)
                    .resize_to_fill(size.0, size.1, filter)
            }
        }
        .to_rgba8();
        Some(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
            img.as_raw(),
            img.width(),
            img.height(),
        ))
    })
    .await
    .ok()
    .flatten()
}

/// A stream's short name and one-line detail, as the detail page shows them.
/// The source picker's split-up details for one ranked stream.
fn stream_info(
    c: &mp_core::streams::Candidate,
    provider: Option<&str>,
    last_used: bool,
) -> crate::detail::StreamInfo {
    let a = &c.attrs;
    let st = &c.stream;
    let mut info = crate::detail::StreamInfo {
        resolution: a
            .resolution
            .map(|r| r.label().to_owned())
            .unwrap_or_default(),
        video: a
            .hdr
            .iter()
            .map(|h| h.label().to_owned())
            .chain(a.codec.map(|c| c.label().to_owned()))
            .collect(),
        audio: a
            .audio
            .iter()
            .map(|x| x.label().to_owned())
            .chain(a.channels.clone())
            .collect(),
        size: a
            .size_bytes
            .map(mp_core::addons::ranking::format_size)
            .unwrap_or_default(),
        route: match &c.route {
            mp_core::streams::Route::Direct { .. } if c.addon_id == crate::local::ADDON_ID => {
                crate::local::ROUTE_LABEL.into()
            }
            mp_core::streams::Route::Direct { .. } => "Direct".into(),
            mp_core::streams::Route::Debrid(_) => provider.unwrap_or("Debrid").to_owned(),
            mp_core::streams::Route::Torrent(_) => "P2P".into(),
        },
        cached: a.cached,
        last_used,
        ..Default::default()
    };
    let text = st
        .title
        .as_deref()
        .or(st.description.as_deref())
        .unwrap_or("");
    info.parse_text(text);
    info.release = st
        .behavior_hints
        .filename
        .clone()
        .or_else(|| {
            text.lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.contains('👤') && !l.contains('💾'))
                .map(str::to_owned)
        })
        .unwrap_or_default();
    // Without a resolution, the add-on's own short name says what it is.
    if info.resolution.is_empty()
        && let Some(n) = st
            .name
            .as_deref()
            .and_then(|n| n.lines().map(str::trim).find(|l| !l.is_empty()))
    {
        info.resolution = n.chars().take(12).collect();
    }
    info
}

pub fn stream_labels(stream: &mp_core::addons::Stream, addon_name: &str) -> (String, String) {
    let one_line = |t: &str| {
        t.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    };
    let name = stream
        .name
        .as_deref()
        .map(one_line)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| addon_name.to_owned());
    let detail = stream
        .title
        .as_deref()
        .or(stream.description.as_deref())
        .or(stream.behavior_hints.filename.as_deref())
        .map(one_line)
        .unwrap_or_default();
    (name, detail)
}
