//! From add-on streams to something the player can open.
//!
//! Add-ons answer a stream request with a mix of direct links and torrents.
//! This crate decides how each one can be played with what the user has set
//! up, ranks them, and resolves the chosen one to a URL:
//!
//! * a direct `url` plays as is (with the add-on's proxy headers);
//! * a torrent goes to the user's debrid service when one is signed in,
//!   which hands back an HTTPS link;
//! * otherwise a torrent goes to the built-in engine, when it is switched
//!   on, which serves it on a local URL while it downloads.
//!
//! Streams that can't be played with the current setup are kept out of the
//! list rather than failing later. Nothing here finds or ships content: the
//! streams always come from add-ons the user installed.

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use mp_addons::ranking::{RankingConfig, StreamAttributes, info_hash, rank_by};
use mp_addons::{AddonStream, Stream, StreamSource};
use mp_debrid::{Availability, DebridError, DebridProvider, InfoHash, ResolveOptions, TorrentRef};
use mp_torrent::{StreamInfo, TorrentEngine, TorrentError};

/// How a stream would be played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// An HTTP(S) or other URL mpv opens itself.
    Direct {
        url: String,
        headers: Vec<(String, String)>,
    },
    /// A torrent resolved by the user's debrid service.
    Debrid(TorrentRef),
    /// A torrent streamed by the built-in engine.
    Torrent(TorrentRef),
}

impl Route {
    /// Tell a torrent route which episode is wanted (season packs).
    pub fn set_episode(&mut self, episode: Option<(u32, u32)>) {
        if let Route::Debrid(t) | Route::Torrent(t) = self {
            t.episode = episode;
        }
    }
}

/// What the user has available to play torrents with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Capabilities {
    pub debrid: bool,
    pub torrent_engine: bool,
}

/// The route for `stream`, or `None` when it can't be played with `caps`
/// (or at all: YouTube ids and external web pages are not played in-app).
pub fn route(stream: &Stream, caps: Capabilities) -> Option<Route> {
    match &stream.source {
        StreamSource::Url { url } => {
            let headers = stream
                .behavior_hints
                .proxy_headers
                .as_ref()
                .map(|h| {
                    let mut v: Vec<(String, String)> = h
                        .request
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    v.sort();
                    v
                })
                .unwrap_or_default();
            Some(Route::Direct {
                url: url.clone(),
                headers,
            })
        }
        StreamSource::Torrent {
            info_hash,
            file_idx,
            sources,
        } => {
            let hash: InfoHash = info_hash.parse().ok()?;
            let mut t = TorrentRef::new(hash);
            t.file_idx = *file_idx;
            t.filename = stream.behavior_hints.filename.clone();
            t.trackers = trackers(sources);
            if caps.debrid {
                Some(Route::Debrid(t))
            } else if caps.torrent_engine {
                Some(Route::Torrent(t))
            } else {
                None
            }
        }
        StreamSource::YouTube { .. } | StreamSource::External { .. } => None,
    }
}

/// Tracker URLs from a Stremio `sources` list (`tracker:udp://...`;
/// `dht:<hash>` entries need nothing extra).
fn trackers(sources: &[String]) -> Vec<String> {
    sources
        .iter()
        .filter_map(|s| s.strip_prefix("tracker:"))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// A playable stream, ranked, with how it would be played.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub addon_id: String,
    pub addon_name: String,
    pub stream: Stream,
    pub attrs: StreamAttributes,
    pub route: Route,
}

impl Candidate {
    /// One line for a source list, e.g. "1080p · HEVC · HDR10 · 2.1 GB".
    pub fn quality_line(&self) -> String {
        // "Cached" is part of the source line instead.
        let mut parts: Vec<String> = self
            .attrs
            .badges()
            .into_iter()
            .filter(|b| b != "Cached")
            .collect();
        if parts.is_empty() {
            parts.push(
                first_line(self.stream.name.as_deref())
                    .unwrap_or("Stream")
                    .to_owned(),
            );
        }
        parts.join(" · ")
    }

    /// Where it comes from, e.g. "Debrid (cached) · Torrentio" or
    /// "Torrent · My add-on".
    pub fn source_line(&self) -> String {
        let how = match &self.route {
            Route::Direct { .. } => "Direct",
            Route::Debrid(_) if self.attrs.cached => "Debrid, cached",
            Route::Debrid(_) => "Debrid",
            Route::Torrent(_) => "Torrent",
        };
        format!("{how} · {}", self.addon_name)
    }

    /// The add-on's own title text, first line (often the release name).
    pub fn title_line(&self) -> Option<&str> {
        first_line(
            self.stream
                .title
                .as_deref()
                .or(self.stream.description.as_deref()),
        )
    }
}

fn first_line(s: Option<&str>) -> Option<&str> {
    s.and_then(|s| s.lines().map(str::trim).find(|l| !l.is_empty()))
}

/// Info hashes of the torrent streams, in order, without duplicates.
pub fn torrent_hashes(streams: &[AddonStream]) -> Vec<InfoHash> {
    let mut seen = HashSet::new();
    streams
        .iter()
        .filter_map(|s| info_hash(&s.stream))
        .filter(|h| seen.insert(h.clone()))
        .filter_map(|h| h.parse().ok())
        .collect()
}

/// Rank `streams` (cached on the debrid service first, then resolution,
/// size and codec) and drop those that can't be played with `caps`.
pub fn candidates(
    streams: Vec<AddonStream>,
    cached: &HashSet<String>,
    config: &RankingConfig,
    caps: Capabilities,
) -> Vec<Candidate> {
    rank_by(streams, |s| &s.stream, cached, config)
        .into_iter()
        .filter_map(|r| {
            let route = route(&r.item.stream, caps)?;
            Some(Candidate {
                addon_id: r.item.addon_id,
                addon_name: r.item.addon_name,
                stream: r.item.stream,
                attrs: r.attrs,
                route,
            })
        })
        .collect()
}

/// How a resolved stream is being played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Via {
    Direct,
    Debrid {
        provider: &'static str,
    },
    /// Built-in engine; the token stops the torrent when playback ends.
    Torrent {
        token: String,
    },
}

/// A URL ready for the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Playable {
    pub url: String,
    /// HTTP request headers mpv must send.
    pub headers: Vec<(String, String)>,
    pub filename: Option<String>,
    pub size: Option<u64>,
    pub via: Via,
}

#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    #[error("{0}")]
    Debrid(#[from] DebridError),
    #[error("{0}")]
    Torrent(#[from] TorrentError),
    #[error("no debrid service is signed in")]
    NoDebrid,
    #[error("torrent streaming is turned off")]
    TorrentOff,
    #[error("none of the {0} sources could be opened")]
    AllFailed(usize),
    #[error("no playable sources")]
    NoCandidates,
}

/// Anything that can stream a torrent on a local URL. Implemented by
/// [`TorrentEngine`]; tests use a fake.
#[async_trait]
pub trait TorrentStreamer: Send + Sync {
    fn is_enabled(&self) -> bool;
    async fn stream(&self, torrent: &TorrentRef) -> Result<StreamInfo, TorrentError>;
    async fn stop(&self, token: &str) -> Result<(), TorrentError>;
}

#[async_trait]
impl TorrentStreamer for TorrentEngine {
    fn is_enabled(&self) -> bool {
        TorrentEngine::is_enabled(self)
    }
    async fn stream(&self, torrent: &TorrentRef) -> Result<StreamInfo, TorrentError> {
        TorrentEngine::stream(self, torrent).await
    }
    async fn stop(&self, token: &str) -> Result<(), TorrentError> {
        TorrentEngine::stop(self, token).await
    }
}

/// Resolves candidates with the user's debrid service and torrent engine.
#[derive(Clone, Default)]
pub struct Resolver {
    pub debrid: Option<Arc<dyn DebridProvider>>,
    pub torrent: Option<Arc<dyn TorrentStreamer>>,
    pub debrid_options: ResolveOptions,
}

impl std::fmt::Debug for Resolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resolver")
            .field("debrid", &self.debrid.as_ref().map(|d| d.id()))
            .field("torrent", &self.torrent.as_ref().map(|t| t.is_enabled()))
            .finish()
    }
}

impl Resolver {
    pub fn capabilities(&self) -> Capabilities {
        Capabilities {
            debrid: self.debrid.is_some(),
            torrent_engine: self.torrent.as_ref().is_some_and(|t| t.is_enabled()),
        }
    }

    /// Which of the streams' torrents the debrid service has cached
    /// (lower-case hashes). Empty without a service, when it can't tell, or
    /// when the check fails.
    pub async fn cached_hashes(&self, streams: &[AddonStream]) -> HashSet<String> {
        let Some(d) = &self.debrid else {
            return HashSet::new();
        };
        let hashes = torrent_hashes(streams);
        if hashes.is_empty() {
            return HashSet::new();
        }
        match d.check_cached(&hashes).await {
            Ok(av) => hashes
                .iter()
                .zip(av)
                .filter(|(_, a)| *a == Availability::Cached)
                .map(|(h, _)| h.as_str().to_ascii_lowercase())
                .collect(),
            Err(e) => {
                tracing::debug!("{}: cache check failed: {e}", d.id());
                HashSet::new()
            }
        }
    }

    /// Rank and filter streams for this resolver, checking the debrid cache.
    pub async fn candidates(
        &self,
        streams: Vec<AddonStream>,
        config: &RankingConfig,
    ) -> Vec<Candidate> {
        let cached = self.cached_hashes(&streams).await;
        candidates(streams, &cached, config, self.capabilities())
    }

    /// Resolve one candidate to a URL.
    /// Play a torrent that came from a pasted magnet or hash: through the
    /// debrid service when signed in, else the built-in engine (if on).
    pub async fn resolve_torrent(&self, t: &TorrentRef) -> Result<Playable, ResolveError> {
        let caps = self.capabilities();
        let route = if caps.debrid {
            Route::Debrid(t.clone())
        } else if caps.torrent_engine {
            Route::Torrent(t.clone())
        } else {
            return Err(ResolveError::TorrentOff);
        };
        self.resolve_route(&route, t.filename.clone(), None).await
    }

    pub async fn resolve(&self, c: &Candidate) -> Result<Playable, ResolveError> {
        self.resolve_route(
            &c.route,
            c.stream.behavior_hints.filename.clone(),
            c.stream.behavior_hints.video_size,
        )
        .await
    }

    async fn resolve_route(
        &self,
        route: &Route,
        filename: Option<String>,
        size: Option<u64>,
    ) -> Result<Playable, ResolveError> {
        match route {
            Route::Direct { url, headers } => Ok(Playable {
                url: url.clone(),
                headers: headers.clone(),
                filename,
                size,
                via: Via::Direct,
            }),
            Route::Debrid(t) => {
                let d = self.debrid.as_ref().ok_or(ResolveError::NoDebrid)?;
                let link = d.resolve(t, &self.debrid_options).await?;
                Ok(Playable {
                    url: link.url,
                    headers: Vec::new(),
                    filename: link.filename,
                    size: link.size,
                    via: Via::Debrid {
                        provider: d.display_name(),
                    },
                })
            }
            Route::Torrent(t) => {
                let e = self
                    .torrent
                    .as_ref()
                    .filter(|e| e.is_enabled())
                    .ok_or(ResolveError::TorrentOff)?;
                let info = e.stream(t).await?;
                Ok(Playable {
                    url: info.url,
                    headers: Vec::new(),
                    filename: Some(info.filename),
                    size: Some(info.size),
                    via: Via::Torrent { token: info.token },
                })
            }
        }
    }

    /// Resolve the first candidate that works, trying at most `max_tries`
    /// from `start`. Returns the index used with the result.
    pub async fn resolve_first(
        &self,
        list: &[Candidate],
        start: usize,
        max_tries: usize,
    ) -> Result<(usize, Playable), ResolveError> {
        if list.get(start).is_none() {
            return Err(ResolveError::NoCandidates);
        }
        let mut tried = 0;
        let mut last = None;
        for (i, c) in list.iter().enumerate().skip(start).take(max_tries.max(1)) {
            tried += 1;
            match self.resolve(c).await {
                Ok(p) => return Ok((i, p)),
                Err(e) => {
                    tracing::warn!(source = %c.source_line(), "could not open source: {e}");
                    last = Some(e);
                }
            }
        }
        match (tried, last) {
            (1, Some(e)) => Err(e),
            _ => Err(ResolveError::AllFailed(tried)),
        }
    }

    /// Stop what [`Resolver::resolve`] started for a playable, if anything.
    pub async fn release(&self, p: &Playable) {
        if let (Via::Torrent { token }, Some(e)) = (&p.via, &self.torrent)
            && let Err(err) = e.stop(token).await
        {
            tracing::debug!("stop torrent: {err}");
        }
    }
}

/// mpv's `http-header-fields` value for `headers` ("" for none).
pub fn mpv_header_fields(headers: &[(String, String)]) -> String {
    headers
        .iter()
        // mpv splits the list on commas; drop values it would mangle.
        .filter(|(k, v)| !k.contains([',', ':', '\n']) && !v.contains([',', '\n']))
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests;
