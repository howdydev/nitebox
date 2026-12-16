//! The devices this one has paired with, and the merge base kept for each.
//!
//! Stored in `paired-devices.json` in the data folder. It holds public keys,
//! names, last known addresses and digests (never values) of the last
//! synced data, so nothing in it is secret.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::data::Section;
use crate::identity::{Platform, b64, device_id, unb64};
use crate::merge::Base;

pub const PEERS_FILE: &str = "paired-devices.json";
const FILE_VERSION: u32 = 1;

/// A paired device, for the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerInfo {
    pub id: String,
    pub name: String,
    pub platform: Platform,
    /// Base64 X25519 public key.
    pub public_key: String,
    /// Unix seconds.
    pub paired_at: u64,
    pub last_sync_at: Option<u64>,
    /// Where it was last reached or seen, tried when discovery finds nothing.
    #[serde(default)]
    pub last_addrs: Vec<SocketAddr>,
}

impl PeerInfo {
    pub fn public_key_bytes(&self) -> Option<Vec<u8>> {
        unb64(&self.public_key)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    #[serde(flatten)]
    info: PeerInfo,
    #[serde(default)]
    base: BTreeMap<Section, Base>,
}

#[derive(Debug, Serialize, Deserialize)]
struct File {
    version: u32,
    devices: Vec<Record>,
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug)]
pub struct PeerStore {
    path: PathBuf,
    records: Vec<Record>,
}

impl PeerStore {
    /// Load from `dir`; a missing or unreadable file means no paired devices
    /// (an unreadable one is moved aside).
    pub fn open(dir: &Path) -> Self {
        let path = dir.join(PEERS_FILE);
        let records = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<File>(&bytes) {
                Ok(f) => f.devices,
                Err(e) => {
                    tracing::warn!(error = %e, "paired devices file unreadable; starting empty");
                    let _ = std::fs::rename(&path, path.with_extension("json.corrupt.bak"));
                    Vec::new()
                }
            },
            Err(_) => Vec::new(),
        };
        Self { path, records }
    }

    pub fn list(&self) -> Vec<PeerInfo> {
        self.records.iter().map(|r| r.info.clone()).collect()
    }

    pub fn get(&self, id: &str) -> Option<PeerInfo> {
        self.records
            .iter()
            .find(|r| r.info.id == id)
            .map(|r| r.info.clone())
    }

    pub fn by_key(&self, public_key: &[u8]) -> Option<PeerInfo> {
        self.get(&device_id(public_key))
            .filter(|p| p.public_key_bytes().as_deref() == Some(public_key))
    }

    pub fn is_trusted(&self, public_key: &[u8]) -> bool {
        self.by_key(public_key).is_some()
    }

    /// Add or refresh a device after pairing. Re-pairing a known device
    /// keeps nothing of the old merge base.
    pub fn add(
        &mut self,
        public_key: &[u8],
        name: &str,
        platform: Platform,
        addrs: Vec<SocketAddr>,
    ) -> Result<PeerInfo, Error> {
        let id = device_id(public_key);
        self.records.retain(|r| r.info.id != id);
        let info = PeerInfo {
            id,
            name: name.to_owned(),
            platform,
            public_key: b64(public_key),
            paired_at: now_secs(),
            last_sync_at: None,
            last_addrs: addrs,
        };
        self.records.push(Record {
            info: info.clone(),
            base: BTreeMap::new(),
        });
        self.save()?;
        Ok(info)
    }

    pub fn remove(&mut self, id: &str) -> Result<bool, Error> {
        let before = self.records.len();
        self.records.retain(|r| r.info.id != id);
        let removed = self.records.len() != before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    pub fn base(&self, id: &str, section: Section) -> Option<Base> {
        self.records
            .iter()
            .find(|r| r.info.id == id)
            .and_then(|r| r.base.get(&section).cloned())
    }

    /// Record a finished sync: new bases, time, name and address.
    pub fn synced(
        &mut self,
        id: &str,
        bases: BTreeMap<Section, Base>,
        name: Option<&str>,
        addr: Option<SocketAddr>,
    ) -> Result<(), Error> {
        let Some(r) = self.records.iter_mut().find(|r| r.info.id == id) else {
            return Ok(());
        };
        r.base.extend(bases);
        r.info.last_sync_at = Some(now_secs());
        if let Some(n) = name {
            r.info.name = n.to_owned();
        }
        if let Some(a) = addr {
            remember_addr(&mut r.info.last_addrs, a);
        }
        self.save()
    }

    /// Remember an address the device was seen at (no save if unchanged).
    pub fn seen_at(&mut self, id: &str, addrs: &[SocketAddr]) -> Result<(), Error> {
        let Some(r) = self.records.iter_mut().find(|r| r.info.id == id) else {
            return Ok(());
        };
        let before = r.info.last_addrs.clone();
        for a in addrs.iter().rev() {
            remember_addr(&mut r.info.last_addrs, *a);
        }
        if before != r.info.last_addrs {
            self.save()?;
        }
        Ok(())
    }

    fn save(&self) -> Result<(), Error> {
        let file = File {
            version: FILE_VERSION,
            devices: self.records.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| Error::Store(e.to_string()))?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::Store(e.to_string()))?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes).map_err(|e| Error::Store(e.to_string()))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| Error::Store(e.to_string()))
    }
}

/// Most recent first, at most 4.
fn remember_addr(list: &mut Vec<SocketAddr>, a: SocketAddr) {
    list.retain(|x| *x != a);
    list.insert(0, a);
    list.truncate(4);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let key = [5u8; 32];
        let mut s = PeerStore::open(dir.path());
        let info = s
            .add(
                &key,
                "TV",
                Platform::AndroidTv,
                vec!["10.0.0.9:47821".parse().unwrap()],
            )
            .unwrap();
        assert!(s.is_trusted(&key));
        assert!(!s.is_trusted(&[6u8; 32]));
        let mut bases = BTreeMap::new();
        bases.insert(
            Section::Addons,
            Base::from([("addon/x".to_string(), "d".to_string())]),
        );
        s.synced(
            &info.id,
            bases,
            Some("Bedroom TV"),
            Some("10.0.0.10:47821".parse().unwrap()),
        )
        .unwrap();

        let s = PeerStore::open(dir.path());
        let p = s.get(&info.id).unwrap();
        assert_eq!(p.name, "Bedroom TV");
        assert_eq!(p.last_addrs[0], "10.0.0.10:47821".parse().unwrap());
        assert!(p.last_sync_at.is_some());
        assert_eq!(s.base(&info.id, Section::Addons).unwrap().len(), 1);
        assert!(s.base(&info.id, Section::Settings).is_none());

        let mut s = s;
        assert!(s.remove(&info.id).unwrap());
        assert!(PeerStore::open(dir.path()).list().is_empty());
    }

    #[test]
    fn corrupt_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(PEERS_FILE), b"{nope").unwrap();
        assert!(PeerStore::open(dir.path()).list().is_empty());
        assert!(dir.path().join("paired-devices.json.corrupt.bak").exists());
    }
}
