//! Background worker for everything that touches the network: the add-on
//! list, catalog rows and artwork. It runs its own tokio runtime on a
//! separate thread; the UI thread sends [`Request`]s and polls [`Event`]s, so
//! no network I/O or image decoding ever happens on the UI thread.

use crate::catalog::{self, Catalog};
use crate::detail::StreamRow;
use futures_util::StreamExt;
use mp_core::addons::{
    AddonManager, Aggregator, CachePolicy, CatalogPage, MetaItem, OnDuplicate, RankingConfig,
    ResponseCache, StreamSource,
};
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
    },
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
    /// Artwork for the detail page's extras (logo, cast photo...).
    ExtraArt {
        item: u32,
        slot: ArtSlot,
        url: String,
    },
    /// Find the add-on id of a "More like this" title, then open it.
    OpenSimilar(mp_meta::SimilarTitle),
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
    Enriched {
        item: u32,
        extras: Box<mp_meta::Enrichment>,
    },
    ExtraArt {
        item: u32,
        slot: ArtSlot,
        image: SharedPixelBuffer<Rgba8Pixel>,
    },
    /// A title to open that is not in the home rows ("More like this").
    OpenTitle(Box<catalog::Item>),
}

/// Episode thumbnails (16:9), drawn at most ~400 px wide at 1080p.
pub const THUMB_SIZE: (u32, u32) = (480, 270);

/// Where the add-on list and caches live. `MP_DATA_DIR` overrides it (used
/// for testing so a developer's real profile is left alone).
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
            let worker = Worker::new(data_dir());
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
    http: reqwest::Client,
    agg: Aggregator,
    meta: mp_meta::Enricher,
}

impl Worker {
    fn new(dir: PathBuf) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("media-player/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        let agg = Aggregator::new(http.clone()).with_cache(ResponseCache::new(
            dir.join("cache"),
            CachePolicy::default(),
        ));
        let meta = crate::extras::enricher(&dir);
        Self {
            dir,
            http,
            agg,
            meta,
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
                    let (id, _) = mgr
                        .install(url.trim(), OnDuplicate::Update)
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
            } => {
                let w = self.clone();
                rt.spawn(async move {
                    let result = w.streams(&type_, &id).await;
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
            Request::Enrich { item, type_, id } => {
                let Some(req) = mp_meta::Request::from_stremio(&type_, &id) else {
                    return;
                };
                if !self.meta.is_enabled() {
                    return;
                }
                let meta = self.meta.clone();
                rt.spawn(async move {
                    let extras = meta.enrich(&req).await;
                    for (p, e) in &extras.errors {
                        tracing::warn!(provider = p.name(), "metadata: {e}");
                    }
                    if !extras.is_empty() {
                        send(Event::Enriched {
                            item,
                            extras: Box::new(extras),
                        });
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

    async fn streams(&self, type_: &str, id: &str) -> Result<Vec<StreamRow>, String> {
        let addons = self.enabled_addons()?;
        let agg = self.agg.streams(&addons, type_, id).await;
        let flat = agg.flatten_streams();
        if flat.is_empty()
            && let Some(e) = agg.errors.first()
        {
            return Err(e.to_string());
        }
        let ranked = mp_core::addons::rank_by(
            flat,
            |s| &s.stream,
            &Default::default(),
            &RankingConfig::default(),
        );
        Ok(ranked
            .into_iter()
            .map(|r| stream_row(r.item, r.attrs.badges()))
            .collect())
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
        let catalog = Catalog::from_pages(pages.into_iter().map(|(_, _, t, p)| (t, p)).collect());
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

/// A ranked add-on stream as a detail-page row.
fn stream_row(s: mp_core::addons::AddonStream, badges: Vec<String>) -> StreamRow {
    let one_line = |t: &str| {
        t.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    };
    let name = s
        .stream
        .name
        .as_deref()
        .map(one_line)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| s.addon_name.clone());
    let detail = s
        .stream
        .title
        .as_deref()
        .or(s.stream.description.as_deref())
        .or(s.stream.behavior_hints.filename.as_deref())
        .map(one_line)
        .unwrap_or_default();
    let url = match &s.stream.source {
        StreamSource::Url { url } => Some(url.clone()),
        _ => None,
    };
    StreamRow {
        addon: s.addon_name,
        name,
        detail,
        badges,
        url,
    }
}
