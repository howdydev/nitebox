//! Playback worker: from "play this item" to a URL mpv can open.
//!
//! Runs on its own thread with its own tokio runtime, so slow add-ons or a
//! debrid service that takes a while never block the catalog worker or the
//! UI. For each request it fetches the item's episodes (series), asks every
//! add-on for streams, ranks them, resolves the best one through the user's
//! debrid service or the built-in torrent engine, looks up the resume point
//! and subtitles, and hands the result to the UI. It also records watch
//! progress in the library.
//!
//! Every play request carries a generation number; the UI ignores events
//! from older generations, and a new request aborts the running job.

use crate::catalog::Episode;
use crate::services::Services;
use crate::skipfind;
use mp_core::addons::{
    AddonManager, Aggregator, CachePolicy, InstalledAddon, MetaItem, RankingConfig, ResponseCache,
};
use mp_core::debrid::{CloudFile, CloudItem};
use mp_core::library::{ItemMeta, MIN_RESUME_MS, REMOTE_PROGRESS_SCALE, VideoRef, now_ms};
use mp_core::settings::secrets::Account;
use mp_core::skip::Segment;
use mp_core::streams::{
    Candidate, Playable, ResolveError, Resolver, TorrentStreamer, mpv_header_fields,
};
use mp_core::subtitles::opensubtitles::{OpenSubtitles, Query};
use mp_core::subtitles::{Language, rank_tracks};
use mp_core::sync::trakt::{
    ScrobbleAction, ScrobbleTarget, TraktClient, TraktConfig, TraktSync, TraktToken,
};
use mp_core::torrent::{EngineConfig, StreamInfo, TorrentEngine, TorrentError, TorrentRef};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Sources tried automatically before giving up.
const AUTO_TRIES: usize = 4;
/// Library kind for pasted links and debrid files: never saved.
const LINK_KIND: &str = "link";

/// What to play of a series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpisodePick {
    /// Where the user left off, else the first episode.
    Resume,
    /// This episode, or the first one after it that exists.
    Exact(u32, u32),
}

#[derive(Debug, Clone)]
pub struct OpenItem {
    /// Add-on type, e.g. "movie" or "series".
    pub type_: String,
    pub id: String,
    pub name: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub year: Option<String>,
    pub episode: EpisodePick,
    /// The stream picked on the detail page, tried first.
    pub prefer: Option<PreferStream>,
}

/// A stream picked on the detail page, matched by its labels.
#[derive(Debug, Clone)]
pub struct PreferStream {
    pub addon: String,
    pub name: String,
    pub detail: String,
}

/// Something to play that is not an add-on title.
#[derive(Debug, Clone)]
pub enum LinkSource {
    /// A file in the user's debrid account.
    Cloud { item: CloudItem, file: CloudFile },
    /// A pasted magnet, info hash or URL.
    Link(crate::links::Link),
}

pub enum Request {
    /// Play a debrid file or a pasted link.
    OpenLink {
        seq: u64,
        title: String,
        source: Box<LinkSource>,
    },
    /// List the files in the signed-in debrid account.
    CloudList,
    /// The files of one item of that list.
    CloudFiles(Box<CloudItem>),
    Open {
        seq: u64,
        item: Box<OpenItem>,
    },
    /// Another episode of the open series.
    Episode {
        seq: u64,
        season: u32,
        number: u32,
    },
    /// Switch to another source, continuing at `position` seconds.
    Pick {
        seq: u64,
        index: usize,
        position: f64,
    },
    /// Current playback position, saved as the resume point (and
    /// scrobbled to Trakt when the pause state changes).
    Progress {
        position: f64,
        duration: f64,
        paused: bool,
    },
    /// The file has no subtitles in `lang` (a language code): find some
    /// on OpenSubtitles, when an API key is configured.
    FindSubtitles {
        lang: String,
    },
    /// The player closed.
    Stop,
    /// Settings or accounts changed: rebuild the debrid client and engine.
    Reconfigure,
}

/// One row of the source list.
#[derive(Debug, Clone)]
pub struct SourceRow {
    pub label: String,
    pub detail: String,
}

/// An external subtitle to add once the file is loaded.
#[derive(Debug, Clone)]
pub struct SubtitleFile {
    pub url: String,
    pub title: String,
    pub lang: String,
}

pub enum Event {
    /// The series' episodes and which one is playing.
    Episodes {
        seq: u64,
        episodes: Vec<Episode>,
        index: Option<usize>,
    },
    /// What the worker is doing, for the loading screen.
    Status {
        seq: u64,
        text: String,
    },
    Sources {
        seq: u64,
        list: Vec<SourceRow>,
    },
    Ready {
        seq: u64,
        url: String,
        headers: String,
        /// mpv `start` value.
        start: Option<String>,
        subtitles: Vec<SubtitleFile>,
        source: usize,
    },
    Failed {
        seq: u64,
        message: String,
    },
    /// More subtitles for the video that is playing (they can arrive after
    /// `Ready`).
    Subtitles {
        seq: u64,
        list: Vec<SubtitleFile>,
    },
    /// Intro / recap / credits times found for the video that is playing
    /// (AniSkip, or by comparing episodes' audio).
    Segments {
        seq: u64,
        list: Vec<Segment>,
    },
    /// Watch progress changed (refresh "continue watching").
    LibraryChanged,
    /// The debrid account's items (provider name), or why not.
    CloudList(Result<(String, Vec<CloudItem>), String>),
    CloudFiles {
        item: String,
        result: Result<Vec<CloudFile>, String>,
    },
}

/// The item that is playing.
struct Current {
    seq: u64,
    meta: ItemMeta,
    full: Option<MetaItem>,
    video: VideoRef,
    candidates: Vec<Candidate>,
    subtitles: Vec<SubtitleFile>,
    playing: Option<Playable>,
    /// Last reported (position, duration), saved on stop.
    last: Option<(f64, f64)>,
    /// Trakt was told this video plays (`Some(paused)`).
    scrobbled: Option<bool>,
    /// Skip-time lookup started for this video; set to cancel decoding.
    skip_search: Option<Arc<AtomicBool>>,
}

enum Internal {
    Meta {
        seq: u64,
        full: Option<Box<MetaItem>>,
        video: VideoRef,
    },
    Candidates {
        seq: u64,
        list: Vec<Candidate>,
    },
    Subtitles {
        video_id: String,
        list: Vec<SubtitleFile>,
    },
    Segments {
        video_id: String,
        list: Vec<Segment>,
    },
    Resolved {
        seq: u64,
        index: usize,
        playable: Playable,
        /// Continue here (source switch) instead of the resume point.
        start: Option<f64>,
    },
}

pub fn spawn(services: Services) -> (std_mpsc::Sender<Request>, std_mpsc::Receiver<Event>) {
    let (req_tx, req_rx) = std_mpsc::channel::<Request>();
    let (ev_tx, ev_rx) = std_mpsc::channel::<Event>();
    std::thread::Builder::new()
        .name("playback".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("tokio runtime");
            // Bridge the std channel (the UI side is sync) into the async loop.
            let (tx, rx) = mpsc::unbounded_channel();
            std::thread::Builder::new()
                .name("playback-requests".into())
                .spawn(move || {
                    while let Ok(r) = req_rx.recv() {
                        if tx.send(r).is_err() {
                            break;
                        }
                    }
                })
                .expect("spawn request bridge");
            rt.block_on(async move {
                let w = Worker::new(services, ev_tx).await;
                w.run(rx).await;
            });
        })
        .expect("spawn playback thread");
    (req_tx, ev_rx)
}

/// What a job needs, cheap to clone into a task.
#[derive(Clone)]
struct JobCtx {
    services: Services,
    events: std_mpsc::Sender<Event>,
    http: reqwest::Client,
    agg: Aggregator,
    resolver: Resolver,
    tx: mpsc::UnboundedSender<Internal>,
}

impl JobCtx {
    fn status(&self, seq: u64, text: impl Into<String>) {
        let _ = self.events.send(Event::Status {
            seq,
            text: text.into(),
        });
    }

    fn fail(&self, seq: u64, message: impl Into<String>) {
        let _ = self.events.send(Event::Failed {
            seq,
            message: message.into(),
        });
    }

    fn addons(&self) -> Vec<InstalledAddon> {
        match AddonManager::open(crate::sources::data_dir(), self.http.clone()) {
            Ok(m) => crate::builtin::with_builtin(m.addons().to_vec(), Some(&self.services))
                .into_iter()
                .filter(|a| a.enabled)
                .collect(),
            Err(e) => {
                tracing::warn!("add-ons: {e}");
                Vec::new()
            }
        }
    }

    /// Episodes, streams, ranking and the first source that opens.
    async fn open(
        self,
        seq: u64,
        meta: ItemMeta,
        full: Option<MetaItem>,
        pick: EpisodePick,
        prefer: Option<PreferStream>,
    ) {
        let addons = self.addons();
        if addons.is_empty() && !crate::local::has(&meta.id) {
            return self.fail(
                seq,
                "Install an add-on first: sources come from your add-ons.",
            );
        }

        // Series: find the episode.
        let mut video = VideoRef::movie(&meta.id);
        let mut full = full;
        if meta.kind != "movie" {
            if full.is_none() && crate::local::is_local(&meta.id) {
                full = crate::local::meta(&meta.id);
            }
            if full.is_none() {
                self.status(seq, "Loading episodes…");
                let agg = self.agg.meta(&addons, &meta.kind, &meta.id).await;
                full = agg
                    .results
                    .into_iter()
                    .map(|t| t.value)
                    .find(|m| m.videos.iter().any(|v| v.season.is_some()));
            }
            if let Some(m) = &full {
                match choose_episode(m, pick, &self.services) {
                    Some(v) => video = v,
                    None => return self.fail(seq, "This series has no episodes yet."),
                }
            }
        }
        let _ = self.tx.send(Internal::Meta {
            seq,
            full: full.map(Box::new),
            video: video.clone(),
        });

        self.status(seq, "Finding sources…");
        // Files from the local library first, then the add-ons'.
        let mut streams = crate::local::streams(&meta.kind, &video.video_id);
        let agg = self.agg.streams(&addons, &meta.kind, &video.video_id).await;
        streams.extend(agg.flatten_streams());
        if streams.is_empty() {
            let why = agg
                .errors
                .first()
                .map(|e| format!(" ({e})"))
                .unwrap_or_default();
            return self.fail(seq, format!("No add-on has a source for this{why}."));
        }
        if let Some(d) = &self.resolver.debrid {
            self.status(seq, format!("Checking {}…", d.display_name()));
        }
        let total = streams.len();
        let mut list = self
            .resolver
            .candidates(streams, &RankingConfig::default())
            .await;
        crate::local::local_first(&mut list, |c| &c.addon_id);
        // Sources clearly in another audio language are tried last.
        let audio = self.services.settings().languages.audio;
        list.sort_by_key(|c| crate::langs::is_other(&crate::langs::of_stream(&c.stream), &audio));
        // Season packs: the file must be this episode.
        let wanted = video.season.zip(video.episode);
        for c in &mut list {
            c.route.set_episode(wanted);
        }
        // The source picked last time for this title goes first.
        let last = self
            .services
            .library
            .as_ref()
            .and_then(|l| l.kv_get(&last_source_kv(&meta.id)).ok().flatten());
        let mut list = prefer_last(list, last.as_deref());
        // A source picked by hand is the only one tried.
        let mut tries = AUTO_TRIES;
        if let Some(p) = &prefer
            && let Some(i) = list.iter().position(|c| {
                c.addon_name == p.addon
                    && crate::sources::stream_labels(&c.stream, &c.addon_name)
                        == (p.name.clone(), p.detail.clone())
            })
        {
            let c = list.remove(i);
            list.insert(0, c);
            tries = 1;
        }
        if list.is_empty() {
            return self.fail(
                seq,
                format!(
                    "None of the {total} sources can be played yet. Sign in to a debrid service or turn on torrent streaming in Settings."
                ),
            );
        }
        let _ = self.tx.send(Internal::Candidates {
            seq,
            list: list.clone(),
        });

        // Subtitles in their own task, so picking another source (which
        // aborts this job) doesn't lose them.
        {
            let ctx = self.clone();
            let (addons, kind, video_id) =
                (addons.clone(), meta.kind.clone(), video.video_id.clone());
            tokio::spawn(async move {
                let list = ctx.subtitles(&addons, &kind, &video_id).await;
                let _ = ctx.tx.send(Internal::Subtitles { video_id, list });
            });
        }
        self.status(seq, format!("Opening {}…", list[0].quality_line()));
        let result = if tries == 1 {
            // Keep the service's own error for a hand-picked source.
            self.resolver.resolve(&list[0]).await.map(|p| (0, p))
        } else {
            self.resolver.resolve_first(&list, 0, tries).await
        };
        match result {
            Ok((index, playable)) => {
                let _ = self.tx.send(Internal::Resolved {
                    seq,
                    index,
                    playable,
                    start: None,
                });
            }
            Err(e) => self.fail(seq, open_error(&e)),
        }
    }

    /// Subtitles from subtitle add-ons for a video.
    async fn subtitles(
        &self,
        addons: &[InstalledAddon],
        type_: &str,
        video_id: &str,
    ) -> Vec<SubtitleFile> {
        let agg = self.agg.subtitles(addons, type_, video_id, &[]).await;
        agg.results
            .into_iter()
            .flat_map(|t| {
                let addon = t.addon_name;
                t.value
                    .into_iter()
                    .map(move |s| subtitle_file(&s.url, &s.lang, &addon))
            })
            .collect()
    }
}

fn subtitle_file(url: &str, lang: &str, from: &str) -> SubtitleFile {
    let language = Language::parse(lang);
    SubtitleFile {
        url: url.to_owned(),
        title: from.to_owned(),
        lang: language.code.clone(),
    }
}

fn open_error(e: &ResolveError) -> String {
    match e {
        ResolveError::AllFailed(n) => {
            format!("None of the best {n} sources would open. Try another one from Sources.")
        }
        e => format!("Couldn't open this source: {e}. Pick another one from Sources."),
    }
}

/// The video of a series to play for `pick`.
fn choose_episode(m: &MetaItem, pick: EpisodePick, services: &Services) -> Option<VideoRef> {
    let mut eps: Vec<(u32, u32, &str)> = m
        .videos
        .iter()
        .filter_map(|v| Some((v.season?, v.episode?, v.id.as_str())))
        .filter(|e| e.0 > 0)
        .collect();
    eps.sort();
    let video = |(s, e, id): (u32, u32, &str)| VideoRef {
        video_id: id.to_owned(),
        season: Some(s),
        episode: Some(e),
    };
    let after = |s: u32, e: u32| eps.iter().copied().find(|x| (x.0, x.1) > (s, e));
    let found = match pick {
        EpisodePick::Exact(s, e) => eps
            .iter()
            .copied()
            .find(|x| (x.0, x.1) == (s, e))
            .or_else(|| after(s, e)),
        EpisodePick::Resume => {
            let lib = services.library.as_ref();
            let latest_progress = lib
                .and_then(|l| l.item_progress(&m.id).ok())
                .and_then(|p| p.into_iter().max_by_key(|p| p.updated_at))
                .map(|p| (p.updated_at, p.video));
            let latest_watched = lib
                .and_then(|l| l.watched_for_item(&m.id).ok())
                .and_then(|w| w.into_iter().max_by_key(|w| w.watched_at))
                .map(|w| (w.watched_at, w.video));
            match (latest_progress, latest_watched) {
                (Some((pt, pv)), w) if w.as_ref().is_none_or(|(wt, _)| pt >= *wt) => pv
                    .season
                    .zip(pv.episode)
                    .and_then(|(s, e)| eps.iter().copied().find(|x| (x.0, x.1) == (s, e))),
                (_, Some((_, wv))) => wv.season.zip(wv.episode).and_then(|(s, e)| after(s, e)),
                _ => None,
            }
            .or_else(|| eps.first().copied())
        }
    };
    found.or_else(|| eps.first().copied()).map(video)
}

/// The UI's episode list for a series.
pub fn episode_list(m: &MetaItem) -> Vec<Episode> {
    let mut eps: Vec<Episode> = m
        .videos
        .iter()
        .filter_map(|v| {
            let (season, number) = (v.season?, v.episode?);
            (season > 0).then(|| Episode {
                season,
                number,
                title: v
                    .title
                    .clone()
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| format!("Episode {number}")),
            })
        })
        .collect();
    eps.sort_by_key(|e| (e.season, e.number));
    eps.dedup_by_key(|e| (e.season, e.number));
    eps
}

/// The torrent engine, started the first time a torrent is played, so no
/// peer or DHT traffic happens until the user actually plays one.
struct LazyEngine {
    config: EngineConfig,
    engine: tokio::sync::OnceCell<Option<TorrentEngine>>,
}

impl LazyEngine {
    async fn get(&self) -> Option<&TorrentEngine> {
        self.engine
            .get_or_init(|| async {
                match TorrentEngine::start(self.config.clone()).await {
                    Ok(e) => {
                        tracing::info!("torrent engine started");
                        Some(e)
                    }
                    Err(e) => {
                        tracing::error!("torrent engine: {e}");
                        None
                    }
                }
            })
            .await
            .as_ref()
    }

    async fn shutdown(self) {
        if let Some(e) = self.engine.into_inner().flatten() {
            e.shutdown().await;
        }
    }
}

#[async_trait::async_trait]
impl TorrentStreamer for LazyEngine {
    fn is_enabled(&self) -> bool {
        true
    }

    async fn stream(&self, torrent: &TorrentRef) -> Result<StreamInfo, TorrentError> {
        self.get()
            .await
            .ok_or(TorrentError::Disabled)?
            .stream(torrent)
            .await
    }

    async fn stop(&self, token: &str) -> Result<(), TorrentError> {
        match self.engine.get() {
            Some(Some(e)) => e.stop(token).await,
            _ => Ok(()),
        }
    }
}

struct Worker {
    ctx: JobCtx,
    engine: Option<Arc<LazyEngine>>,
    /// Signed-in Trakt client (needs an app key and a sign-in).
    trakt: Option<Arc<TraktClient>>,
    current: Option<Current>,
    job: Option<JoinHandle<()>>,
    internal_rx: Option<mpsc::UnboundedReceiver<Internal>>,
}

impl Worker {
    async fn new(services: Services, events: std_mpsc::Sender<Event>) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("Nitebox/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        let agg = Aggregator::new(http.clone()).with_cache(ResponseCache::new(
            crate::sources::data_dir().join("cache"),
            CachePolicy::default(),
        ));
        let (tx, internal_rx) = mpsc::unbounded_channel();
        let mut w = Self {
            ctx: JobCtx {
                services,
                events,
                http,
                agg,
                resolver: Resolver::default(),
                tx,
            },
            engine: None,
            trakt: None,
            current: None,
            job: None,
            internal_rx: Some(internal_rx),
        };
        w.reconfigure().await;
        w
    }

    fn send(&self, e: Event) {
        let _ = self.ctx.events.send(e);
    }

    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Request>) {
        let mut internal = self.internal_rx.take().expect("internal receiver");
        loop {
            tokio::select! {
                r = rx.recv() => match r {
                    Some(r) => self.request(r).await,
                    None => break,
                },
                Some(i) = internal.recv() => self.internal(i),
            }
        }
        self.stop().await;
        if let Some(e) = self.engine.take().and_then(|e| Arc::try_unwrap(e).ok()) {
            e.shutdown().await;
        }
    }

    /// Build the resolver from the current settings and accounts.
    async fn reconfigure(&mut self) {
        let settings = self.ctx.services.settings();
        let want_engine = settings.torrent.enabled && TorrentEngine::is_compiled_in();
        let paths = &self.ctx.services.paths;
        let mut cfg = EngineConfig::new(
            settings
                .torrent
                .cache_dir
                .clone()
                .unwrap_or_else(|| paths.cache_dir.join("torrents")),
        );
        cfg.max_cache_bytes = settings.torrent.max_cache_bytes;
        cfg.state_dir = Some(paths.data_dir.join("torrent-state"));
        // Fall back to the next source sooner when a torrent has no peers.
        cfg.metadata_timeout = std::time::Duration::from_secs(25);
        let same = self.engine.as_ref().is_some_and(|e| {
            e.config.cache_dir == cfg.cache_dir && e.config.max_cache_bytes == cfg.max_cache_bytes
        });
        if !want_engine || !same {
            // Drop the resolver's handle so the engine can shut down.
            self.ctx.resolver.torrent = None;
            if let Some(old) = self.engine.take().and_then(|e| Arc::try_unwrap(e).ok()) {
                old.shutdown().await;
            }
        }
        if want_engine && self.engine.is_none() {
            self.engine = Some(Arc::new(LazyEngine {
                config: cfg,
                engine: tokio::sync::OnceCell::new(),
            }));
        }
        self.ctx.resolver = Resolver {
            debrid: self.ctx.services.debrid_provider(),
            torrent: self.engine.clone().map(|e| e as Arc<dyn TorrentStreamer>),
            debrid_options: Default::default(),
        };
        let services = &self.ctx.services;
        let token: Option<TraktToken> = services.accounts.get_json(Account::Trakt).ok().flatten();
        let had_trakt = self.trakt.is_some();
        let config = services.app_config();
        self.trakt = match (config.trakt(), token) {
            (Some((id, secret)), Some(token)) => Some(Arc::new(TraktClient::new(
                TraktConfig::new(id, secret),
                token,
            ))),
            _ => None,
        };
        if self.trakt.is_some() && !had_trakt {
            self.trakt_sync();
        }
        tracing::info!(resolver = ?self.ctx.resolver, trakt = self.trakt.is_some(), "playback configured");
    }

    fn abort_job(&mut self) {
        if let Some(j) = self.job.take() {
            j.abort();
        }
    }

    async fn request(&mut self, r: Request) {
        match r {
            Request::CloudList => {
                let debrid = self.ctx.resolver.debrid.clone();
                let events = self.ctx.events.clone();
                tokio::spawn(async move {
                    let result = match debrid {
                        None => Err("Sign in to a debrid service in Settings first.".to_owned()),
                        Some(d) => d
                            .cloud_list()
                            .await
                            .map(|l| (d.display_name().to_owned(), l))
                            .map_err(|e| format!("{} didn't answer: {e}", d.display_name())),
                    };
                    let _ = events.send(Event::CloudList(result));
                });
            }
            Request::CloudFiles(item) => {
                let debrid = self.ctx.resolver.debrid.clone();
                let events = self.ctx.events.clone();
                tokio::spawn(async move {
                    let result = match debrid {
                        None => Err("Not signed in to a debrid service.".to_owned()),
                        Some(d) => d.cloud_files(&item).await.map_err(|e| e.to_string()),
                    };
                    let _ = events.send(Event::CloudFiles {
                        item: item.id.clone(),
                        result,
                    });
                });
            }
            Request::OpenLink { seq, title, source } => {
                self.stop().await;
                let id = match &*source {
                    LinkSource::Cloud { item, file } => format!("cloud:{}:{}", item.id, file.id),
                    LinkSource::Link(l) => l.id(),
                };
                let meta = ItemMeta {
                    id: id.clone(),
                    kind: LINK_KIND.into(),
                    name: title,
                    poster: None,
                    background: None,
                    year: None,
                };
                self.current = Some(Current {
                    seq,
                    meta,
                    full: None,
                    video: VideoRef::movie(&id),
                    candidates: Vec::new(),
                    subtitles: Vec::new(),
                    playing: None,
                    last: None,
                    scrobbled: None,
                    skip_search: None,
                });
                let ctx = self.ctx.clone();
                self.job = Some(tokio::spawn(async move {
                    let result = match *source {
                        LinkSource::Cloud { item, file } => match &ctx.resolver.debrid {
                            Some(d) => d
                                .cloud_link(&item, &file)
                                .await
                                .map(|l| Playable {
                                    url: l.url,
                                    headers: Vec::new(),
                                    filename: l.filename,
                                    size: l.size,
                                    via: mp_core::streams::Via::Debrid {
                                        provider: d.display_name(),
                                    },
                                })
                                .map_err(|e| format!("{} couldn't give a link: {e}", d.display_name())),
                            None => Err("Not signed in to a debrid service.".into()),
                        },
                        LinkSource::Link(crate::links::Link::Url(url)) => Ok(Playable {
                            url,
                            headers: Vec::new(),
                            filename: None,
                            size: None,
                            via: mp_core::streams::Via::Direct,
                        }),
                        LinkSource::Link(crate::links::Link::Torrent { torrent, .. }) => ctx
                            .resolver
                            .resolve_torrent(&torrent)
                            .await
                            .map_err(|e| match e {
                                mp_core::streams::ResolveError::TorrentOff => "Sign in to a debrid service, or turn on built-in torrent streaming in Settings, to play torrents.".to_owned(),
                                e => format!("Couldn't open it: {e}"),
                            }),
                    };
                    match result {
                        Ok(playable) => {
                            let _ = ctx.tx.send(Internal::Resolved {
                                seq,
                                index: 0,
                                playable,
                                start: None,
                            });
                        }
                        Err(message) => ctx.fail(seq, message),
                    }
                }));
            }
            Request::Open { seq, item } => {
                self.stop().await;
                let meta = ItemMeta {
                    id: item.id.clone(),
                    kind: item.type_.clone(),
                    name: item.name.clone(),
                    poster: item.poster.clone(),
                    background: item.background.clone(),
                    year: item.year.clone(),
                };
                self.current = Some(Current {
                    seq,
                    meta: meta.clone(),
                    full: None,
                    video: VideoRef::movie(&item.id),
                    candidates: Vec::new(),
                    subtitles: Vec::new(),
                    playing: None,
                    last: None,
                    scrobbled: None,
                    skip_search: None,
                });
                self.job = Some(tokio::spawn(self.ctx.clone().open(
                    seq,
                    meta,
                    None,
                    item.episode,
                    item.prefer,
                )));
            }
            Request::Episode {
                seq,
                season,
                number,
            } => {
                if self.current.is_none() {
                    return;
                }
                self.abort_job();
                self.save_progress(true);
                self.end_scrobble();
                self.release().await;
                let Some(cur) = self.current.as_mut() else {
                    return;
                };
                cur.seq = seq;
                cur.candidates.clear();
                cur.last = None;
                let (meta, full) = (cur.meta.clone(), cur.full.clone());
                self.job = Some(tokio::spawn(self.ctx.clone().open(
                    seq,
                    meta,
                    full,
                    EpisodePick::Exact(season, number),
                    None,
                )));
            }
            Request::Pick {
                seq,
                index,
                position,
            } => {
                let Some(c) = self
                    .current
                    .as_ref()
                    .and_then(|c| c.candidates.get(index))
                    .cloned()
                else {
                    return;
                };
                self.abort_job();
                self.release().await;
                if let Some(cur) = self.current.as_mut() {
                    cur.seq = seq;
                }
                let ctx = self.ctx.clone();
                self.job = Some(tokio::spawn(async move {
                    ctx.status(seq, format!("Opening {}…", c.quality_line()));
                    match ctx.resolver.resolve(&c).await {
                        Ok(playable) => {
                            let start = (position > 1.0).then_some(position);
                            let _ = ctx.tx.send(Internal::Resolved {
                                seq,
                                index,
                                playable,
                                start,
                            });
                        }
                        Err(e) => ctx.fail(seq, format!("Couldn't open that source: {e}")),
                    }
                }));
            }
            Request::Progress {
                position,
                duration,
                paused,
            } => {
                if let Some(cur) = self.current.as_mut() {
                    cur.last = Some((position, duration));
                }
                if position >= SKIP_SEARCH_AFTER && duration > 0.0 {
                    self.find_segments(duration);
                }
                let changed = self
                    .current
                    .as_ref()
                    .is_some_and(|c| c.playing.is_some() && c.scrobbled != Some(paused));
                if changed {
                    self.scrobble(if paused {
                        ScrobbleAction::Pause
                    } else {
                        ScrobbleAction::Start
                    });
                    if let Some(cur) = self.current.as_mut() {
                        cur.scrobbled = Some(paused);
                    }
                }
                self.save_progress(false);
            }
            Request::FindSubtitles { lang } => self.find_subtitles(lang),
            Request::Stop => self.stop().await,
            Request::Reconfigure => self.reconfigure().await,
        }
    }

    fn internal(&mut self, i: Internal) {
        let Some(cur) = self.current.as_mut() else {
            return;
        };
        match i {
            Internal::Meta { seq, full, video } if seq == cur.seq => {
                let (episodes, index) = match &full {
                    Some(m) => {
                        let eps = episode_list(m);
                        let index = eps.iter().position(|e| {
                            Some(e.season) == video.season && Some(e.number) == video.episode
                        });
                        (eps, index)
                    }
                    None => (Vec::new(), None),
                };
                cur.full = full.map(|m| *m);
                cur.video = video;
                self.send(Event::Episodes {
                    seq,
                    episodes,
                    index,
                });
            }
            Internal::Candidates { seq, list } if seq == cur.seq => {
                let rows = list
                    .iter()
                    .map(|c| SourceRow {
                        label: c.quality_line(),
                        detail: source_detail(
                            c,
                            self.ctx.resolver.debrid.as_ref().map(|d| d.display_name()),
                        ),
                    })
                    .collect();
                cur.candidates = list;
                self.send(Event::Sources { seq, list: rows });
            }
            Internal::Subtitles { video_id, list } if video_id == cur.video.video_id => {
                cur.subtitles = list.clone();
                if cur.playing.is_some() && !list.is_empty() {
                    let _ = self
                        .ctx
                        .events
                        .send(Event::Subtitles { seq: cur.seq, list });
                }
            }
            Internal::Segments { video_id, list } if video_id == cur.video.video_id => {
                if !list.is_empty() {
                    let _ = self.ctx.events.send(Event::Segments { seq: cur.seq, list });
                }
            }
            Internal::Resolved {
                seq,
                index,
                playable,
                start,
            } if seq == cur.seq => {
                // The stream's own subtitles first, then the add-ons'.
                let mut subs: Vec<SubtitleFile> = cur
                    .candidates
                    .get(index)
                    .map(|c| {
                        c.stream
                            .subtitles
                            .iter()
                            .map(|s| subtitle_file(&s.url, &s.lang, &c.addon_name))
                            .collect()
                    })
                    .unwrap_or_default();
                subs.extend(cur.subtitles.iter().cloned());
                let start = match start {
                    Some(t) => Some(format!("{t:.1}")),
                    None => self.ctx.services.library.as_ref().and_then(|l| {
                        let p = l.progress(&cur.meta.id, &cur.video.video_id).ok()??;
                        if p.duration_ms == REMOTE_PROGRESS_SCALE {
                            Some(format!("{:.2}%", p.fraction() * 100.0))
                        } else {
                            (p.position_ms >= MIN_RESUME_MS)
                                .then(|| format!("{:.1}", p.position_ms as f64 / 1000.0))
                        }
                    }),
                };
                tracing::info!(url = %playable.url, via = ?playable.via, ?start, "ready to play");
                let event = Event::Ready {
                    seq,
                    url: playable.url.clone(),
                    headers: mpv_header_fields(&playable.headers),
                    start,
                    subtitles: subs,
                    source: index,
                };
                if let (Some(l), Some(c)) = (
                    self.ctx.services.library.as_ref(),
                    cur.candidates.get(index),
                ) && let Err(e) = l.kv_set(&last_source_kv(&cur.meta.id), &source_key(c))
                {
                    tracing::debug!("remember source: {e}");
                }
                cur.playing = Some(playable);
                self.send(event);
            }
            _ => {}
        }
    }

    /// Search OpenSubtitles and add the best match (one download from the
    /// daily quota). Does nothing without an API key.
    fn find_subtitles(&mut self, lang: String) {
        let Some(cur) = self.current.as_ref() else {
            return;
        };
        let config = self.ctx.services.app_config();
        let Some(key) = config.opensubtitles_api_key() else {
            tracing::debug!("no OpenSubtitles key: online subtitle search is off");
            return;
        };
        if cur.subtitles.iter().any(|s| s.lang == lang) {
            return;
        }
        let client = OpenSubtitles::new(key, config.opensubtitles_user_agent());
        let wanted = Language::parse(&lang);
        let query = Query {
            imdb_id: cur.meta.id.starts_with("tt").then(|| cur.meta.id.clone()),
            season: cur.video.season,
            episode: cur.video.episode,
            query: (!cur.meta.id.starts_with("tt")).then(|| cur.meta.name.clone()),
            languages: vec![wanted.clone()],
            exclude_machine_translated: true,
            ..Default::default()
        };
        let (seq, events) = (cur.seq, self.ctx.events.clone());
        tokio::spawn(async move {
            let found = match client.search(&query).await {
                Ok(t) => t,
                Err(e) => return tracing::warn!("OpenSubtitles search: {e}"),
            };
            let Some(best) = rank_tracks(found, std::slice::from_ref(&wanted), false)
                .into_iter()
                .next()
            else {
                return tracing::info!(lang = %wanted.code, "OpenSubtitles: nothing found");
            };
            match client.resolve(best).await {
                Ok(t) => {
                    if let Some(url) = t.url {
                        let file = SubtitleFile {
                            url,
                            title: "OpenSubtitles".into(),
                            lang: t.language.code.clone(),
                        };
                        let _ = events.send(Event::Subtitles {
                            seq,
                            list: vec![file],
                        });
                    }
                }
                Err(e) => tracing::warn!("OpenSubtitles download: {e}"),
            }
        });
    }

    /// Save the resume point; `notify` tells the UI to refresh "continue
    /// watching" (on stop and episode changes, not every periodic save).
    fn save_progress(&mut self, notify: bool) {
        let Some(cur) = self.current.as_ref() else {
            return;
        };
        let (Some((pos, dur)), Some(lib)) = (cur.last, self.ctx.services.library.as_ref()) else {
            return;
        };
        if dur <= 0.0 || cur.playing.is_none() || cur.meta.kind == LINK_KIND {
            return;
        }
        match lib.report_progress(
            &cur.meta,
            &cur.video,
            (pos * 1000.0) as i64,
            (dur * 1000.0) as i64,
            now_ms(),
        ) {
            Ok(_) if notify => self.send(Event::LibraryChanged),
            Ok(_) => {}
            Err(e) => tracing::warn!("save progress: {e}"),
        }
    }

    /// Look up skip times once per video: the season's fingerprint cache
    /// and AniSkip first, then (in the background) decode this episode's
    /// audio and compare it with the season's other episodes.
    fn find_segments(&mut self, duration: f64) {
        let Some(cur) = self.current.as_mut() else {
            return;
        };
        let Some(playing) = cur.playing.as_ref() else {
            return;
        };
        if cur.skip_search.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        cur.skip_search = Some(cancel.clone());
        let opts = self.ctx.services.settings().playback;
        let video = cur.video.clone();
        let show = cur.meta.id.clone();
        let data_dir = self.ctx.services.paths.data_dir.clone();
        let tmp_dir = self.ctx.services.paths.cache_dir.clone();
        let tx = self.ctx.tx.clone();
        // Decoding a torrent's ends would compete with playback for peers.
        let analyse = opts.detect_intros_locally
            && video.season.is_some()
            && !matches!(playing.via, mp_core::streams::Via::Torrent { .. });
        let url = playing.url.clone();
        let headers = mpv_header_fields(&playing.headers);
        tokio::spawn(async move {
            let mut found = Vec::new();
            if opts.use_aniskip {
                found.extend(skipfind::aniskip(&show, video.episode, duration).await);
            }
            let Some(season) = video.season else {
                let _ = tx.send(Internal::Segments {
                    video_id: video.video_id,
                    list: found,
                });
                return;
            };
            let key = video.video_id.clone();
            found.extend(skipfind::cached(&data_dir, &show, season, &key));
            let _ = tx.send(Internal::Segments {
                video_id: key.clone(),
                list: found.clone(),
            });
            if !analyse || skipfind::analysed(&data_dir, &show, season, &key) {
                return;
            }
            let result = tokio::task::spawn_blocking(move || {
                skipfind::Analysis {
                    data_dir: &data_dir,
                    tmp_dir: &tmp_dir,
                    show: &show,
                    season,
                    key: &key,
                    url: &url,
                    headers: &headers,
                    duration,
                    cancel: &cancel,
                }
                .run()
            })
            .await;
            match result {
                Ok(Ok(list)) if !list.is_empty() => {
                    found.extend(list);
                    let _ = tx.send(Internal::Segments {
                        video_id: video.video_id,
                        list: found,
                    });
                }
                Ok(Ok(_)) => tracing::debug!("no intro match yet"),
                Ok(Err(e)) => tracing::debug!("intro detection: {e}"),
                Err(e) => tracing::warn!("intro detection task: {e}"),
            }
        });
    }

    /// Stop the torrent (if any) behind what is playing.
    async fn release(&mut self) {
        if let Some(cancel) = self.current.as_mut().and_then(|c| c.skip_search.take()) {
            cancel.store(true, Ordering::Relaxed);
        }
        let Some(p) = self.current.as_mut().and_then(|c| c.playing.take()) else {
            return;
        };
        self.ctx.resolver.release(&p).await;
    }

    async fn stop(&mut self) {
        self.abort_job();
        self.save_progress(true);
        let was_playing = self.end_scrobble();
        self.release().await;
        self.current = None;
        if was_playing {
            self.trakt_sync();
        }
    }

    /// Tell Trakt the video stopped (watched past 80%: added to history).
    /// Returns whether anything was scrobbled.
    fn end_scrobble(&mut self) -> bool {
        let started = self.current.as_ref().is_some_and(|c| c.scrobbled.is_some());
        if started {
            self.scrobble(ScrobbleAction::Stop);
            if let Some(c) = self.current.as_mut() {
                c.scrobbled = None;
            }
        }
        started
    }

    /// Trakt is one person's history: only the main profile uses it.
    fn trakt_profile(&self) -> bool {
        self.ctx.services.profile().id == mp_core::settings::settings::MAIN_PROFILE
    }

    fn scrobble(&self, action: ScrobbleAction) {
        let (Some(trakt), Some(cur)) = (self.trakt.clone(), self.current.as_ref()) else {
            return;
        };
        if !self.trakt_profile() {
            return;
        }
        let Some(target) = ScrobbleTarget::from_library(&cur.meta, &cur.video) else {
            return;
        };
        let progress = cur.last.map_or(0.0, |(p, d)| {
            if d > 0.0 {
                (p / d * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            }
        });
        let accounts = self.ctx.services.accounts.clone();
        tokio::spawn(async move {
            if let Err(e) = trakt.scrobble(action, &target, progress).await {
                tracing::warn!("Trakt scrobble: {e}");
            }
            save_trakt_token(&accounts, &trakt).await;
        });
    }

    /// Two-way sync of watched history and progress with Trakt.
    fn trakt_sync(&self) {
        let (Some(trakt), Some(lib)) = (self.trakt.clone(), self.ctx.services.library.clone())
        else {
            return;
        };
        if !self.trakt_profile() {
            return;
        }
        let accounts = self.ctx.services.accounts.clone();
        let events = self.ctx.events.clone();
        tokio::spawn(async move {
            match TraktSync::run(&lib, &trakt, now_ms()).await {
                Ok(r) => {
                    tracing::info!(?r, "Trakt sync");
                    if r.pulled_watched > 0 || r.pulled_progress > 0 {
                        let _ = events.send(Event::LibraryChanged);
                    }
                }
                Err(e) => tracing::warn!("Trakt sync: {e}"),
            }
            save_trakt_token(&accounts, &trakt).await;
        });
    }
}

/// Keep a refreshed Trakt token.
async fn save_trakt_token(accounts: &mp_core::settings::Accounts, trakt: &TraktClient) {
    let token = trakt.token().await;
    let stored: Option<TraktToken> = accounts.get_json(Account::Trakt).ok().flatten();
    if stored.as_ref() != Some(&token)
        && let Err(e) = accounts.set_json(Account::Trakt, &token)
    {
        tracing::warn!("save Trakt token: {e}");
    }
}

/// Start looking for skip times once this far in (so decoding never
/// competes with starting playback).
const SKIP_SEARCH_AFTER: f64 = 20.0;

pub(crate) fn last_source_kv(item_id: &str) -> String {
    format!("last-source:{item_id}")
}

/// What identifies "the same source" across episodes and visits: the
/// add-on plus its binge group (same release group / quality), else the
/// quality line.
pub(crate) fn source_key(c: &Candidate) -> String {
    let group = c
        .stream
        .behavior_hints
        .binge_group
        .clone()
        .unwrap_or_else(|| c.quality_line());
    format!("{}|{group}", c.addon_id)
}

/// Move the candidate matching `last` (a [`source_key`]) to the front.
fn prefer_last(mut list: Vec<Candidate>, last: Option<&str>) -> Vec<Candidate> {
    if let Some(i) = last.and_then(|k| list.iter().position(|c| source_key(c) == k))
        && i > 0
    {
        let c = list.remove(i);
        list.insert(0, c);
    }
    list
}

/// "TorBox, cached · Torrentio · Some.Release.Name.mkv": how it plays
/// (TorBox / P2P / Direct), the add-on, the release.
fn source_detail(c: &Candidate, provider: Option<&str>) -> String {
    use mp_core::streams::Route;
    let how = match &c.route {
        Route::Direct { .. } => "Direct".to_owned(),
        Route::Debrid(_) => {
            let p = provider.unwrap_or("Debrid");
            if c.attrs.cached {
                format!("{p}, cached")
            } else {
                p.to_owned()
            }
        }
        Route::Torrent(_) => "P2P".to_owned(),
    };
    match c.title_line() {
        Some(t) => format!("{how} · {} · {t}", c.addon_name),
        None => format!("{how} · {}", c.addon_name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mp_core::addons::{AddonStream, Stream};
    use mp_core::streams::{Capabilities, candidates};

    fn stream(name: &str, group: Option<&str>) -> AddonStream {
        let mut st: Stream =
            serde_json::from_value(serde_json::json!({"url": "https://x/v.mp4", "name": name}))
                .unwrap();
        st.behavior_hints.binge_group = group.map(str::to_owned);
        AddonStream {
            addon_id: "a".into(),
            addon_name: "A".into(),
            stream: st,
        }
    }

    #[test]
    fn last_source_goes_first() {
        let list = candidates(
            vec![
                stream("2160p", None),
                stream("1080p", Some("grp-1080")),
                stream("720p", None),
            ],
            &Default::default(),
            &RankingConfig::default(),
            Capabilities::default(),
        );
        assert_eq!(source_key(&list[1]), "a|grp-1080");
        let out = prefer_last(list.clone(), Some("a|grp-1080"));
        assert_eq!(out[0].quality_line(), "1080p");
        assert_eq!(out[1].quality_line(), "4K");
        let out = prefer_last(list.clone(), Some("a|720p"));
        assert_eq!(out[0].quality_line(), "720p");
        let out = prefer_last(list, Some("gone"));
        assert_eq!(out[0].quality_line(), "4K");
    }
}
