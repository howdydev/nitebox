//! Background worker for everything that touches the network: the add-on
//! list, catalog rows and artwork. It runs its own tokio runtime on a
//! separate thread; the UI thread sends [`Request`]s and polls [`Event`]s, so
//! no network I/O or image decoding ever happens on the UI thread.

use crate::catalog::{self, Catalog, ContinueEntry};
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
    Backdrop { item: u32, url: String },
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
    /// An episode thumbnail for the detail page.
    Thumb {
        item: u32,
        index: usize,
        url: String,
    },
}

pub enum Event {
    /// No enabled add-ons: show the empty state.
    NoAddons,
    /// Home rows are ready. Artwork follows as `Poster` events.
    Home(Catalog),
    /// Every enabled add-on failed (offline, timeouts...).
    LoadFailed(String),
    Installed {
        name: String,
    },
    InstallFailed(String),
    Poster {
        item: u32,
        image: SharedPixelBuffer<Rgba8Pixel>,
    },
    Backdrop {
        item: u32,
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
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("media-player")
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
}

impl Worker {
    fn new(dir: PathBuf, services: Option<crate::services::Services>) -> Self {
        let library = services.as_ref().and_then(|s| s.library.clone());
        let http = reqwest::Client::builder()
            .user_agent(concat!("media-player/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        let agg = Aggregator::new(http.clone()).with_cache(ResponseCache::new(
            dir.join("cache"),
            CachePolicy::default(),
        ));
        Self {
            dir,
            library,
            services,
            http,
            agg,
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
            Request::Thumb { item, index, url } => {
                let http = self.http.clone();
                rt.spawn(async move {
                    if let Some(image) = fetch_image(&http, &url, scaled(THUMB_SIZE)).await {
                        send(Event::Thumb { item, index, image });
                    }
                });
            }
            Request::Backdrop { item, url } => {
                let http = self.http.clone();
                rt.spawn(async move {
                    if let Some(image) = fetch_image(&http, &url, scaled(BACKDROP_SIZE)).await {
                        send(Event::Backdrop { item, image });
                    }
                });
            }
        }
    }

    fn enabled_addons(&self) -> Result<Vec<mp_core::addons::InstalledAddon>, String> {
        let mgr = AddonManager::open(&self.dir, self.http.clone()).map_err(|e| e.to_string())?;
        Ok(mgr.addons().iter().filter(|a| a.enabled).cloned().collect())
    }

    /// The richest meta any add-on has for this item (most episodes, then
    /// add-on order).
    async fn meta(&self, type_: &str, id: &str) -> Result<MetaItem, String> {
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
        let addons = self.enabled_addons()?;
        let agg = self.agg.streams(&addons, type_, id).await;
        let flat = agg.flatten_streams();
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
        let list = candidates(flat, &cached, &RankingConfig::default(), caps);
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
                StreamRow {
                    addon: c.addon_name,
                    name,
                    detail,
                    badges,
                    url,
                }
            })
            .collect();
        if let Some(i) = last_i.filter(|&i| i > 0) {
            let r = rows.remove(i);
            rows.insert(0, r);
        }
        Ok(rows)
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
        let addons = mgr.addons().to_vec();
        if !addons.iter().any(|a| a.enabled) {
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
        let results = futures_util::future::join_all(
            types
                .iter()
                .map(|t| async { (t.clone(), self.agg.catalogs(&addons, t, None, &[]).await) }),
        )
        .await;

        // Order rows by add-on order, then the add-on's catalog order.
        let mut pages: Vec<(usize, usize, String, CatalogPage)> = Vec::new();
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
                pages.push((ai, ci, title, tagged.value));
            }
        }
        pages.sort_by_key(|(ai, ci, ..)| (*ai, *ci));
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
        let catalog = Catalog::from_parts(
            resume,
            pages.into_iter().map(|(_, _, t, p)| (t, p)).collect(),
        );
        if catalog.rows.is_empty() {
            let why = errors
                .first()
                .cloned()
                .unwrap_or_else(|| "the installed add-ons returned no catalogs".into());
            send(Event::LoadFailed(why));
            return;
        }

        // Poster jobs in row order, so the visible rows fill in first.
        let mut seen = std::collections::HashSet::new();
        let jobs: Vec<(u32, String)> = catalog
            .rows
            .iter()
            .flat_map(|r| r.entries.iter().map(|e| e.item))
            .filter(|id| seen.insert(*id))
            .filter_map(|id| {
                catalog
                    .item(id)
                    .and_then(|i| i.poster_url.clone())
                    .map(|u| (id, u))
            })
            .collect();
        tracing::info!(
            rows = catalog.rows.len(),
            items = catalog.items.len(),
            "home catalog loaded"
        );
        if !send(Event::Home(catalog)) {
            return;
        }
        let http = self.http.clone();
        rt.spawn(async move {
            futures_util::stream::iter(jobs)
                .map(|(item, url)| {
                    let http = http.clone();
                    async move { (item, fetch_image(&http, &url, scaled(POSTER_SIZE)).await) }
                })
                .buffered(POSTER_CONCURRENCY)
                .for_each(|(item, image)| {
                    if let Some(image) = image {
                        send(Event::Poster { item, image });
                    }
                    async {}
                })
                .await;
        });
    }
}

/// Download, decode and scale an image to cover `size`. Decoding runs on a
/// blocking thread.
async fn fetch_image(
    http: &reqwest::Client,
    url: &str,
    size: (u32, u32),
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
        let img = img
            .resize_to_fill(size.0, size.1, image::imageops::FilterType::Triangle)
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
