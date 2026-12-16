//! Two devices in one process, talking over loopback TCP.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mp_addons::{AddonManager, Manifest, OnDuplicate};
use mp_pairing::data::{ADDON_ORDER_KEY, AppSource};
use mp_pairing::merge::{Changes, SyncData};
use mp_pairing::service::SyncConfig;
use mp_pairing::{
    Error, Identity, Section, SourceError, SyncEvent, SyncOptions, SyncService, SyncSource,
};
use mp_settings::secrets::{Account, DebridService};
use mp_settings::{Accounts, MemoryStore, SettingsStore};
use serde_json::{Value, json};
use tempfile::TempDir;

#[derive(Default)]
struct MemSource(Mutex<SyncData>);

impl MemSource {
    fn with(pairs: &[(&str, Value)]) -> Arc<Self> {
        Arc::new(Self(Mutex::new(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )))
    }
    fn get(&self, k: &str) -> Option<Value> {
        self.0.lock().unwrap().get(k).cloned()
    }
    fn set(&self, k: &str, v: Option<Value>) {
        let mut d = self.0.lock().unwrap();
        match v {
            Some(v) => d.insert(k.into(), v),
            None => d.remove(k),
        };
    }
}

impl SyncSource for MemSource {
    fn export(&self, sections: &[Section]) -> Result<SyncData, SourceError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| Section::of(k).is_some_and(|s| sections.contains(&s)))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect())
    }
    fn apply(&self, changes: &Changes) -> Result<(), SourceError> {
        for (k, v) in changes {
            self.set(k, v.clone());
        }
        Ok(())
    }
}

struct Device {
    svc: SyncService,
    _dir: TempDir,
}

impl Device {
    async fn new(name: &str, source: Arc<dyn SyncSource>, allow_credentials: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = SyncConfig::new(dir.path());
        cfg.bind_ip = Ipv4Addr::LOCALHOST.into();
        cfg.discovery = false;
        cfg.allow_credentials = allow_credentials;
        let svc = SyncService::start(Identity::generate(name), source, cfg)
            .await
            .unwrap();
        Self { svc, _dir: dir }
    }

    fn addr(&self) -> Vec<SocketAddr> {
        vec![SocketAddr::from((Ipv4Addr::LOCALHOST, self.svc.port()))]
    }

    fn invite(&self) -> mp_pairing::Invite {
        self.svc.open_invite_with_addrs(self.addr())
    }
}

#[tokio::test]
async fn pair_by_qr_then_sync_both_ways() {
    let pc_data = MemSource::with(&[
        ("settings/playback/seek_step_secs", json!(30)),
        ("addon/a", json!({"v": 1})),
        ("addons/order", json!(["a"])),
        ("secret/debrid.realdebrid", json!("rd-key")),
    ]);
    let tv_data = MemSource::with(&[("addon/b", json!({"v": 1})), ("addons/order", json!(["b"]))]);
    let pc = Device::new("PC", pc_data.clone(), true).await;
    let tv = Device::new("TV", tv_data.clone(), false).await;
    let mut tv_events = tv.svc.subscribe();

    // TV shows a QR; PC scans it and asks to include sign-ins, but the TV
    // hasn't allowed that, so sign-ins stay put.
    let invite = tv.invite();
    let link = mp_pairing::InviteLink::parse(&invite.link.to_uri()).unwrap();
    let (peer, report) = pc
        .svc
        .pair_with_link(&link, SyncOptions::default().with_credentials(true))
        .await
        .unwrap();
    assert_eq!(peer.name, "TV");
    assert_eq!(
        report.sections,
        vec![Section::Settings, Section::Addons, Section::Library]
    );
    assert_eq!(report.addons_added, vec!["b".to_string()]);
    assert!(tv_data.get("secret/debrid.realdebrid").is_none());
    assert_eq!(
        tv_data.get("settings/playback/seek_step_secs"),
        Some(json!(30))
    );
    assert_eq!(tv_data.get("addon/a"), Some(json!({"v": 1})));
    // Initiator's order first, the TV's add-on after it.
    assert_eq!(tv_data.get(ADDON_ORDER_KEY), Some(json!(["a", "b"])));
    assert_eq!(pc_data.get(ADDON_ORDER_KEY), Some(json!(["a", "b"])));
    assert!(tv.svc.current_invite().is_none(), "invite is one-time");

    // Both sides know each other now.
    assert_eq!(tv.svc.paired_devices().len(), 1);
    assert_eq!(tv.svc.paired_devices()[0].id, pc.svc.identity().id());
    let mut saw_paired = false;
    let mut saw_synced = false;
    // The TV finishes just after the PC returns.
    while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_secs(2), tv_events.recv()).await {
        match ev {
            SyncEvent::Paired(p) => saw_paired = p.name == "PC",
            SyncEvent::Synced(r) => saw_synced = r.peer_id == pc.svc.identity().id(),
            _ => {}
        }
        if saw_paired && saw_synced {
            break;
        }
    }
    assert!(saw_paired && saw_synced);

    // Remove an add-on on the TV, change a setting on the PC; the TV starts
    // the sync this time (resync, no code).
    tv_data.set("addon/a", None);
    tv_data.set(ADDON_ORDER_KEY, Some(json!(["b"])));
    pc_data.set("settings/playback/seek_step_secs", Some(json!(5)));
    let report = tv
        .svc
        .sync_with(&peer_id(&tv, &pc), SyncOptions::default())
        .await
        .unwrap();
    assert!(report.had_base);
    assert_eq!(report.settings_changed, 1);
    assert_eq!(pc_data.get("addon/a"), None, "removal spread to the PC");
    assert_eq!(
        tv_data.get("settings/playback/seek_step_secs"),
        Some(json!(5))
    );

    // Both edit the same setting: the side pressing sync wins by default...
    pc_data.set("settings/playback/seek_step_secs", Some(json!(11)));
    tv_data.set("settings/playback/seek_step_secs", Some(json!(22)));
    pc.svc
        .sync_with(&peer.id, SyncOptions::default())
        .await
        .unwrap();
    assert_eq!(
        tv_data.get("settings/playback/seek_step_secs"),
        Some(json!(11))
    );
    // ...or the other one when asked.
    pc_data.set("settings/playback/seek_step_secs", Some(json!(12)));
    tv_data.set("settings/playback/seek_step_secs", Some(json!(23)));
    pc.svc
        .sync_with(&peer.id, SyncOptions::default().prefer_other())
        .await
        .unwrap();
    assert_eq!(
        pc_data.get("settings/playback/seek_step_secs"),
        Some(json!(23))
    );

    // Nothing changed: nothing to do.
    let r = pc
        .svc
        .sync_with(&peer.id, SyncOptions::default())
        .await
        .unwrap();
    assert!(!r.changed_anything());

    // Once the TV allows it, sign-ins copy too.
    tv.svc.set_allow_credentials(true);
    let r = pc
        .svc
        .sync_with(&peer.id, SyncOptions::default().with_credentials(true))
        .await
        .unwrap();
    assert!(r.sections.contains(&Section::Credentials));
    assert_eq!(
        tv_data.get("secret/debrid.realdebrid"),
        Some(json!("rd-key"))
    );
}

fn peer_id(of: &Device, other: &Device) -> String {
    let id = other.svc.identity().id();
    assert!(of.svc.paired_devices().iter().any(|p| p.id == id));
    id
}

#[tokio::test]
async fn credentials_need_local_consent() {
    let a = Device::new("A", MemSource::with(&[]), false).await;
    let b = Device::new("B", MemSource::with(&[]), true).await;
    let link = b.invite().link;
    let r = a
        .svc
        .pair_with_link(&link, SyncOptions::default().with_credentials(true))
        .await;
    assert!(matches!(r, Err(Error::CredentialsNotAllowed)), "{r:?}");
}

#[tokio::test]
async fn wrong_codes_fail_and_close_the_invite() {
    let pc = Device::new("PC", MemSource::with(&[]), false).await;
    let tv = Device::new("TV", MemSource::with(&[]), false).await;

    // No invite open yet.
    let r = pc
        .svc
        .pair_with_code_at(&tv.addr(), "AAAA-AAAA", SyncOptions::default())
        .await;
    assert!(matches!(r, Err(Error::NotPairing)), "{r:?}");

    let invite = tv.invite();
    let wrong = if invite.code == "AAAAAAAA" {
        "BBBBBBBB"
    } else {
        "AAAAAAAA"
    };
    for _ in 0..mp_pairing::invite::MAX_ATTEMPTS {
        let r = pc
            .svc
            .pair_with_code_at(&tv.addr(), wrong, SyncOptions::default())
            .await;
        assert!(matches!(r, Err(Error::WrongCode)), "{r:?}");
    }
    // Give the TV a moment to finish counting the last attempt.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(tv.svc.current_invite().is_none());
    let r = pc
        .svc
        .pair_with_code_at(&tv.addr(), &invite.display_code(), SyncOptions::default())
        .await;
    assert!(matches!(r, Err(Error::NotPairing)), "{r:?}");
    assert!(pc.svc.paired_devices().is_empty());
    assert!(tv.svc.paired_devices().is_empty());

    // A fresh invite with the right code, typed sloppily, works.
    let invite = tv.invite();
    let typed = invite.display_code().to_lowercase();
    pc.svc
        .pair_with_code_at(&tv.addr(), &typed, SyncOptions::default())
        .await
        .unwrap();
    assert_eq!(pc.svc.paired_devices().len(), 1);
}

#[tokio::test]
async fn forgotten_devices_are_refused() {
    let pc = Device::new("PC", MemSource::with(&[]), false).await;
    let tv = Device::new("TV", MemSource::with(&[]), false).await;
    let (peer, _) = pc
        .svc
        .pair_with_link(&tv.invite().link, SyncOptions::default())
        .await
        .unwrap();
    pc.svc
        .sync_with(&peer.id, SyncOptions::default())
        .await
        .unwrap();
    assert!(tv.svc.forget(&pc.svc.identity().id()).unwrap());
    let r = pc.svc.sync_with(&peer.id, SyncOptions::default()).await;
    assert!(matches!(r, Err(Error::UnknownDevice)), "{r:?}");
}

#[tokio::test]
async fn impostor_with_the_qr_key_wrong_is_rejected() {
    let pc = Device::new("PC", MemSource::with(&[]), false).await;
    let tv = Device::new("TV", MemSource::with(&[]), false).await;
    let mut link = tv.invite().link;
    link.public_key = Identity::generate("other").public_key().to_vec();
    let r = pc.svc.pair_with_link(&link, SyncOptions::default()).await;
    assert!(matches!(r, Err(Error::KeyMismatch)), "{r:?}");
}

fn manifest(id: &str) -> Manifest {
    serde_json::from_value(json!({
        "id": id, "version": "1.0.0", "name": id,
        "types": ["movie"], "resources": ["stream"]
    }))
    .unwrap()
}

/// The real settings file, add-on list and credential store on both ends.
#[tokio::test]
async fn app_source_syncs_real_stores() {
    struct App {
        dir: TempDir,
        accounts: Accounts,
    }
    impl App {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
                accounts: Accounts::new(Arc::new(MemoryStore::new())),
            }
        }
        fn settings_file(&self) -> std::path::PathBuf {
            self.dir.path().join("settings.json")
        }
        fn addons(&self) -> AddonManager {
            AddonManager::open(self.dir.path(), reqwest::Client::new()).unwrap()
        }
        fn source(&self) -> Arc<dyn SyncSource> {
            Arc::new(AppSource::new(
                self.settings_file(),
                self.dir.path().into(),
                self.accounts.clone(),
            ))
        }
    }
    let pc_app = App::new();
    let tv_app = App::new();
    {
        let mut m = pc_app.addons();
        m.install_manifest(
            "https://a.example/manifest.json",
            manifest("org.a"),
            OnDuplicate::Reject,
        )
        .unwrap();
        m.install_manifest(
            "https://b.example/manifest.json",
            manifest("org.b"),
            OnDuplicate::Reject,
        )
        .unwrap();
        m.set_enabled("org.b", false).unwrap();
        let mut s = SettingsStore::open(pc_app.settings_file()).unwrap();
        s.update(|s| {
            s.playback.seek_step_secs = 15;
            s.torrent.max_cache_bytes = 100 << 30;
        })
        .unwrap();
        pc_app
            .accounts
            .set_token(Account::Debrid(DebridService::TorBox), "tb-key")
            .unwrap();
        pc_app
            .accounts
            .set_token(Account::Trakt, "trakt-token")
            .unwrap();
        tv_app
            .addons()
            .install_manifest(
                "https://c.example/manifest.json",
                manifest("org.c"),
                OnDuplicate::Reject,
            )
            .unwrap();
        // The TV changed a different setting before pairing: it survives.
        SettingsStore::open(tv_app.settings_file())
            .unwrap()
            .update(|s| s.playback.autoplay_next = false)
            .unwrap();
    }

    let pc = Device::new("PC", pc_app.source(), true).await;
    let tv = Device::new("TV", tv_app.source(), true).await;
    let (_, report) = pc
        .svc
        .pair_with_link(
            &tv.invite().link,
            SyncOptions::default().with_credentials(true),
        )
        .await
        .unwrap();
    assert_eq!(report.addons_added, vec!["org.c".to_string()]);

    for app in [&pc_app, &tv_app] {
        let m = app.addons();
        let ids: Vec<&str> = m.addons().iter().map(|a| a.id()).collect();
        assert_eq!(ids, ["org.a", "org.b", "org.c"]);
        assert!(!m.get("org.b").unwrap().enabled);
        let s = SettingsStore::open(app.settings_file()).unwrap();
        assert_eq!(s.get().playback.seek_step_secs, 15);
        assert!(!s.get().playback.autoplay_next);
        assert_eq!(
            app.accounts
                .token(Account::Debrid(DebridService::TorBox))
                .unwrap()
                .as_deref(),
            Some("tb-key")
        );
    }
    // Device-specific settings and Trakt stay where they were.
    let tv_settings = SettingsStore::open(tv_app.settings_file()).unwrap();
    assert_ne!(tv_settings.get().torrent.max_cache_bytes, 100 << 30);
    assert!(tv_app.accounts.token(Account::Trakt).unwrap().is_none());

    // Signing out of TorBox on the TV and uninstalling an add-on spread back.
    tv_app
        .accounts
        .sign_out(Account::Debrid(DebridService::TorBox))
        .unwrap();
    tv_app.addons().uninstall("org.a").unwrap();
    let tv_id = tv.svc.identity().id();
    let r = pc
        .svc
        .sync_with(&tv_id, SyncOptions::default().with_credentials(true))
        .await
        .unwrap();
    assert_eq!(r.addons_removed, vec!["org.a".to_string()]);
    assert_eq!(r.credentials_changed, 1);
    assert!(pc_app.addons().get("org.a").is_none());
    assert!(
        pc_app
            .accounts
            .token(Account::Debrid(DebridService::TorBox))
            .unwrap()
            .is_none()
    );
}

/// Real mDNS on this machine's interfaces. Ignored by default because
/// containers and CI often have no multicast:
/// `cargo test -p mp-pairing -- --ignored mdns`
#[tokio::test]
#[ignore]
async fn mdns_discovery_and_pairing() {
    let start = |name: &str| {
        let name = name.to_owned();
        async move {
            let dir = tempfile::tempdir().unwrap();
            let mut cfg = SyncConfig::new(dir.path());
            cfg.port = 0;
            let svc = SyncService::start(
                Identity::generate(name),
                MemSource::with(&[("addon/x", json!(1))]),
                cfg,
            )
            .await
            .unwrap();
            (svc, dir)
        }
    };
    let (pc, _d1) = start("PC").await;
    let (tv, _d2) = start("TV").await;
    let invite = tv.open_invite();
    let tv_id = tv.identity().id();
    let mut found = None;
    for _ in 0..50 {
        found = pc
            .discovered()
            .into_iter()
            .find(|d| d.id == tv_id && d.pairing_open);
        if found.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let dev = found.expect("TV seen over mDNS with pairing open");
    assert_eq!(dev.name, "TV");
    pc.pair_with_code(&dev, &invite.display_code(), SyncOptions::default())
        .await
        .unwrap();
    pc.shutdown();
    tv.shutdown();
}
