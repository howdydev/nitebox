//! End-to-end check against the real BitTorrent network, using Sintel, the
//! Blender Foundation's open movie (CC BY 3.0), as published by WebTorrent.
//! Needs internet access, so it only runs on request:
//!
//! ```text
//! cargo test -p mp-torrent --test live_sintel -- --ignored --nocapture
//! ```
#![cfg(feature = "engine")]

use std::time::Duration;

use mp_torrent::{EngineConfig, TorrentEngine, TorrentRef};

const SINTEL: &str = "08ada5a7a6183aae1e09d831df6748d566095a10";
const TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.org:1337/announce",
    "wss://tracker.webtorrent.dev",
    "wss://tracker.btorrent.xyz",
    "wss://tracker.openwebtorrent.com",
];

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the network"]
async fn streams_and_seeks_sintel() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = EngineConfig::new(tmp.path().join("cache"));
    cfg.metadata_timeout = Duration::from_secs(120);
    let engine = TorrentEngine::start(cfg).await.unwrap();

    let mut t = TorrentRef::new(SINTEL.parse().unwrap());
    t.trackers = TRACKERS.iter().map(|s| s.to_string()).collect();
    let started = std::time::Instant::now();
    let s = engine.stream(&t).await.unwrap();
    println!(
        "ready after {:?}: {} ({} bytes) at {}",
        started.elapsed(),
        s.filename,
        s.size,
        s.url
    );
    assert_eq!(s.filename, "Sintel.mp4");

    let client = reqwest::Client::new();
    // Start of the file, as a player opens it.
    let r = client
        .get(&s.url)
        .header("range", "bytes=0-262143")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 206);
    let head = r.bytes().await.unwrap();
    assert_eq!(head.len(), 262_144);
    assert_eq!(&head[4..8], b"ftyp", "an MP4 starts with an ftyp box");
    println!("first 256 KiB after {:?}", started.elapsed());

    // Seek to the middle: only possible if priority follows the reader.
    let mid = s.size / 2;
    let r = client
        .get(&s.url)
        .header("range", format!("bytes={mid}-{}", mid + 262_143))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 206);
    assert_eq!(r.bytes().await.unwrap().len(), 262_144);
    println!("seek to middle served after {:?}", started.elapsed());

    let stats = engine.stats(&s.token).unwrap();
    println!("{stats:?}");
    assert!(stats.file_downloaded > 0);
    // Only the chosen file is downloaded, far less than the whole torrent.
    assert!(stats.file_downloaded < s.size);

    engine.stop(&s.token).await.unwrap();
    assert!(
        tmp.path().join("cache").join(SINTEL).exists(),
        "data stays cached after stop"
    );
    engine.shutdown().await;
}
