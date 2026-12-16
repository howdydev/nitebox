//! A device's long-term key and name.

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use mp_settings::SecretStore;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::merge::hex;
use crate::wire::NOISE_XX;

/// Entry in the credential store holding this device's private key.
pub const IDENTITY_KEY: &str = "pairing.identity";

/// What kind of device this is, shown next to its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    #[default]
    Windows,
    AndroidTv,
    Other,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_os = "android") {
            Platform::AndroidTv
        } else {
            Platform::Other
        }
    }
}

/// A device's X25519 static key, its id and display name.
#[derive(Clone)]
pub struct Identity {
    private: Vec<u8>,
    public: Vec<u8>,
    pub name: String,
    pub platform: Platform,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("id", &self.id())
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    private: String,
    public: String,
}

impl Identity {
    /// A fresh key.
    pub fn generate(name: impl Into<String>) -> Self {
        let kp = snow::Builder::new(NOISE_XX.parse().expect("valid noise params"))
            .generate_keypair()
            .expect("keypair generation");
        Self {
            private: kp.private,
            public: kp.public,
            name: name.into(),
            platform: Platform::current(),
        }
    }

    /// The key kept in `store`, created on first use. With a memory-only
    /// store the key (and so every pairing) lasts until the app exits.
    pub fn load_or_create(store: &Arc<dyn SecretStore>, name: impl Into<String>) -> Self {
        let name = name.into();
        if let Ok(Some(s)) = store.get(IDENTITY_KEY)
            && let Ok(st) = serde_json::from_str::<Stored>(&s)
            && let (Ok(private), Ok(public)) = (B64.decode(&st.private), B64.decode(&st.public))
            && private.len() == 32
            && public.len() == 32
        {
            return Self {
                private,
                public,
                name,
                platform: Platform::current(),
            };
        }
        let id = Self::generate(name);
        let st = Stored {
            private: B64.encode(&id.private),
            public: B64.encode(&id.public),
        };
        if let Err(e) = serde_json::to_string(&st)
            .map_err(|e| e.to_string())
            .and_then(|s| store.set(IDENTITY_KEY, &s).map_err(|e| e.to_string()))
        {
            tracing::warn!(error = %e, "could not save the pairing key; pairings won't survive a restart");
        }
        id
    }

    pub fn public_key(&self) -> &[u8] {
        &self.public
    }

    pub(crate) fn private_key(&self) -> &[u8] {
        &self.private
    }

    /// Short stable id derived from the public key.
    pub fn id(&self) -> String {
        device_id(&self.public)
    }
}

/// Id of the device with this public key: 16 hex chars of its SHA-256.
pub fn device_id(public_key: &[u8]) -> String {
    hex(&Sha256::digest(public_key)[..8])
}

pub(crate) fn b64(bytes: &[u8]) -> String {
    B64.encode(bytes)
}

pub(crate) fn unb64(s: &str) -> Option<Vec<u8>> {
    B64.decode(s).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mp_settings::MemoryStore;

    #[test]
    fn identity_persists_in_store() {
        let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::new());
        let a = Identity::load_or_create(&store, "PC");
        let b = Identity::load_or_create(&store, "Renamed");
        assert_eq!(a.public_key(), b.public_key());
        assert_eq!(a.id(), b.id());
        assert_eq!(b.name, "Renamed");
        assert_eq!(a.id().len(), 16);
        assert_ne!(Identity::generate("x").id(), a.id());
    }
}
