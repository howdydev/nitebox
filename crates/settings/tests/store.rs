use mp_settings::settings::{CURRENT_VERSION, LoadOutcome, SkipMode};
use mp_settings::{Paths, SettingsStore};
use serde_json::{Value, json};

fn read(path: &std::path::Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn fresh_update_and_reload() {
    let dir = tempfile::tempdir().unwrap();
    let path = Paths::under(dir.path()).settings_file();

    let mut store = SettingsStore::open(&path).unwrap();
    assert_eq!(store.outcome(), &LoadOutcome::Fresh);
    assert!(!path.exists(), "nothing written until something changes");
    store
        .update(|s| {
            s.torrent.enabled = false;
            s.playback.skip_intro = SkipMode::Auto;
            s.languages.subtitles = vec!["PT-BR".into(), "en".into()];
        })
        .unwrap();
    assert_eq!(read(&path)["version"], CURRENT_VERSION);

    let store = SettingsStore::open(&path).unwrap();
    assert_eq!(store.outcome(), &LoadOutcome::Loaded);
    let s = store.get();
    assert!(!s.torrent.enabled);
    assert_eq!(s.playback.skip_intro, SkipMode::Auto);
    assert_eq!(s.languages.subtitles, ["pt-br", "en"]);
}

#[test]
fn migrates_version_1() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        json!({
            "version": 1,
            "playback": { "skip_intro": true, "autoplay_next": false },
            "torrent": { "enabled": true, "max_cache_gb": 25 },
            "subtitles": { "style": { "font_size": 60 } }
        })
        .to_string(),
    )
    .unwrap();

    let store = SettingsStore::open(&path).unwrap();
    assert_eq!(store.outcome(), &LoadOutcome::Migrated(1));
    let s = store.get();
    assert_eq!(s.torrent.max_cache_bytes, 25 << 30);
    assert_eq!(s.playback.skip_intro, SkipMode::Auto);
    assert_eq!(s.playback.skip_recap, SkipMode::Auto);
    assert!(!s.playback.autoplay_next, "untouched fields survive");
    assert_eq!(s.subtitles.style.font_size, 60);
    assert_eq!(
        s.subtitles.style.color, "#FFFFFF",
        "missing fields take defaults"
    );

    // The migrated file was written back.
    let on_disk = read(&path);
    assert_eq!(on_disk["version"], CURRENT_VERSION);
    assert!(on_disk["torrent"].get("max_cache_gb").is_none());
}

#[test]
fn unversioned_file_is_version_1() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(&path, r#"{ "playback": { "skip_intro": false } }"#).unwrap();
    let store = SettingsStore::open(&path).unwrap();
    assert_eq!(store.outcome(), &LoadOutcome::Migrated(1));
    assert_eq!(store.get().playback.skip_intro, SkipMode::Ask);
}

#[test]
fn corrupt_file_is_moved_aside() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(&path, "{ not json").unwrap();
    let store = SettingsStore::open(&path).unwrap();
    let LoadOutcome::Corrupt(aside) = store.outcome() else {
        panic!("{:?}", store.outcome())
    };
    assert_eq!(std::fs::read_to_string(aside).unwrap(), "{ not json");
    assert!(!path.exists());
    assert_eq!(store.get(), &Default::default());
}

#[test]
fn one_bad_section_keeps_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        json!({
            "version": CURRENT_VERSION,
            "playback": { "skip_intro": "sometimes" },
            "torrent": { "enabled": false }
        })
        .to_string(),
    )
    .unwrap();
    let store = SettingsStore::open(&path).unwrap();
    assert!(!store.get().torrent.enabled);
    assert_eq!(store.get().playback.skip_intro, SkipMode::Ask);
}

#[test]
fn newer_file_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let newer =
        json!({ "version": CURRENT_VERSION + 5, "torrent": { "enabled": false }, "future": 1 });
    std::fs::write(&path, newer.to_string()).unwrap();

    let mut store = SettingsStore::open(&path).unwrap();
    let LoadOutcome::Newer(v, copy) = store.outcome().clone() else {
        panic!()
    };
    assert_eq!(v, CURRENT_VERSION + 5);
    assert!(!store.get().torrent.enabled, "known fields still read");
    store.update(|s| s.torrent.enabled = true).unwrap();
    assert_eq!(read(&copy), newer, "the newer file survives in its copy");
}
