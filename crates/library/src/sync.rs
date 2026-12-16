//! The library as a mergeable document, for syncing devices.
//!
//! [`LibraryState`] holds everything that should follow the user between
//! devices: My List, resume points, watched marks, "hide from continue
//! watching", and deletions (tombstones) of resume points and watched marks.
//! [`LibraryState::join`] merges two states. It is a CRDT join:
//! commutative, associative and idempotent. So devices can swap states in
//! any order, any number of times, through any path (directly, or later
//! through a self-hosted server that only stores and joins states) and
//! still end up equal, with no play counted twice.
//!
//! Rules, per record:
//!
//! - **My List**: last write wins on `library_at` (an add beats a remove at
//!   the same millisecond).
//! - **Resume point**: the newest `updated_at` wins. It is dropped if the
//!   video was watched, marked unwatched or its resume point was cleared at
//!   or after that time.
//! - **Watched**: latest `watched_at` and highest play count. Play counts
//!   take the maximum, never the sum, so syncing never adds plays. It is
//!   dropped if it was marked unwatched at or after `watched_at` (the
//!   unwatch keeps the count, so watching again continues it).
//! - **Hidden from continue watching**: latest time wins.
//!
//! Timestamps are each device's clock in Unix milliseconds.
//!
//! [`Library::export_state`] and [`Library::merge_state`] map a state to and
//! from the database. Merging exports the local state, joins in memory and
//! writes back the difference, so the database follows exactly these rules.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::model::{ItemMeta, Progress, VideoRef, Watched};
use crate::store::{TOMB_PROGRESS, TOMB_WATCHED};
use crate::{Library, LibraryError};

pub const STATE_VERSION: u32 = 1;

/// One item's synced state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemState {
    pub meta: ItemMeta,
    pub in_library: bool,
    pub added_at: Option<i64>,
    /// When `in_library` last changed; `None` if it never did.
    pub library_at: Option<i64>,
    pub cw_dismissed_at: Option<i64>,
}

/// A watched mark and the device that recorded its latest play.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchedState {
    #[serde(flatten)]
    pub watched: Watched,
    /// Device id, or [`crate::ORIGIN_EXTERNAL`].
    pub origin: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TombstoneKind {
    /// A resume point was cleared.
    Progress,
    /// A video was marked unwatched.
    Watched,
}

impl TombstoneKind {
    fn as_str(self) -> &'static str {
        match self {
            TombstoneKind::Progress => TOMB_PROGRESS,
            TombstoneKind::Watched => TOMB_WATCHED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tombstone {
    pub kind: TombstoneKind,
    pub item_id: String,
    pub video_id: String,
    pub at: i64,
    /// For an unwatch: the play count it removed, kept so a later watch
    /// continues the count (the same result whatever order devices merge in).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub plays: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

type VideoKey = (String, String);

/// Everything about the library that syncs between devices.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LibraryState {
    pub version: u32,
    pub items: Vec<ItemState>,
    pub progress: Vec<Progress>,
    pub watched: Vec<WatchedState>,
    pub tombstones: Vec<Tombstone>,
}

/// What a merge changed locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MergeStats {
    pub items: usize,
    pub progress: usize,
    pub watched: usize,
    pub removed: usize,
}

impl MergeStats {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// The state as keyed maps: easy to join and to diff.
#[derive(Debug, Clone, Default, PartialEq)]
struct Maps {
    items: BTreeMap<String, ItemState>,
    progress: BTreeMap<VideoKey, Progress>,
    watched: BTreeMap<VideoKey, WatchedState>,
    tombstones: BTreeMap<(TombstoneKind, String, String), (i64, u32)>,
}

fn vkey(item_id: &str, video_id: &str) -> VideoKey {
    (item_id.to_owned(), video_id.to_owned())
}

impl Maps {
    fn from_state(s: &LibraryState) -> Self {
        let mut m = Maps::default();
        // Join each record in, so duplicates within one state are harmless.
        for i in &s.items {
            m.join_item(i.clone());
        }
        for p in &s.progress {
            m.join_progress(p.clone());
        }
        for w in &s.watched {
            m.join_watched(w.clone());
        }
        for t in &s.tombstones {
            m.join_tombstone(t);
        }
        m.prune();
        m
    }

    fn into_state(self) -> LibraryState {
        LibraryState {
            version: STATE_VERSION,
            items: self.items.into_values().collect(),
            progress: self.progress.into_values().collect(),
            watched: self.watched.into_values().collect(),
            tombstones: self
                .tombstones
                .into_iter()
                .map(|((kind, item_id, video_id), (at, plays))| Tombstone {
                    kind,
                    item_id,
                    video_id,
                    at,
                    plays,
                })
                .collect(),
        }
    }

    fn join_item(&mut self, b: ItemState) {
        let Some(a) = self.items.get(&b.meta.id) else {
            self.items.insert(b.meta.id.clone(), b);
            return;
        };
        let mut out = a.clone();
        // My List: later change wins; on a tie, "in the list" wins.
        let rank = |s: &ItemState| (s.library_at, s.in_library);
        if rank(&b) > rank(a) {
            out.in_library = b.in_library;
            out.added_at = b.added_at;
            out.library_at = b.library_at;
        } else if rank(&b) == rank(a) {
            out.added_at = a.added_at.max(b.added_at);
        }
        out.cw_dismissed_at = a.cw_dismissed_at.max(b.cw_dismissed_at);
        // Metadata isn't timestamped: take each field's maximum (a set
        // value beats none), which every merge order agrees on.
        let (x, y) = (&a.meta, &b.meta);
        let meta = ItemMeta {
            id: x.id.clone(),
            kind: x.kind.clone().max(y.kind.clone()),
            name: x.name.clone().max(y.name.clone()),
            poster: x.poster.clone().max(y.poster.clone()),
            background: x.background.clone().max(y.background.clone()),
            year: x.year.clone().max(y.year.clone()),
        };
        out.meta = meta;
        self.items.insert(out.meta.id.clone(), out);
    }

    fn join_progress(&mut self, b: Progress) {
        let k = vkey(&b.item_id, &b.video.video_id);
        let rank = |p: &Progress| {
            (
                p.updated_at,
                p.position_ms,
                p.duration_ms,
                p.video.season,
                p.video.episode,
            )
        };
        match self.progress.get(&k) {
            Some(a) if rank(a) >= rank(&b) => {}
            _ => {
                self.progress.insert(k, b);
            }
        }
    }

    fn join_watched(&mut self, b: WatchedState) {
        let k = vkey(&b.watched.item_id, &b.watched.video.video_id);
        let Some(a) = self.watched.get(&k) else {
            self.watched.insert(k, b);
            return;
        };
        let newest = if (b.watched.watched_at, &b.origin) > (a.watched.watched_at, &a.origin) {
            &b
        } else {
            a
        };
        let mut out = newest.clone();
        out.watched.plays = a.watched.plays.max(b.watched.plays);
        self.watched.insert(k, out);
    }

    fn join_tombstone(&mut self, t: &Tombstone) {
        let e = self
            .tombstones
            .entry((t.kind, t.item_id.clone(), t.video_id.clone()))
            .or_insert((t.at, t.plays));
        *e = (e.0.max(t.at), e.1.max(t.plays));
    }

    /// Drop what deletions and later plays have made obsolete.
    fn prune(&mut self) {
        let tomb = |m: &Maps, kind, k: &VideoKey| {
            m.tombstones
                .get(&(kind, k.0.clone(), k.1.clone()))
                .map(|t| t.0)
        };
        // Watched marks vs unwatches. The play count lives on in whichever
        // survives, so it is the maximum ever seen, in any merge order.
        let keys: Vec<VideoKey> = self.watched.keys().cloned().collect();
        for k in keys {
            let tk = (TombstoneKind::Watched, k.0.clone(), k.1.clone());
            let Some(&(at, tplays)) = self.tombstones.get(&tk) else {
                continue;
            };
            let w = self.watched.get_mut(&k).expect("key from map");
            if w.watched.watched_at <= at {
                let plays = w.watched.plays;
                self.watched.remove(&k);
                let t = self.tombstones.get_mut(&tk).expect("key from map");
                t.1 = t.1.max(plays);
            } else {
                w.watched.plays = w.watched.plays.max(tplays);
                let plays = w.watched.plays;
                let t = self.tombstones.get_mut(&tk).expect("key from map");
                t.1 = plays;
            }
        }
        let gone_p: Vec<VideoKey> = self
            .progress
            .iter()
            .filter(|(k, p)| {
                // A resume point is obsolete once the video is finished,
                // cleared or marked unwatched after it. (Counting the
                // unwatch too keeps this independent of merge order: a
                // play that an unwatch removed still counts as finished.)
                let floor = [
                    tomb(self, TombstoneKind::Progress, k),
                    tomb(self, TombstoneKind::Watched, k),
                    self.watched.get(*k).map(|w| w.watched.watched_at),
                ]
                .into_iter()
                .flatten()
                .max();
                floor.is_some_and(|f| p.updated_at <= f)
            })
            .map(|(k, _)| k.clone())
            .collect();
        for k in gone_p {
            self.progress.remove(&k);
        }
    }

    fn join(&mut self, other: &Maps) {
        for i in other.items.values() {
            self.join_item(i.clone());
        }
        for p in other.progress.values() {
            self.join_progress(p.clone());
        }
        for w in other.watched.values() {
            self.join_watched(w.clone());
        }
        for ((kind, item_id, video_id), (at, plays)) in &other.tombstones {
            self.join_tombstone(&Tombstone {
                kind: *kind,
                item_id: item_id.clone(),
                video_id: video_id.clone(),
                at: *at,
                plays: *plays,
            });
        }
        self.prune();
    }
}

impl LibraryState {
    /// Merge `other` into `self` (a CRDT join; see the module docs).
    pub fn join(&mut self, other: &LibraryState) {
        let mut a = Maps::from_state(self);
        a.join(&Maps::from_state(other));
        *self = a.into_state();
    }

    /// The joined state, in a canonical order (equal states compare equal).
    pub fn joined(&self, other: &LibraryState) -> LibraryState {
        let mut s = self.clone();
        s.join(other);
        s
    }

    /// Canonical form of one state.
    pub fn normalized(&self) -> LibraryState {
        Maps::from_state(self).into_state()
    }
}

impl Library {
    /// The whole syncable state. Plays recorded here are tagged `me`
    /// (this device's id).
    pub fn export_state(&self, me: &str) -> Result<LibraryState, LibraryError> {
        let conn = self.conn();
        let mut st = LibraryState {
            version: STATE_VERSION,
            ..Default::default()
        };
        let mut stmt = conn.prepare(
            "SELECT id, kind, name, poster, background, year, in_library, added_at, library_at, cw_dismissed_at FROM items",
        )?;
        st.items = stmt
            .query_map([], |r| {
                Ok(ItemState {
                    meta: ItemMeta {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        name: r.get(2)?,
                        poster: r.get(3)?,
                        background: r.get(4)?,
                        year: r.get(5)?,
                    },
                    in_library: r.get(6)?,
                    added_at: r.get(7)?,
                    library_at: r.get(8)?,
                    cw_dismissed_at: r.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut stmt = conn.prepare(
            "SELECT item_id, video_id, season, episode, position_ms, duration_ms, updated_at FROM progress",
        )?;
        st.progress = stmt
            .query_map([], |r| {
                Ok(Progress {
                    item_id: r.get(0)?,
                    video: VideoRef {
                        video_id: r.get(1)?,
                        season: r.get(2)?,
                        episode: r.get(3)?,
                    },
                    position_ms: r.get(4)?,
                    duration_ms: r.get(5)?,
                    updated_at: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut stmt = conn.prepare(
            "SELECT item_id, video_id, season, episode, watched_at, plays, origin FROM watched",
        )?;
        st.watched = stmt
            .query_map([], |r| {
                Ok(WatchedState {
                    watched: Watched {
                        item_id: r.get(0)?,
                        video: VideoRef {
                            video_id: r.get(1)?,
                            season: r.get(2)?,
                            episode: r.get(3)?,
                        },
                        watched_at: r.get(4)?,
                        plays: r.get(5)?,
                    },
                    origin: r
                        .get::<_, Option<String>>(6)?
                        .unwrap_or_else(|| me.to_owned()),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut stmt = conn.prepare("SELECT kind, item_id, video_id, at, plays FROM tombstones")?;
        st.tombstones = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                ))
            })?
            .filter_map(|row| match row {
                Ok((kind, item_id, video_id, at, plays)) => {
                    let kind = match kind.as_str() {
                        TOMB_PROGRESS => TombstoneKind::Progress,
                        TOMB_WATCHED => TombstoneKind::Watched,
                        _ => return None,
                    };
                    Some(Ok(Tombstone {
                        kind,
                        item_id,
                        video_id,
                        at,
                        plays,
                    }))
                }
                Err(e) => Some(Err(e)),
            })
            .collect::<rusqlite::Result<_>>()?;
        Ok(st)
    }

    /// Join `remote` into the database. `me` is this device's id, as given
    /// to [`Library::export_state`]. Returns what changed here.
    pub fn merge_state(&self, remote: &LibraryState, me: &str) -> Result<MergeStats, LibraryError> {
        if remote.version > STATE_VERSION {
            tracing::warn!(
                version = remote.version,
                "library state from a newer app; merging what we know"
            );
        }
        let local = Maps::from_state(&self.export_state(me)?);
        let mut merged = local.clone();
        merged.join(&Maps::from_state(remote));
        if merged == local {
            return Ok(MergeStats::default());
        }
        let now = crate::now_ms();
        let mut stats = MergeStats::default();
        let mut conn = self.conn();
        let tx = conn.transaction()?;

        for (id, it) in &merged.items {
            if local.items.get(id) == Some(it) {
                continue;
            }
            let m = &it.meta;
            tx.execute(
                "INSERT INTO items (id, kind, name, poster, background, year, in_library, added_at, library_at, cw_dismissed_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT (id) DO UPDATE SET
                    kind = excluded.kind, name = excluded.name, poster = excluded.poster,
                    background = excluded.background, year = excluded.year,
                    in_library = excluded.in_library, added_at = excluded.added_at,
                    library_at = excluded.library_at, cw_dismissed_at = excluded.cw_dismissed_at,
                    updated_at = MAX(updated_at, excluded.updated_at)",
                params![
                    m.id, m.kind, m.name, m.poster, m.background, m.year, it.in_library, it.added_at,
                    it.library_at, it.cw_dismissed_at, now
                ],
            )?;
            stats.items += 1;
        }
        for ((kind, item_id, video_id), t) in &merged.tombstones {
            if local
                .tombstones
                .get(&(*kind, item_id.clone(), video_id.clone()))
                != Some(t)
            {
                crate::store::add_tombstone(&tx, kind.as_str(), item_id, video_id, t.0, t.1)?;
            }
        }
        for (k, p) in &merged.progress {
            if local.progress.get(k) == Some(p) {
                continue;
            }
            tx.execute(
                "INSERT INTO progress (item_id, video_id, season, episode, position_ms, duration_ms, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (item_id, video_id) DO UPDATE SET
                    season = excluded.season, episode = excluded.episode,
                    position_ms = excluded.position_ms, duration_ms = excluded.duration_ms,
                    updated_at = excluded.updated_at",
                params![
                    p.item_id,
                    p.video.video_id,
                    p.video.season,
                    p.video.episode,
                    p.position_ms,
                    p.duration_ms,
                    p.updated_at
                ],
            )?;
            stats.progress += 1;
        }
        for k in local
            .progress
            .keys()
            .filter(|k| !merged.progress.contains_key(*k))
        {
            tx.execute(
                "DELETE FROM progress WHERE item_id = ?1 AND video_id = ?2",
                [&k.0, &k.1],
            )?;
            stats.removed += 1;
        }
        for (k, w) in &merged.watched {
            if local.watched.get(k) == Some(w) {
                continue;
            }
            let origin = (w.origin != me).then_some(w.origin.as_str());
            let v = &w.watched;
            tx.execute(
                "INSERT INTO watched (item_id, video_id, season, episode, watched_at, plays, origin)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (item_id, video_id) DO UPDATE SET
                    season = excluded.season, episode = excluded.episode,
                    watched_at = excluded.watched_at, plays = excluded.plays, origin = excluded.origin",
                params![v.item_id, v.video.video_id, v.video.season, v.video.episode, v.watched_at, v.plays, origin],
            )?;
            stats.watched += 1;
        }
        for k in local
            .watched
            .keys()
            .filter(|k| !merged.watched.contains_key(*k))
        {
            tx.execute(
                "DELETE FROM watched WHERE item_id = ?1 AND video_id = ?2",
                [&k.0, &k.1],
            )?;
            stats.removed += 1;
        }
        tx.commit()?;
        Ok(stats)
    }

    /// When this device last changed anything that syncs (a cheap check
    /// before a background sync). `None` for an empty library.
    pub fn last_change(&self) -> Result<Option<i64>, LibraryError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT MAX(x) FROM (
                    SELECT MAX(COALESCE(library_at, 0), COALESCE(cw_dismissed_at, 0), updated_at) AS x FROM items
                    UNION ALL SELECT MAX(updated_at) FROM progress
                    UNION ALL SELECT MAX(watched_at) FROM watched
                    UNION ALL SELECT MAX(at) FROM tombstones)",
                [],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }
}
