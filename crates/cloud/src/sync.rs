//! Syncing through the server.
//!
//! Each device fetches the encrypted blob, joins it into its own data,
//! and uploads the result only if the server still has the version it
//! fetched. If another device wrote in between, it fetches and joins
//! again. The library join is a CRDT, so any order of syncs ends equal.

use mp_library::{Library, LibraryState, MergeStats};

use crate::client::{Blob, Client, Put};
use crate::crypto::{AccountKey, RecoveryKey};
use crate::{Error, Result};

const LIBRARY: &str = "library";
const KEYS: &str = "keys";
const TRIES: usize = 4;

/// Sync the library. `me` tags plays recorded on this device.
pub async fn sync_library(
    client: &Client,
    key: &AccountKey,
    library: &Library,
    me: &str,
) -> Result<MergeStats> {
    let mut stats = MergeStats::default();
    for _ in 0..TRIES {
        let (version, remote) = match client.get_blob(LIBRARY, None).await? {
            Blob::Data { version, bytes } => {
                let plain = key.decrypt(LIBRARY, &bytes)?;
                (
                    version,
                    Some(serde_json::from_slice::<LibraryState>(&plain)?),
                )
            }
            _ => (0, None),
        };
        if let Some(remote) = &remote {
            let s = library.merge_state(remote, me)?;
            stats.items += s.items;
            stats.progress += s.progress;
            stats.watched += s.watched;
            stats.removed += s.removed;
        }
        let local = library.export_state(me)?;
        if remote.is_some_and(|r| r.normalized() == local.normalized()) {
            return Ok(stats);
        }
        let blob = key.encrypt(LIBRARY, &serde_json::to_vec(&local)?);
        match client.put_blob(LIBRARY, version, blob).await? {
            Put::Saved(_) => return Ok(stats),
            Put::Conflict => continue,
        }
    }
    Err(Error::Busy)
}

/// What the first sign-in on a device found.
pub enum KeySetup {
    /// New account: keep this key, and show the recovery key once.
    Created(AccountKey, RecoveryKey),
    /// Existing account: ask for the recovery key, then [`unlock`].
    NeedsRecovery(Vec<u8>),
}

/// Set up encryption after signing in.
pub async fn setup_keys(client: &Client) -> Result<KeySetup> {
    if let Blob::Data { bytes, .. } = client.get_blob(KEYS, None).await? {
        return Ok(KeySetup::NeedsRecovery(bytes));
    }
    let key = AccountKey::generate();
    let recovery = RecoveryKey::generate();
    match client.put_blob(KEYS, 0, key.wrap(&recovery)).await? {
        Put::Saved(_) => Ok(KeySetup::Created(key, recovery)),
        // Another device set it up at the same moment.
        Put::Conflict => match client.get_blob(KEYS, None).await? {
            Blob::Data { bytes, .. } => Ok(KeySetup::NeedsRecovery(bytes)),
            _ => Err(Error::Busy),
        },
    }
}

/// The account key from the `keys` blob and a typed recovery key.
pub fn unlock(keys_blob: &[u8], typed: &str) -> Result<AccountKey> {
    let r = RecoveryKey::parse(typed).ok_or(Error::WrongRecoveryKey)?;
    AccountKey::unwrap(keys_blob, &r)
}
