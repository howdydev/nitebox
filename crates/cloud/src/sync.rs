//! Syncing through the server.
//!
//! Each device fetches the encrypted blob, joins it into its own data,
//! and uploads the result only if the server still has the version it
//! fetched. If another device wrote in between, it fetches and joins
//! again. The library join is a CRDT, so any order of syncs ends equal.

use mp_library::{Library, LibraryState, MergeStats};

use crate::client::{Blob, Client, Put};
use crate::crypto::{AccountKey, PasswordKeys, RecoveryKey};
use crate::{Error, Result};

const LIBRARY: &str = "library";
const KEYS: &str = "keys";
const KEYS_PW: &str = "keys_pw";
const TRIES: usize = 4;

/// Sync the library. `me` tags plays recorded on this device.
pub async fn sync_library(
    client: &Client,
    key: &AccountKey,
    library: &Library,
    me: &str,
) -> Result<MergeStats> {
    sync_library_blob(client, key, library, me, LIBRARY).await
}

/// The blob that holds a profile's library: `library` for the main
/// profile, `library-<id>` for the others.
pub fn profile_blob(profile: &str) -> String {
    if profile == "main" {
        LIBRARY.to_owned()
    } else {
        format!("{LIBRARY}-{profile}")
    }
}

/// Sync a library through the named blob (one per profile).
pub async fn sync_library_blob(
    client: &Client,
    key: &AccountKey,
    library: &Library,
    me: &str,
    blob_kind: &str,
) -> Result<MergeStats> {
    let kind = blob_kind;
    let mut stats = MergeStats::default();
    for _ in 0..TRIES {
        let (version, remote) = match client.get_blob(kind, None).await? {
            Blob::Data { version, bytes } => {
                let plain = key.decrypt(kind, &bytes)?;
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
        let blob = key.encrypt(kind, &serde_json::to_vec(&local)?);
        match client.put_blob(kind, version, blob).await? {
            Put::Saved(_) => return Ok(stats),
            Put::Conflict => continue,
        }
    }
    Err(Error::Busy)
}

/// What signing in on a device found.
pub enum KeySetup {
    /// The password unlocked the account key.
    Unlocked(AccountKey),
    /// New account: keep this key, and show the recovery key once.
    Created(AccountKey, RecoveryKey),
    /// The password can't unlock it (reset since): ask for the recovery
    /// key, [`unlock`], then [`save_password_key`].
    NeedsRecovery(Vec<u8>),
}

/// Find or set up the account key after signing in.
pub async fn setup_keys(client: &Client, pw: &PasswordKeys) -> Result<KeySetup> {
    if let Blob::Data { bytes, .. } = client.get_blob(KEYS_PW, None).await? {
        return Ok(KeySetup::Unlocked(AccountKey::unwrap_pw(&bytes, pw)?));
    }
    if let Blob::Data { bytes, .. } = client.get_blob(KEYS, None).await? {
        return Ok(KeySetup::NeedsRecovery(bytes));
    }
    let key = AccountKey::generate();
    let recovery = RecoveryKey::generate();
    match client.put_blob(KEYS, 0, key.wrap(&recovery)).await? {
        Put::Saved(_) => {
            save_password_key(client, &key, pw).await?;
            Ok(KeySetup::Created(key, recovery))
        }
        // Another device set it up at the same moment.
        Put::Conflict => match client.get_blob(KEYS, None).await? {
            Blob::Data { bytes, .. } => Ok(KeySetup::NeedsRecovery(bytes)),
            _ => Err(Error::Busy),
        },
    }
}

/// Store the account key wrapped by the (new) password.
pub async fn save_password_key(client: &Client, key: &AccountKey, pw: &PasswordKeys) -> Result<()> {
    for _ in 0..TRIES {
        let version = match client.get_blob(KEYS_PW, None).await? {
            Blob::Data { version, .. } => version,
            _ => 0,
        };
        if let Put::Saved(_) = client.put_blob(KEYS_PW, version, key.wrap_pw(pw)).await? {
            return Ok(());
        }
    }
    Err(Error::Busy)
}

/// Make a new recovery key (the old one stops working) and return it.
pub async fn new_recovery_key(client: &Client, key: &AccountKey) -> Result<RecoveryKey> {
    let recovery = RecoveryKey::generate();
    for _ in 0..TRIES {
        let version = match client.get_blob(KEYS, None).await? {
            Blob::Data { version, .. } => version,
            _ => 0,
        };
        if let Put::Saved(_) = client.put_blob(KEYS, version, key.wrap(&recovery)).await? {
            return Ok(recovery);
        }
    }
    Err(Error::Busy)
}

/// Blobs holding synced data (everything but the wrapped keys).
pub const DATA_BLOBS: &[&str] = &[LIBRARY, "settings", "addons", "secrets"];

/// After a password reset without the recovery key: erase the synced data
/// (nothing can decrypt it any more) and set up a new account key and
/// recovery key. The device then uploads its own data on the next sync.
pub async fn start_fresh(client: &Client, pw: &PasswordKeys) -> Result<(AccountKey, RecoveryKey)> {
    for kind in DATA_BLOBS {
        client.delete_blob(kind).await?;
    }
    let key = AccountKey::generate();
    let recovery = new_recovery_key(client, &key).await?;
    save_password_key(client, &key, pw).await?;
    Ok((key, recovery))
}

/// The account key from the `keys` blob and a typed recovery key.
pub fn unlock(keys_blob: &[u8], typed: &str) -> Result<AccountKey> {
    let r = RecoveryKey::parse(typed).ok_or(Error::WrongRecoveryKey)?;
    AccountKey::unwrap(keys_blob, &r)
}
