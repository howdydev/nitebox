//! Watch progress and My List between two devices, without Trakt.

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use mp_library::{ItemMeta, Library, VideoRef};
use mp_pairing::data::AppSource;
use mp_pairing::service::SyncConfig;
use mp_pairing::{AutoSyncConfig, Identity, Section, SyncEvent, SyncOptions, SyncService};
use mp_settings::{Accounts, MemoryStore};
use tempfile::TempDir;

struct Device {
    svc: SyncService,
    lib: Arc<Library>,
    _dir: TempDir,
}

async fn device(name: &str) -> Device {
    let dir = tempfile::tempdir().unwrap();
    let lib = Arc::new(Library::open(dir.path().join("library.db")).unwrap());
    let source = AppSource::new(
        dir.path().join("settings.json"),
        dir.path().into(),
        Accounts::new(Arc::new(MemoryStore::new())),
    )
    .with_library(lib.clone());
    let mut cfg = SyncConfig::new(dir.path().join("sync"));
    cfg.bind_ip = Ipv4Addr::LOCALHOST.into();
    cfg.discovery = false;
    let svc = SyncService::start(Identity::generate(name), Arc::new(source), cfg)
        .await
        .unwrap();
    Device {
        svc,
        lib,
        _dir: dir,
    }
}

async fn pair(pc: &Device, tv: &Device) -> String {
    let link = tv
        .svc
        .open_invite_with_addrs(vec![(Ipv4Addr::LOCALHOST, tv.svc.port()).into()])
        .link;
    let (peer, _) = pc
        .svc
        .pair_with_link(&link, SyncOptions::default())
        .await
        .unwrap();
    peer.id
}

fn movie(id: &str) -> ItemMeta {
    ItemMeta::new(id, "movie", "A Film")
}

#[tokio::test]
async fn progress_and_my_list_sync_on_pairing_and_after() {
    let pc = device("PC").await;
    let tv = device("TV").await;
    let m = movie("tt1");
    pc.lib.add_to_library(&m, 100).unwrap();
    pc.lib
        .report_progress(&m, &VideoRef::movie("tt1"), 1_200_000, 6_000_000, 200)
        .unwrap();
    let s = ItemMeta::new("tt9", "series", "A Show");
    tv.lib
        .mark_watched(&s, &VideoRef::episode("tt9", 1, 1), 150)
        .unwrap();

    let tv_id = pair(&pc, &tv).await;
    assert!(tv.lib.in_library("tt1").unwrap());
    assert_eq!(
        tv.lib.resume_position("tt1", "tt1").unwrap(),
        Some(1_200_000)
    );
    assert!(pc.lib.is_watched("tt9", "tt9:1:1").unwrap());
    assert_eq!(pc.lib.continue_watching(10).unwrap().len(), 2);

    // Keep watching on the TV, then the PC syncs.
    tv.lib
        .report_progress(&m, &VideoRef::movie("tt1"), 3_000_000, 6_000_000, 300)
        .unwrap();
    let r = pc
        .svc
        .sync_with(&tv_id, SyncOptions::default())
        .await
        .unwrap();
    assert_eq!(r.library.progress, 1);
    assert_eq!(
        pc.lib.resume_position("tt1", "tt1").unwrap(),
        Some(3_000_000)
    );

    // Library only, nothing else.
    let only_lib = SyncOptions {
        sections: vec![Section::Library],
        ..Default::default()
    };
    tv.lib.remove_from_library("tt1", 400).unwrap();
    let r = pc.svc.sync_with(&tv_id, only_lib.clone()).await.unwrap();
    assert_eq!(r.sections, vec![Section::Library]);
    assert!(!pc.lib.in_library("tt1").unwrap());
    // Nothing new: nothing changes.
    let r = pc.svc.sync_with(&tv_id, only_lib).await.unwrap();
    assert!(!r.changed_anything());
}

#[tokio::test]
async fn background_sync_after_playback_stops() {
    let pc = device("PC").await;
    let tv = device("TV").await;
    pair(&pc, &tv).await;
    let mut tv_events = tv.svc.subscribe();
    pc.svc.start_auto_sync(AutoSyncConfig {
        start_delay: Duration::from_millis(10),
        ..Default::default()
    });
    // The TV's own timer won't fire during the test.
    tv.svc.start_auto_sync(AutoSyncConfig {
        start_delay: Duration::from_secs(60),
        ..Default::default()
    });
    // Let the launch-time sync pass first.
    tokio::time::sleep(Duration::from_millis(500)).await;
    while tv_events.try_recv().is_ok() {}

    // "Playback stopped" on the PC.
    pc.lib
        .report_progress(
            &movie("tt2"),
            &VideoRef::movie("tt2"),
            900_000,
            6_000_000,
            500,
        )
        .unwrap();
    pc.svc.request_sync();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut got = false;
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_secs(1), tv_events.recv()).await {
            Ok(Ok(SyncEvent::Synced(r))) if r.library.progress > 0 => {
                got = true;
                break;
            }
            _ => {}
        }
    }
    assert!(got, "the TV heard about the new resume point");
    assert_eq!(tv.lib.resume_position("tt2", "tt2").unwrap(), Some(900_000));
    pc.svc.shutdown();
    tv.svc.shutdown();
}
