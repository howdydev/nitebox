//! Built-in torrent streaming.
//!
//! The app finds torrents only through add-ons; this crate never searches for
//! or ships any content. Given a torrent the user picked, [`TorrentEngine`]
//! downloads just the chosen file, prioritising the pieces around where the
//! player is reading, and serves it on a local HTTP URL that mpv can open
//! and seek in while the download is still running.
//!
//! The engine can be switched off at runtime ([`EngineConfig::enabled`]),
//! in which case it never opens a peer connection, and compiled out
//! entirely by building without the `engine` feature.

pub mod cache;
mod range;
pub mod server;

#[cfg(feature = "engine")]
mod engine;

use std::net::{Ipv4Addr, SocketAddr};
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

pub use cache::CleanupReport;
pub use mp_debrid::{InfoHash, TorrentRef};
pub use range::ByteRange;
pub use server::{StreamServer, StreamSource};

/// Engine settings, usually from the user's preferences.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// When false the engine stays off: no peers, no listening port.
    pub enabled: bool,
    /// Where torrent data is downloaded, one folder per torrent.
    pub cache_dir: PathBuf,
    /// Least-recently-used torrents are deleted past this size.
    pub max_cache_bytes: u64,
    /// Where DHT state is kept between runs; `None` keeps nothing.
    pub state_dir: Option<PathBuf>,
    /// TCP ports to accept incoming peers on; `None` for outgoing only.
    pub listen_port_range: Option<Range<u16>>,
    pub enable_upnp: bool,
    /// Address of the local stream server. Keep it on loopback.
    pub http_bind: SocketAddr,
    /// How long to wait for a magnet's metadata from peers.
    pub metadata_timeout: Duration,
}

impl EngineConfig {
    pub fn new(cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            enabled: true,
            cache_dir: cache_dir.into(),
            max_cache_bytes: 10 * 1024 * 1024 * 1024,
            state_dir: None,
            listen_port_range: Some(42_000..42_100),
            enable_upnp: false,
            http_bind: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            metadata_timeout: Duration::from_secs(60),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TorrentError {
    /// Switched off in settings, or not compiled into this build.
    #[error("torrent streaming is turned off")]
    Disabled,
    #[error("timed out waiting for torrent metadata")]
    MetadataTimeout,
    #[error("no playable file in torrent")]
    NoPlayableFile,
    #[error("unknown stream")]
    UnknownStream,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("torrent engine error: {0}")]
    Engine(String),
}

impl From<mp_debrid::DebridError> for TorrentError {
    fn from(e: mp_debrid::DebridError) -> Self {
        match e {
            mp_debrid::DebridError::NoPlayableFile => TorrentError::NoPlayableFile,
            e => TorrentError::Engine(e.to_string()),
        }
    }
}

/// A stream ready for the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamInfo {
    /// Identifies the stream for [`TorrentEngine::stats`] and
    /// [`TorrentEngine::stop`].
    pub token: String,
    /// `http://127.0.0.1:<port>/stream/<token>/<file name>`
    pub url: String,
    pub info_hash: InfoHash,
    /// Index of the file in the torrent.
    pub file_idx: u32,
    pub filename: String,
    pub size: u64,
}

/// Download state of a stream, for a buffering indicator.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamStats {
    /// Bytes of the streamed file already downloaded and verified.
    pub file_downloaded: u64,
    pub file_size: u64,
    pub download_mbps: f64,
    pub upload_mbps: f64,
    pub peers: usize,
}

/// The torrent streaming engine. Cheap to keep around when disabled.
pub struct TorrentEngine {
    config: EngineConfig,
    #[cfg(feature = "engine")]
    live: Option<engine::Live>,
}

impl TorrentEngine {
    /// Whether this build includes the peer-to-peer engine at all.
    pub const fn is_compiled_in() -> bool {
        cfg!(feature = "engine")
    }

    /// Start the engine, or return a disabled one when the config says so
    /// or the build has no engine.
    pub async fn start(config: EngineConfig) -> Result<Self, TorrentError> {
        #[cfg(feature = "engine")]
        {
            let live = if config.enabled {
                Some(engine::Live::start(&config).await?)
            } else {
                None
            };
            Ok(Self { config, live })
        }
        #[cfg(not(feature = "engine"))]
        {
            Ok(Self { config })
        }
    }

    pub fn is_enabled(&self) -> bool {
        #[cfg(feature = "engine")]
        {
            self.live.is_some()
        }
        #[cfg(not(feature = "engine"))]
        {
            false
        }
    }

    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    /// Start streaming the file of `torrent` that the add-on asked for
    /// (`file_idx`, then `filename`, then the largest video). Returns once
    /// the URL can be opened; the player will block on reads until pieces
    /// arrive.
    pub async fn stream(&self, torrent: &TorrentRef) -> Result<StreamInfo, TorrentError> {
        #[cfg(feature = "engine")]
        if let Some(live) = &self.live {
            return live.stream(&self.config, torrent).await;
        }
        let _ = torrent;
        Err(TorrentError::Disabled)
    }

    pub fn stats(&self, token: &str) -> Result<StreamStats, TorrentError> {
        #[cfg(feature = "engine")]
        if let Some(live) = &self.live {
            return live.stats(token);
        }
        let _ = token;
        Err(TorrentError::Disabled)
    }

    /// Stop a stream: its torrent stops downloading and uploading, the
    /// downloaded data stays in the cache, and the cache limit is enforced.
    pub async fn stop(&self, token: &str) -> Result<(), TorrentError> {
        #[cfg(feature = "engine")]
        if let Some(live) = &self.live {
            return live.stop(&self.config, token).await;
        }
        let _ = token;
        Err(TorrentError::Disabled)
    }

    /// Enforce the cache limit now. Works even when the engine is off.
    pub async fn cleanup(&self) -> Result<CleanupReport, TorrentError> {
        let keep = self.active_hashes();
        let (dir, max) = (self.config.cache_dir.clone(), self.config.max_cache_bytes);
        Ok(
            tokio::task::spawn_blocking(move || cache::enforce_limit(&dir, max, &keep))
                .await
                .map_err(|e| TorrentError::Engine(e.to_string()))??,
        )
    }

    /// Delete everything in the cache that is not playing right now.
    pub async fn clear_cache(&self) -> Result<CleanupReport, TorrentError> {
        let keep = self.active_hashes();
        let dir = self.config.cache_dir.clone();
        Ok(
            tokio::task::spawn_blocking(move || cache::clear(&dir, &keep))
                .await
                .map_err(|e| TorrentError::Engine(e.to_string()))??,
        )
    }

    fn active_hashes(&self) -> std::collections::HashSet<String> {
        #[cfg(feature = "engine")]
        if let Some(live) = &self.live {
            return live.active_hashes();
        }
        Default::default()
    }

    /// Stop every torrent and the stream server.
    pub async fn shutdown(self) {
        #[cfg(feature = "engine")]
        if let Some(live) = self.live {
            live.shutdown().await;
        }
    }
}
