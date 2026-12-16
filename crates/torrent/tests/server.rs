//! The local stream server against an in-memory source.

use std::io::{self, Cursor};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use mp_torrent::server::{ReadSeek, StreamServer, StreamSource};
use mp_torrent::{EngineConfig, TorrentEngine, TorrentError, TorrentRef};

struct Mem {
    data: Vec<u8>,
}

impl StreamSource for Mem {
    fn len(&self) -> u64 {
        self.data.len() as u64
    }
    fn filename(&self) -> &str {
        "Show/My Movie.mkv"
    }
    fn open(&self) -> io::Result<Box<dyn ReadSeek>> {
        Ok(Box::new(Cursor::new(self.data.clone())))
    }
}

async fn server_with_data(n: usize) -> (StreamServer, String, Vec<u8>) {
    let data: Vec<u8> = (0..n).map(|i| (i % 251) as u8).collect();
    let server = StreamServer::start(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .await
        .unwrap();
    let token = server.register(Arc::new(Mem { data: data.clone() }));
    let url = server.url(&token).unwrap();
    (server, url, data)
}

#[tokio::test]
async fn serves_whole_file() {
    let (_s, url, data) = server_with_data(300_000).await;
    assert!(url.ends_with("/My%20Movie.mkv"), "{url}");
    let r = reqwest::get(&url).await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["accept-ranges"], "bytes");
    assert_eq!(r.headers()["content-type"], "video/x-matroska");
    assert_eq!(r.headers()["content-length"], "300000");
    assert_eq!(r.bytes().await.unwrap().to_vec(), data);
}

#[tokio::test]
async fn serves_ranges_like_a_seeking_player() {
    let (_s, url, data) = server_with_data(300_000).await;
    let client = reqwest::Client::new();

    let r = client
        .get(&url)
        .header("range", "bytes=1000-1999")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 206);
    assert_eq!(r.headers()["content-range"], "bytes 1000-1999/300000");
    assert_eq!(r.bytes().await.unwrap().as_ref(), &data[1000..2000]);

    // Open-ended seek near the end.
    let r = client
        .get(&url)
        .header("range", "bytes=299000-")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 206);
    assert_eq!(r.bytes().await.unwrap().as_ref(), &data[299_000..]);

    // Suffix range, as players use to read an index at the end.
    let r = client
        .get(&url)
        .header("range", "bytes=-10")
        .send()
        .await
        .unwrap();
    assert_eq!(r.headers()["content-range"], "bytes 299990-299999/300000");
    assert_eq!(r.bytes().await.unwrap().as_ref(), &data[299_990..]);

    let r = client
        .get(&url)
        .header("range", "bytes=400000-")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 416);
    assert_eq!(r.headers()["content-range"], "bytes */300000");
}

#[tokio::test]
async fn head_and_unknown_and_unregister() {
    let (s, url, _) = server_with_data(10).await;
    let client = reqwest::Client::new();
    let r = client.head(&url).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-length"], "10");

    let base = format!("http://{}", s.addr());
    let r = client
        .get(format!("{base}/stream/nope/x.mkv"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);

    let token = url.split('/').nth(4).unwrap().to_owned();
    assert!(s.unregister(&token));
    assert_eq!(client.get(&url).send().await.unwrap().status(), 404);
}

#[tokio::test]
async fn disabled_engine_never_starts() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = EngineConfig::new(tmp.path().join("cache"));
    cfg.enabled = false;
    let engine = TorrentEngine::start(cfg).await.unwrap();
    assert!(!engine.is_enabled());
    let t = TorrentRef::new("08ada5a7a6183aae1e09d831df6748d566095a10".parse().unwrap());
    assert!(matches!(
        engine.stream(&t).await,
        Err(TorrentError::Disabled)
    ));
    // No session means nothing was created on disk either.
    assert!(!tmp.path().join("cache").exists());
    // Cache cleanup still works so users can free space.
    engine.clear_cache().await.unwrap();
}
