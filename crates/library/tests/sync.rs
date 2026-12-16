//! Device sync of the library: merge rules and CRDT properties.

use mp_library::sync::LibraryState;
use mp_library::{ItemMeta, Library, VideoRef};

const PC: &str = "pc000000000000aa";
const TV: &str = "tv000000000000bb";

fn movie(id: &str) -> ItemMeta {
    ItemMeta::new(id, "movie", id.to_uppercase())
}

fn show(id: &str) -> ItemMeta {
    ItemMeta::new(id, "series", id.to_uppercase())
}

/// Swap states both ways, as a sync between devices does.
fn sync(a: &Library, a_id: &str, b: &Library, b_id: &str) {
    let sa = a.export_state(a_id).unwrap();
    b.merge_state(&sa, b_id).unwrap();
    let sb = b.export_state(b_id).unwrap();
    a.merge_state(&sb, a_id).unwrap();
}

fn same(a: &Library, a_id: &str, b: &Library, b_id: &str) {
    // Origins are stored relative to each device, so compare exported states.
    assert_eq!(
        a.export_state(a_id).unwrap().normalized(),
        b.export_state(b_id).unwrap().normalized()
    );
}

#[test]
fn list_progress_and_watched_follow_the_user() {
    let pc = Library::open_in_memory().unwrap();
    let tv = Library::open_in_memory().unwrap();
    let m = movie("tt1");
    let s = show("tt2");
    pc.add_to_library(&m, 100).unwrap();
    pc.report_progress(&m, &VideoRef::movie("tt1"), 600_000, 6_000_000, 200)
        .unwrap();
    pc.mark_watched(&s, &VideoRef::episode("tt2", 1, 1), 300)
        .unwrap();
    tv.add_to_library(&s, 150).unwrap();

    sync(&pc, PC, &tv, TV);
    same(&pc, PC, &tv, TV);
    assert!(tv.in_library("tt1").unwrap());
    assert!(pc.in_library("tt2").unwrap());
    assert_eq!(tv.resume_position("tt1", "tt1").unwrap(), Some(600_000));
    assert!(tv.is_watched("tt2", "tt2:1:1").unwrap());
    // The TV's continue-watching shelf shows the PC's activity.
    let cw = tv.continue_watching(10).unwrap();
    assert_eq!(cw.len(), 2);

    // Removing from My List on the TV spreads; so does a later re-add.
    tv.remove_from_library("tt1", 400).unwrap();
    sync(&tv, TV, &pc, PC);
    assert!(!pc.in_library("tt1").unwrap());
    pc.add_to_library(&m, 500).unwrap();
    sync(&pc, PC, &tv, TV);
    assert!(tv.in_library("tt1").unwrap());

    // Hiding from continue watching spreads.
    tv.dismiss_continue_watching("tt2", 600).unwrap();
    sync(&tv, TV, &pc, PC);
    assert!(
        pc.continue_watching(10)
            .unwrap()
            .iter()
            .all(|c| c.item.id != "tt2")
    );
    same(&pc, PC, &tv, TV);
}

#[test]
fn deletions_spread() {
    let pc = Library::open_in_memory().unwrap();
    let tv = Library::open_in_memory().unwrap();
    let m = movie("tt1");
    let v = VideoRef::movie("tt1");
    pc.report_progress(&m, &v, 600_000, 6_000_000, 100).unwrap();
    pc.mark_watched(&movie("tt3"), &VideoRef::movie("tt3"), 100)
        .unwrap();
    sync(&pc, PC, &tv, TV);

    // Clearing a resume point on the TV (restarted from the beginning).
    tv.report_progress(&m, &v, 5_000, 6_000_000, 200).unwrap();
    assert!(tv.progress("tt1", "tt1").unwrap().is_none());
    pc.mark_unwatched("tt3", "tt3").unwrap();
    sync(&tv, TV, &pc, PC);
    assert!(pc.progress("tt1", "tt1").unwrap().is_none());
    assert!(!tv.is_watched("tt3", "tt3").unwrap());

    // A later resume point is not blocked by the old deletion.
    pc.report_progress(&m, &v, 900_000, 6_000_000, 300).unwrap();
    sync(&pc, PC, &tv, TV);
    assert_eq!(tv.resume_position("tt1", "tt1").unwrap(), Some(900_000));

    // Finishing on the PC removes the TV's older resume point.
    pc.report_progress(&m, &v, 5_900_000, 6_000_000, 400)
        .unwrap();
    sync(&pc, PC, &tv, TV);
    assert!(tv.progress("tt1", "tt1").unwrap().is_none());
    assert!(tv.is_watched("tt1", "tt1").unwrap());
    same(&pc, PC, &tv, TV);
}

#[test]
fn plays_are_never_double_counted() {
    let pc = Library::open_in_memory().unwrap();
    let tv = Library::open_in_memory().unwrap();
    let m = movie("tt1");
    let v = VideoRef::movie("tt1");
    pc.mark_watched(&m, &v, 100).unwrap();
    for _ in 0..5 {
        sync(&pc, PC, &tv, TV);
        sync(&tv, TV, &pc, PC);
    }
    assert_eq!(tv.watched_for_item("tt1").unwrap()[0].plays, 1);
    tv.mark_watched(&m, &v, 200).unwrap(); // a second viewing, on the TV
    sync(&tv, TV, &pc, PC);
    sync(&pc, PC, &tv, TV);
    for lib in [&pc, &tv] {
        let w = &lib.watched_for_item("tt1").unwrap()[0];
        assert_eq!((w.plays, w.watched_at), (2, 200));
    }
}

#[test]
fn only_own_plays_go_to_trakt() {
    let pc = Library::open_in_memory().unwrap();
    let tv = Library::open_in_memory().unwrap();
    pc.mark_watched(&movie("tt1"), &VideoRef::movie("tt1"), 100)
        .unwrap();
    tv.mark_watched(&movie("tt2"), &VideoRef::movie("tt2"), 100)
        .unwrap();
    // Pulled from Trakt: not ours to push.
    tv.merge_watched(&movie("tt3"), &VideoRef::movie("tt3"), 150, 1)
        .unwrap();
    sync(&pc, PC, &tv, TV);
    let ids = |l: &Library| -> Vec<String> {
        l.watched_here_since(0)
            .unwrap()
            .into_iter()
            .map(|w| w.item_id)
            .collect()
    };
    assert_eq!(ids(&pc), ["tt1"]);
    assert_eq!(ids(&tv), ["tt2"]);
    // A local rewatch of a synced play is ours again.
    tv.mark_watched(&movie("tt1"), &VideoRef::movie("tt1"), 300)
        .unwrap();
    assert_eq!(ids(&tv), ["tt2", "tt1"]);
    sync(&tv, TV, &pc, PC);
    // The PC's copy now carries the TV's newer play, which the TV pushes.
    assert!(ids(&pc).is_empty());
}

/// Small deterministic generator, so failures reproduce.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

fn random_ops(lib: &Library, rng: &mut Lcg, clock: &mut i64) {
    for _ in 0..12 {
        *clock += 1 + rng.next(5) as i64;
        let at = *clock;
        let id = format!("tt{}", rng.next(4));
        let m = if rng.next(2) == 0 {
            movie(&id)
        } else {
            show(&id)
        };
        let v = if m.is_series() {
            VideoRef::episode(&id, 1, 1 + rng.next(2) as u32)
        } else {
            VideoRef::movie(id.clone())
        };
        match rng.next(7) {
            0 => lib.add_to_library(&m, at).unwrap(),
            1 => {
                let _ = lib.remove_from_library(&id, at);
            }
            2 => {
                lib.report_progress(&m, &v, 60_000 + rng.next(5_000_000) as i64, 6_000_000, at)
                    .unwrap();
            }
            3 => lib.mark_watched(&m, &v, at).unwrap(),
            4 => lib.mark_unwatched_at(&id, &v.video_id, at).unwrap(),
            5 => {
                lib.report_progress(&m, &v, 1_000, 6_000_000, at).unwrap();
            }
            _ => lib.dismiss_continue_watching(&id, at).unwrap(),
        }
    }
}

#[test]
fn three_devices_converge_whatever_the_order() {
    for seed in 1..200u64 {
        let mut rng = Lcg(seed);
        let ids = ["aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "cccccccccccccccc"];
        let libs: Vec<Library> = (0..3).map(|_| Library::open_in_memory().unwrap()).collect();
        let mut clock = 1_000;
        for round in 0..4 {
            for lib in &libs {
                random_ops(lib, &mut rng, &mut clock);
            }
            // Some random partial syncs.
            for _ in 0..round {
                let (x, y) = (rng.next(3) as usize, rng.next(3) as usize);
                if x != y {
                    sync(&libs[x], ids[x], &libs[y], ids[y]);
                }
            }
        }
        // A full round (a chain, both ways) brings everyone together.
        for _ in 0..2 {
            sync(&libs[0], ids[0], &libs[1], ids[1]);
            sync(&libs[1], ids[1], &libs[2], ids[2]);
            sync(&libs[2], ids[2], &libs[0], ids[0]);
        }
        same(&libs[0], ids[0], &libs[1], ids[1]);
        same(&libs[1], ids[1], &libs[2], ids[2]);
        // Another sync changes nothing.
        let st = libs[0].export_state(ids[0]).unwrap();
        assert!(
            libs[1].merge_state(&st, ids[1]).unwrap().is_empty(),
            "seed {seed}"
        );
    }
}

#[test]
fn join_is_commutative_associative_idempotent() {
    for seed in 1..200u64 {
        let mut rng = Lcg(seed * 7919);
        let mut clock = 1_000;
        let states: Vec<LibraryState> = ["a", "b", "c"]
            .iter()
            .map(|me| {
                let l = Library::open_in_memory().unwrap();
                random_ops(&l, &mut rng, &mut clock);
                random_ops(&l, &mut rng, &mut clock);
                l.export_state(me).unwrap()
            })
            .collect();
        let (a, b, c) = (&states[0], &states[1], &states[2]);
        assert_eq!(a.joined(b), b.joined(a), "commutative, seed {seed}");
        assert_eq!(
            a.joined(b).joined(c),
            a.joined(&b.joined(c)),
            "associative, seed {seed}"
        );
        assert_eq!(a.joined(a), a.normalized(), "idempotent, seed {seed}");
    }
}

#[test]
fn state_round_trips_through_json() {
    let l = Library::open_in_memory().unwrap();
    l.add_to_library(&movie("tt1"), 5).unwrap();
    l.mark_watched(&show("tt2"), &VideoRef::episode("tt2", 1, 2), 6)
        .unwrap();
    l.mark_unwatched("tt2", "tt2:1:2").unwrap();
    let st = l.export_state(PC).unwrap();
    let json = serde_json::to_string(&st).unwrap();
    let back: LibraryState = serde_json::from_str(&json).unwrap();
    assert_eq!(back, st);
    assert_eq!(st.tombstones.len(), 1);
}

#[test]
fn upgrades_an_old_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.db");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE items (id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, poster TEXT,
                background TEXT, year TEXT, in_library INTEGER NOT NULL DEFAULT 0, added_at INTEGER,
                cw_dismissed_at INTEGER, updated_at INTEGER NOT NULL);
             CREATE TABLE progress (item_id TEXT NOT NULL, video_id TEXT NOT NULL, season INTEGER, episode INTEGER,
                position_ms INTEGER NOT NULL, duration_ms INTEGER NOT NULL, updated_at INTEGER NOT NULL,
                PRIMARY KEY (item_id, video_id));
             CREATE TABLE watched (item_id TEXT NOT NULL, video_id TEXT NOT NULL, season INTEGER, episode INTEGER,
                watched_at INTEGER NOT NULL, plays INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (item_id, video_id));
             CREATE TABLE kv (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO items VALUES ('tt1', 'movie', 'One', NULL, NULL, NULL, 1, 50, NULL, 60);
             INSERT INTO watched VALUES ('tt1', 'tt1', NULL, NULL, 70, 1);
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }
    let lib = Library::open(&path).unwrap();
    let st = lib.export_state(PC).unwrap();
    assert_eq!(st.items[0].library_at, Some(50));
    assert_eq!(st.watched[0].origin, PC);
    assert_eq!(lib.watched_here_since(0).unwrap().len(), 1);
}
