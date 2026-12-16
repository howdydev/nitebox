use super::*;
use mp_addons::StreamBehaviorHints;
use mp_debrid::{AccountInfo, AddedTorrent, ProviderKind, ResolvedLink};
use std::sync::Mutex;

const H1: &str = "0123456789abcdef0123456789abcdef01234567";
const H2: &str = "89abcdef0123456789abcdef0123456789abcdef";

fn url_stream(name: &str, url: &str) -> Stream {
    Stream {
        source: StreamSource::Url { url: url.into() },
        name: Some(name.into()),
        title: None,
        description: None,
        subtitles: Vec::new(),
        behavior_hints: StreamBehaviorHints::default(),
    }
}

fn torrent_stream(name: &str, hash: &str, idx: Option<u32>) -> Stream {
    Stream {
        source: StreamSource::Torrent {
            info_hash: hash.into(),
            file_idx: idx,
            sources: vec![
                "tracker:udp://tracker.example:1337/announce".into(),
                "dht:x".into(),
            ],
        },
        name: Some(name.into()),
        title: Some("Some.Release.1080p\n👤 12".into()),
        description: None,
        subtitles: Vec::new(),
        behavior_hints: StreamBehaviorHints::default(),
    }
}

fn tagged(s: Stream) -> AddonStream {
    AddonStream {
        addon_id: "a".into(),
        addon_name: "Add-on".into(),
        stream: s,
    }
}

#[test]
fn routes_follow_capabilities() {
    let t = torrent_stream("1080p", H1, Some(3));
    let both = Capabilities {
        debrid: true,
        torrent_engine: true,
    };
    let Some(Route::Debrid(r)) = route(&t, both) else {
        panic!()
    };
    assert_eq!(r.file_idx, Some(3));
    assert_eq!(r.trackers, vec!["udp://tracker.example:1337/announce"]);
    let engine = Capabilities {
        debrid: false,
        torrent_engine: true,
    };
    assert!(matches!(route(&t, engine), Some(Route::Torrent(_))));
    assert_eq!(
        route(&t, Capabilities::default()),
        None,
        "torrents need debrid or the engine"
    );
    let u = url_stream("720p", "https://cdn.example/v.mp4");
    assert!(matches!(
        route(&u, Capabilities::default()),
        Some(Route::Direct { .. })
    ));
    let yt = Stream {
        source: StreamSource::YouTube { yt_id: "x".into() },
        ..u.clone()
    };
    assert_eq!(route(&yt, both), None);
    let bad = torrent_stream("x", "nothex", None);
    assert_eq!(route(&bad, both), None);
}

#[test]
fn candidates_are_ranked_and_filtered() {
    let list = vec![
        tagged(url_stream("720p", "https://a/720.mp4")),
        tagged(torrent_stream("2160p", H1, None)),
        tagged(torrent_stream("1080p", H2, None)),
    ];
    let none = HashSet::new();
    let direct_only = candidates(
        list.clone(),
        &none,
        &RankingConfig::default(),
        Capabilities::default(),
    );
    assert_eq!(direct_only.len(), 1);
    let all = candidates(
        list.clone(),
        &none,
        &RankingConfig::default(),
        Capabilities {
            debrid: true,
            torrent_engine: false,
        },
    );
    assert_eq!(
        all.iter().map(|c| c.quality_line()).collect::<Vec<_>>(),
        vec!["4K", "1080p", "720p"]
    );
    // A cached torrent goes first.
    let cached: HashSet<String> = [H2.to_owned()].into();
    let all = candidates(
        list,
        &cached,
        &RankingConfig::default(),
        Capabilities {
            debrid: true,
            torrent_engine: false,
        },
    );
    assert_eq!(all[0].quality_line(), "1080p");
    assert_eq!(all[0].source_line(), "Debrid, cached · Add-on");
    assert_eq!(all[0].title_line(), Some("Some.Release.1080p"));
}

#[test]
fn header_fields() {
    let h = vec![
        ("User-Agent".to_owned(), "x/1".to_owned()),
        ("Bad".to_owned(), "a,b".to_owned()),
    ];
    assert_eq!(mpv_header_fields(&h), "User-Agent: x/1");
    assert_eq!(mpv_header_fields(&[]), "");
}

struct FakeDebrid {
    fail_for: Option<String>,
    calls: Mutex<Vec<String>>,
}

#[async_trait]
impl DebridProvider for FakeDebrid {
    fn kind(&self) -> ProviderKind {
        ProviderKind::RealDebrid
    }
    async fn account(&self) -> Result<AccountInfo, DebridError> {
        Ok(AccountInfo {
            username: None,
            premium: true,
            premium_until: None,
        })
    }
    async fn check_cached(&self, hashes: &[InfoHash]) -> Result<Vec<Availability>, DebridError> {
        Ok(hashes
            .iter()
            .map(|h| {
                if h.as_str() == H2 {
                    Availability::Cached
                } else {
                    Availability::Unknown
                }
            })
            .collect())
    }
    async fn add(&self, _: &TorrentRef) -> Result<AddedTorrent, DebridError> {
        unreachable!()
    }
    async fn resolve(
        &self,
        t: &TorrentRef,
        _: &ResolveOptions,
    ) -> Result<ResolvedLink, DebridError> {
        self.calls.lock().unwrap().push(t.info_hash.to_string());
        if self.fail_for.as_deref() == Some(t.info_hash.as_str()) {
            return Err(DebridError::NoPlayableFile);
        }
        Ok(ResolvedLink {
            url: format!("https://dl/{}", t.info_hash),
            filename: Some("f.mkv".into()),
            size: Some(5),
        })
    }
}

struct FakeEngine;

#[async_trait]
impl TorrentStreamer for FakeEngine {
    fn is_enabled(&self) -> bool {
        true
    }
    async fn stream(&self, t: &TorrentRef) -> Result<StreamInfo, TorrentError> {
        Ok(StreamInfo {
            token: "tok".into(),
            url: "http://127.0.0.1:1/stream/tok/f.mkv".into(),
            info_hash: t.info_hash.clone(),
            file_idx: 0,
            filename: "f.mkv".into(),
            size: 9,
        })
    }
    async fn stop(&self, _: &str) -> Result<(), TorrentError> {
        Ok(())
    }
}

#[tokio::test]
async fn resolver_uses_debrid_cache_and_falls_back() {
    let fake = Arc::new(FakeDebrid {
        fail_for: Some(H2.into()),
        calls: Mutex::default(),
    });
    let r = Resolver {
        debrid: Some(fake.clone()),
        torrent: None,
        debrid_options: ResolveOptions::default(),
    };
    let list = vec![
        tagged(torrent_stream("2160p", H1, None)),
        tagged(torrent_stream("1080p", H2, None)),
    ];
    let c = r.candidates(list, &RankingConfig::default()).await;
    assert_eq!(c[0].quality_line(), "1080p", "cached first");
    // The cached one fails to resolve; the next one is used.
    let (i, p) = r.resolve_first(&c, 0, 3).await.unwrap();
    assert_eq!(i, 1);
    assert_eq!(p.url, format!("https://dl/{H1}"));
    assert_eq!(
        p.via,
        Via::Debrid {
            provider: "Real-Debrid"
        }
    );
    assert_eq!(fake.calls.lock().unwrap().len(), 2);
    // A single failing try keeps its own error.
    let err = r.resolve_first(&c, 0, 1).await.unwrap_err();
    assert!(matches!(
        err,
        ResolveError::Debrid(DebridError::NoPlayableFile)
    ));
    assert!(matches!(
        r.resolve_first(&c, 5, 1).await,
        Err(ResolveError::NoCandidates)
    ));
}

#[tokio::test]
async fn resolver_streams_torrents_with_the_engine() {
    let r = Resolver {
        debrid: None,
        torrent: Some(Arc::new(FakeEngine)),
        debrid_options: ResolveOptions::default(),
    };
    assert_eq!(
        r.capabilities(),
        Capabilities {
            debrid: false,
            torrent_engine: true
        }
    );
    let c = r
        .candidates(
            vec![tagged(torrent_stream("1080p", H1, Some(0)))],
            &RankingConfig::default(),
        )
        .await;
    let (_, p) = r.resolve_first(&c, 0, 1).await.unwrap();
    assert_eq!(
        p.via,
        Via::Torrent {
            token: "tok".into()
        }
    );
    r.release(&p).await;
}
