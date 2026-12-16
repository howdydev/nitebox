//! Public async API facade used by the front-ends (desktop, later TV).

pub use mp_addons as addons;
pub use mp_debrid as debrid;
pub use mp_library as library;
pub use mp_net as net;
pub use mp_player as player;
pub use mp_skip as skip;
pub use mp_streams as streams;
pub use mp_subtitles as subtitles;
pub use mp_sync as sync;
pub use mp_settings as settings;
pub use mp_torrent as torrent;

use mp_addons::{AddonClient, AddonError, Manifest};

/// Entry point for front-ends. Holds shared HTTP state.
#[derive(Debug, Clone, Default)]
pub struct Core {
    http: reqwest::Client,
}

impl Core {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fetch and validate an add-on manifest.
    pub async fn install_addon(
        &self,
        manifest_url: &str,
    ) -> Result<(AddonClient, Manifest), AddonError> {
        let client = AddonClient::with_http(self.http.clone(), manifest_url)?;
        let manifest = client.manifest().await?;
        tracing::info!(id = %manifest.id, "add-on manifest fetched");
        Ok((client, manifest))
    }
}
