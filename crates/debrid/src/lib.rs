//! Debrid provider abstraction. Providers are user-configured with the user's
//! own account; this crate contains no provider credentials or content.

use async_trait::async_trait;

#[derive(Debug, thiserror::Error)]
pub enum DebridError {
    #[error("not authenticated")]
    Unauthenticated,
    #[error("not cached on provider")]
    NotCached,
    #[error("provider error: {0}")]
    Provider(String),
}

/// A torrent the user wants resolved, identified by its info hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentRef {
    pub info_hash: String,
    pub file_idx: Option<u32>,
}

/// A direct, playable link returned by a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLink {
    pub url: String,
    pub filename: Option<String>,
    pub size: Option<u64>,
}

#[async_trait]
pub trait DebridProvider: Send + Sync {
    /// Stable short id, e.g. "realdebrid".
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    /// Which of these info hashes are instantly available.
    async fn check_cached(&self, hashes: &[String]) -> Result<Vec<bool>, DebridError>;
    /// Resolve a torrent to a direct streaming URL.
    async fn resolve(&self, torrent: &TorrentRef) -> Result<ResolvedLink, DebridError>;
}
