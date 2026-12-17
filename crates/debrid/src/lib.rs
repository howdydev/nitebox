//! Debrid provider abstraction.
//!
//! A debrid service fetches a torrent on its own servers and hands back a
//! plain HTTPS link that the player can stream. Every provider here is driven
//! by the user's own account and credentials; this crate ships no keys, no
//! accounts and no content.
//!
//! All providers implement [`DebridProvider`]:
//!
//! * [`DebridProvider::check_cached`] says which info hashes the provider can
//!   serve instantly ([`Availability::Unknown`] when the provider no longer
//!   exposes that, as with Real-Debrid and AllDebrid).
//! * [`DebridProvider::add`] adds a magnet to the user's account.
//! * [`DebridProvider::resolve`] adds (if needed), waits for the torrent to
//!   be ready, picks the right file and returns a direct [`ResolvedLink`].
//!
//! Interactive sign-in flows live next to their provider:
//! [`realdebrid::DeviceAuth`] (OAuth device code) and [`alldebrid::PinAuth`].

mod error;
mod hash;
mod http;
mod select;

pub mod alldebrid;
pub mod premiumize;
pub mod realdebrid;
pub mod torbox;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

pub use error::DebridError;
pub(crate) fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}
pub use hash::InfoHash;
pub use select::{CandidateFile, pick_file};

/// The debrid services this crate can talk to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    RealDebrid,
    AllDebrid,
    Premiumize,
    TorBox,
}

impl ProviderKind {
    pub const ALL: [ProviderKind; 4] = [
        ProviderKind::RealDebrid,
        ProviderKind::AllDebrid,
        ProviderKind::Premiumize,
        ProviderKind::TorBox,
    ];

    /// Stable short id, used in settings and logs.
    pub fn id(self) -> &'static str {
        match self {
            ProviderKind::RealDebrid => "realdebrid",
            ProviderKind::AllDebrid => "alldebrid",
            ProviderKind::Premiumize => "premiumize",
            ProviderKind::TorBox => "torbox",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ProviderKind::RealDebrid => "Real-Debrid",
            ProviderKind::AllDebrid => "AllDebrid",
            ProviderKind::Premiumize => "Premiumize",
            ProviderKind::TorBox => "TorBox",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.id() == id)
    }

    /// Where the user can find (or create) their API key.
    pub fn api_key_url(self) -> &'static str {
        match self {
            ProviderKind::RealDebrid => "https://real-debrid.com/apitoken",
            ProviderKind::AllDebrid => "https://alldebrid.com/apikeys/",
            ProviderKind::Premiumize => "https://www.premiumize.me/account",
            ProviderKind::TorBox => "https://torbox.app/settings",
        }
    }
}

/// A torrent the user wants resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentRef {
    pub info_hash: InfoHash,
    /// Index of the wanted file in the torrent's file list, in torrent order
    /// (the `fileIdx` of a Stremio-protocol stream).
    pub file_idx: Option<u32>,
    /// File name hint, used when `file_idx` is missing or does not match.
    pub filename: Option<String>,
    /// Extra trackers to put in the magnet link.
    pub trackers: Vec<String>,
    /// Season and episode wanted, for season packs: a file is only picked
    /// by index or size when it does not name another episode.
    pub episode: Option<(u32, u32)>,
}

impl TorrentRef {
    pub fn new(info_hash: InfoHash) -> Self {
        Self {
            info_hash,
            file_idx: None,
            filename: None,
            trackers: Vec::new(),
            episode: None,
        }
    }

    pub fn with_episode(mut self, season: u32, episode: u32) -> Self {
        self.episode = Some((season, episode));
        self
    }

    pub fn with_file_idx(mut self, idx: u32) -> Self {
        self.file_idx = Some(idx);
        self
    }

    pub fn with_filename(mut self, name: impl Into<String>) -> Self {
        self.filename = Some(name.into());
        self
    }

    /// `magnet:?xt=urn:btih:<hash>` plus any trackers.
    pub fn magnet_uri(&self) -> String {
        let mut uri = format!("magnet:?xt=urn:btih:{}", self.info_hash);
        for tr in &self.trackers {
            uri.push_str("&tr=");
            uri.extend(url::form_urlencoded::byte_serialize(tr.as_bytes()));
        }
        uri
    }
}

/// Whether a provider can serve a torrent without downloading it first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Cached,
    NotCached,
    /// The provider gives no way to tell before adding the torrent.
    Unknown,
}

/// A direct, playable link returned by a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLink {
    pub url: String,
    pub filename: Option<String>,
    pub size: Option<u64>,
}

/// A torrent that was added to the user's account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedTorrent {
    /// The provider's own id for the torrent or transfer.
    pub id: String,
    /// Already downloaded on the provider and ready to stream.
    pub ready: bool,
}

/// Account details, mainly to check that a key works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountInfo {
    pub username: Option<String>,
    pub premium: bool,
    /// Unix seconds, when the provider says.
    pub premium_until: Option<u64>,
}

/// A file in the user's debrid account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudFile {
    /// Provider-specific handle (file id or hoster link).
    pub id: String,
    /// Path inside the torrent or folder.
    pub name: String,
    pub size: u64,
}

/// A torrent (or file) already in the user's debrid account.
#[derive(Debug, Clone, PartialEq)]
pub struct CloudItem {
    pub id: String,
    pub name: String,
    pub size: u64,
    /// Downloaded on the service and ready to stream.
    pub ready: bool,
    /// 0..1 while downloading, when known.
    pub progress: Option<f32>,
    /// Files, when the list already has them; else see
    /// [`DebridProvider::cloud_files`].
    pub files: Vec<CloudFile>,
}

/// How long [`DebridProvider::resolve`] waits for a torrent to become ready.
#[derive(Debug, Clone)]
pub struct ResolveOptions {
    pub poll_interval: Duration,
    /// Give up after this long with [`DebridError::NotReady`].
    pub max_wait: Duration,
}

impl Default for ResolveOptions {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(2),
            max_wait: Duration::from_secs(30),
        }
    }
}

#[async_trait]
pub trait DebridProvider: Send + Sync {
    fn kind(&self) -> ProviderKind;

    /// Stable short id, e.g. "realdebrid".
    fn id(&self) -> &'static str {
        self.kind().id()
    }

    fn display_name(&self) -> &'static str {
        self.kind().display_name()
    }

    /// Check that the credentials work and read the account state.
    async fn account(&self) -> Result<AccountInfo, DebridError>;

    /// Availability of each hash, in the same order as `hashes`.
    async fn check_cached(&self, hashes: &[InfoHash]) -> Result<Vec<Availability>, DebridError>;

    /// Add the torrent to the user's account.
    async fn add(&self, torrent: &TorrentRef) -> Result<AddedTorrent, DebridError>;

    /// Resolve a torrent to a direct streaming URL, adding it if needed.
    async fn resolve(
        &self,
        torrent: &TorrentRef,
        opts: &ResolveOptions,
    ) -> Result<ResolvedLink, DebridError>;

    /// What is already in the user's account, newest first.
    async fn cloud_list(&self) -> Result<Vec<CloudItem>, DebridError> {
        Err(DebridError::provider(None, "this service has no file list"))
    }

    /// The files of an item from [`Self::cloud_list`].
    async fn cloud_files(&self, item: &CloudItem) -> Result<Vec<CloudFile>, DebridError> {
        Ok(item.files.clone())
    }

    /// A streamable link for one file of an item.
    async fn cloud_link(
        &self,
        item: &CloudItem,
        file: &CloudFile,
    ) -> Result<ResolvedLink, DebridError> {
        let _ = (item, file);
        Err(DebridError::provider(None, "this service has no file list"))
    }
}

/// Build a provider from an API key, with the default HTTP client and
/// endpoints.
pub fn provider_with_api_key(
    kind: ProviderKind,
    api_key: impl Into<String>,
) -> Arc<dyn DebridProvider> {
    let key = api_key.into();
    match kind {
        ProviderKind::RealDebrid => Arc::new(realdebrid::RealDebrid::new(
            realdebrid::Credentials::ApiToken(key),
        )),
        ProviderKind::AllDebrid => Arc::new(alldebrid::AllDebrid::new(key)),
        ProviderKind::Premiumize => Arc::new(premiumize::Premiumize::new(key)),
        ProviderKind::TorBox => Arc::new(torbox::TorBox::new(key)),
    }
}

/// User agent sent to every provider.
pub(crate) const USER_AGENT: &str = concat!("mp-debrid/", env!("CARGO_PKG_VERSION"));

/// Default HTTP client for providers.
pub(crate) fn default_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap_or_default()
}
