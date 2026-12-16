#![allow(dead_code)]

use std::time::Duration;

use mp_debrid::{InfoHash, ResolveOptions, TorrentRef};

pub const HASH: &str = "08ada5a7a6183aae1e09d831df6748d566095a10";
pub const HASH2: &str = "c9e15763f722f23e98a29decdfae341b98d53056";

pub fn hash() -> InfoHash {
    HASH.parse().unwrap()
}

pub fn hash2() -> InfoHash {
    HASH2.parse().unwrap()
}

pub fn torrent() -> TorrentRef {
    TorrentRef::new(hash())
}

/// Poll fast so tests stay quick.
pub fn fast() -> ResolveOptions {
    ResolveOptions {
        poll_interval: Duration::from_millis(10),
        max_wait: Duration::from_secs(2),
    }
}

pub fn client() -> reqwest::Client {
    reqwest::Client::new()
}
