use mp_library::*;

fn movie(id: &str, name: &str) -> ItemMeta {
    ItemMeta::new(id, "movie", name)
}

fn series(id: &str, name: &str) -> ItemMeta {
    ItemMeta::new(id, "series", name)
}

const MIN: i64 = 60_000;

#[test]
fn library_add_remove_and_sort() {
    let lib = Library::open_in_memory().unwrap();
    lib.add_to_library(&movie("tt1", "Zeta"), 100).unwrap();
    lib.add_to_library(&series("tt2", "alpha"), 200).unwrap();
    lib.add_to_library(&movie("tt3", "Mid"), 300).unwrap();
    // Adding again keeps the original date.
    lib.add_to_library(&movie("tt1", "Zeta"), 999).unwrap();

    let ids = |v: Vec<Item>| v.into_iter().map(|i| i.meta.id).collect::<Vec<_>>();
    assert_eq!(
        ids(lib.library(None, LibrarySort::RecentlyAdded).unwrap()),
        ["tt3", "tt2", "tt1"]
    );
    assert_eq!(
        ids(lib.library(None, LibrarySort::Name).unwrap()),
        ["tt2", "tt3", "tt1"]
    );
    assert_eq!(
        ids(lib.library(Some("movie"), LibrarySort::Name).unwrap()),
        ["tt3", "tt1"]
    );
    assert_eq!(lib.item("tt1").unwrap().unwrap().added_at, Some(100));

    // Watching tt1 puts it first by last watched.
    lib.mark_watched(&movie("tt1", "Zeta"), &VideoRef::movie("tt1"), 5_000)
        .unwrap();
    assert_eq!(
        ids(lib.library(None, LibrarySort::LastWatched).unwrap())[0],
        "tt1"
    );

    lib.remove_from_library("tt3", 400).unwrap();
    assert!(!lib.in_library("tt3").unwrap());
    assert_eq!(lib.library(None, LibrarySort::Name).unwrap().len(), 2);
    assert!(matches!(
        lib.remove_from_library("nope", 1),
        Err(LibraryError::UnknownItem(_))
    ));
}

#[test]
fn metadata_refresh_keeps_known_art() {
    let lib = Library::open_in_memory().unwrap();
    let mut m = movie("tt1", "Old name");
    m.poster = Some("p.jpg".into());
    lib.upsert_item(&m, 1).unwrap();
    lib.upsert_item(&movie("tt1", "New name"), 2).unwrap();
    let item = lib.item("tt1").unwrap().unwrap();
    assert_eq!(item.meta.name, "New name");
    assert_eq!(item.meta.poster.as_deref(), Some("p.jpg"));
    assert!(!item.in_library);
}

#[test]
fn progress_resume_and_watched_threshold() {
    let lib = Library::open_in_memory().unwrap();
    let m = movie("tt1", "Film");
    let v = VideoRef::movie("tt1");
    let dur = 100 * MIN;

    assert_eq!(
        lib.report_progress(&m, &v, 30_000, dur, 10).unwrap(),
        ProgressOutcome::Ignored
    );
    assert_eq!(lib.resume_position("tt1", "tt1").unwrap(), None);

    assert_eq!(
        lib.report_progress(&m, &v, 40 * MIN, dur, 20).unwrap(),
        ProgressOutcome::Saved
    );
    assert_eq!(
        lib.report_progress(&m, &v, 45 * MIN, dur, 30).unwrap(),
        ProgressOutcome::Saved
    );
    let p = lib.progress("tt1", "tt1").unwrap().unwrap();
    assert_eq!(p.position_ms, 45 * MIN);
    assert!((p.fraction() - 0.45).abs() < 1e-9);

    // Past 90%: watched, resume point gone.
    assert_eq!(
        lib.report_progress(&m, &v, 91 * MIN, dur, 40).unwrap(),
        ProgressOutcome::MarkedWatched
    );
    assert_eq!(lib.resume_position("tt1", "tt1").unwrap(), None);
    assert!(lib.is_watched("tt1", "tt1").unwrap());

    // Reports through the credits do not add plays.
    lib.report_progress(&m, &v, 95 * MIN, dur, 50).unwrap();
    lib.report_progress(&m, &v, 99 * MIN, dur, 60).unwrap();
    assert_eq!(lib.watched_for_item("tt1").unwrap()[0].plays, 1);

    // A rewatch does.
    lib.report_progress(&m, &v, 10 * MIN, dur, 70).unwrap();
    lib.report_progress(&m, &v, 92 * MIN, dur, 80).unwrap();
    let w = &lib.watched_for_item("tt1").unwrap()[0];
    assert_eq!((w.plays, w.watched_at), (2, 80));

    lib.mark_unwatched("tt1", "tt1").unwrap();
    assert!(!lib.is_watched("tt1", "tt1").unwrap());
}

#[test]
fn continue_watching_resume_and_next_up() {
    let lib = Library::open_in_memory().unwrap();
    let film = movie("tt1", "Film");
    let show = series("tt2", "Show");
    let other = series("tt3", "Other show");
    let dur = 50 * MIN;

    lib.report_progress(&film, &VideoRef::movie("tt1"), 20 * MIN, dur, 100)
        .unwrap();
    // Finished S1E1 of the show: next up.
    lib.report_progress(&show, &VideoRef::episode("tt2", 1, 1), 10 * MIN, dur, 150)
        .unwrap();
    lib.report_progress(&show, &VideoRef::episode("tt2", 1, 1), 48 * MIN, dur, 200)
        .unwrap();
    // Other show: finished E1, then started E2, so it resumes E2.
    lib.mark_watched(&other, &VideoRef::episode("tt3", 1, 1), 250)
        .unwrap();
    lib.report_progress(&other, &VideoRef::episode("tt3", 1, 2), 5 * MIN, dur, 300)
        .unwrap();

    let cw = lib.continue_watching(10).unwrap();
    let ids: Vec<&str> = cw.iter().map(|c| c.item.id.as_str()).collect();
    assert_eq!(ids, ["tt3", "tt2", "tt1"]);
    assert!(matches!(&cw[0].kind, ContinueKind::Resume(p) if p.video.video_id == "tt3:1:2"));
    assert!(matches!(&cw[1].kind, ContinueKind::NextUp { after } if after.episode == Some(1)));
    assert!(matches!(&cw[2].kind, ContinueKind::Resume(p) if p.position_ms == 20 * MIN));

    assert_eq!(lib.continue_watching(2).unwrap().len(), 2);

    // Dismiss hides it until it is played again.
    lib.dismiss_continue_watching("tt1", 400).unwrap();
    assert!(
        !lib.continue_watching(10)
            .unwrap()
            .iter()
            .any(|c| c.item.id == "tt1")
    );
    lib.report_progress(&film, &VideoRef::movie("tt1"), 21 * MIN, dur, 500)
        .unwrap();
    assert_eq!(lib.continue_watching(10).unwrap()[0].item.id, "tt1");

    // Movies never show as next up once finished.
    lib.report_progress(&film, &VideoRef::movie("tt1"), 49 * MIN, dur, 600)
        .unwrap();
    assert!(
        !lib.continue_watching(10)
            .unwrap()
            .iter()
            .any(|c| c.item.id == "tt1")
    );
}

#[test]
fn sync_helpers() {
    let lib = Library::open_in_memory().unwrap();
    let show = series("tt2", "Show");
    let e1 = VideoRef::episode("tt2", 1, 1);
    let e2 = VideoRef::episode("tt2", 1, 2);
    lib.report_progress(&show, &e2, 5 * MIN, 50 * MIN, 100)
        .unwrap();

    // Remote says E1 watched 3 times, E2 watched later than our progress.
    lib.merge_watched(&show, &e1, 50, 3).unwrap();
    lib.merge_watched(&show, &e2, 200, 1).unwrap();
    assert_eq!(
        lib.item_progress("tt2").unwrap().len(),
        0,
        "stale resume point dropped"
    );
    // Merging again is idempotent and never lowers counts or dates.
    lib.merge_watched(&show, &e1, 10, 1).unwrap();
    let w = lib.watched_for_item("tt2").unwrap();
    assert_eq!((w[0].plays, w[0].watched_at), (3, 50));

    assert_eq!(lib.watched_since(60).unwrap().len(), 1);
    assert_eq!(lib.watched_since(0).unwrap().len(), 2);

    lib.report_progress(
        &show,
        &VideoRef::episode("tt2", 1, 3),
        2 * MIN,
        50 * MIN,
        300,
    )
    .unwrap();
    assert_eq!(lib.progress_since(250).unwrap().len(), 1);

    assert_eq!(lib.kv_get("trakt.cursor").unwrap(), None);
    lib.kv_set("trakt.cursor", "a").unwrap();
    lib.kv_set("trakt.cursor", "b").unwrap();
    assert_eq!(lib.kv_get("trakt.cursor").unwrap().as_deref(), Some("b"));
    lib.kv_delete("trakt.cursor").unwrap();
    assert_eq!(lib.kv_get("trakt.cursor").unwrap(), None);
}

#[test]
fn persists_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    {
        let lib = Library::open(&path).unwrap();
        lib.add_to_library(&movie("tt1", "Film"), 1).unwrap();
        lib.report_progress(
            &movie("tt1", "Film"),
            &VideoRef::movie("tt1"),
            2 * MIN,
            10 * MIN,
            2,
        )
        .unwrap();
    }
    let lib = Library::open(&path).unwrap();
    assert!(lib.in_library("tt1").unwrap());
    assert_eq!(lib.resume_position("tt1", "tt1").unwrap(), Some(2 * MIN));
}

#[test]
fn from_addon_meta() {
    let m: mp_addons::MetaItem = serde_json::from_value(serde_json::json!({
        "id": "tt1", "type": "series", "name": "Show", "poster": "p.jpg",
        "background": "b.jpg", "releaseInfo": "2010-2014"
    }))
    .unwrap();
    let meta = ItemMeta::from(&m);
    assert!(meta.is_series());
    assert_eq!(meta.year.as_deref(), Some("2010-2014"));
    assert_eq!(meta.background.as_deref(), Some("b.jpg"));
}

#[test]
fn merge_remote_progress() {
    let lib = Library::open_in_memory().unwrap();
    let film = movie("tt1", "Film");
    let v = VideoRef::movie("tt1");

    // Unknown locally: stored as a fraction, scaled to the real duration.
    lib.merge_progress(&film, &v, 0.25, 100).unwrap();
    let p = lib.progress("tt1", "tt1").unwrap().unwrap();
    assert_eq!(p.duration_ms, REMOTE_PROGRESS_SCALE);
    assert_eq!(p.resume_ms(80 * MIN), 20 * MIN);

    // A real local report replaces it; then an older remote one is ignored.
    lib.report_progress(&film, &v, 30 * MIN, 100 * MIN, 200)
        .unwrap();
    lib.merge_progress(&film, &v, 0.9, 150).unwrap();
    let p = lib.progress("tt1", "tt1").unwrap().unwrap();
    assert_eq!(p.resume_ms(100 * MIN), 30 * MIN);

    // A newer remote one keeps the known duration.
    lib.merge_progress(&film, &v, 0.5, 300).unwrap();
    let p = lib.progress("tt1", "tt1").unwrap().unwrap();
    assert_eq!((p.position_ms, p.duration_ms), (50 * MIN, 100 * MIN));

    // Watched after the remote pause: no resume point.
    lib.mark_watched(&film, &v, 400).unwrap();
    lib.merge_progress(&film, &v, 0.3, 350).unwrap();
    assert!(lib.progress("tt1", "tt1").unwrap().is_none());
}

#[test]
fn removed_from_continue_watching_stays_removed_until_played_again() {
    let lib = Library::open_in_memory().unwrap();
    let meta = series("tt9", "Show");
    let ep = |e: u32| VideoRef::episode("tt9", 1, e);
    lib.report_progress(&meta, &ep(1), 600_000, 3_000_000, 100)
        .unwrap();
    assert_eq!(lib.continue_watching(10).unwrap().len(), 1);

    // Remove and reset: progress cleared, nothing left on the shelf.
    lib.clear_progress("tt9", "tt9:1:1").unwrap();
    lib.dismiss_continue_watching("tt9", 200).unwrap();
    assert!(lib.continue_watching(10).unwrap().is_empty());

    // Playing it again brings it back.
    lib.report_progress(&meta, &ep(2), 600_000, 3_000_000, 300)
        .unwrap();
    assert_eq!(lib.continue_watching(10).unwrap().len(), 1);
}

#[test]
fn switch_to_another_profile_file() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.db");
    let b = dir.path().join("b.db");
    let lib = Library::open(&a).unwrap();
    lib.add_to_library(&movie("tt1", "One"), 100).unwrap();
    lib.switch_to(&b).unwrap();
    assert!(!lib.in_library("tt1").unwrap());
    lib.add_to_library(&movie("tt2", "Two"), 100).unwrap();
    lib.switch_to(&a).unwrap();
    assert!(lib.in_library("tt1").unwrap());
    assert!(!lib.in_library("tt2").unwrap());
}

#[test]
fn recent_titles_for_recommendations() {
    let lib = Library::open_in_memory().unwrap();
    let dur = 100 * MIN;
    // Finished film, a series episode in progress, a film barely started.
    lib.mark_watched(&movie("tt1", "Done"), &VideoRef::movie("tt1"), 10)
        .unwrap();
    lib.report_progress(
        &series("tt2", "Show"),
        &VideoRef::episode("tt2", 1, 1),
        50 * MIN,
        dur,
        20,
    )
    .unwrap();
    lib.report_progress(
        &movie("tt3", "Peek"),
        &VideoRef::movie("tt3"),
        5 * MIN,
        dur,
        30,
    )
    .unwrap();
    let recent: Vec<(String, i64)> = lib
        .recent_titles(10)
        .unwrap()
        .into_iter()
        .map(|(m, at)| (m.id, at))
        .collect();
    assert_eq!(recent, vec![("tt2".into(), 20), ("tt1".into(), 10)]);
    assert_eq!(lib.recent_titles(1).unwrap().len(), 1);
    let started = lib.started_ids().unwrap();
    assert!(started.contains("tt1") && started.contains("tt2") && started.contains("tt3"));
}
