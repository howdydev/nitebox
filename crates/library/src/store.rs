use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::model::*;
use crate::{LibraryError, schema};

type Result<T> = std::result::Result<T, LibraryError>;

/// The SQLite-backed store. Share it behind an `Arc`.
pub struct Library {
    conn: Mutex<Connection>,
}

const ITEM_COLS: &str = "items.id, items.kind, items.name, items.poster, items.background, items.year, \
                         items.in_library, items.added_at, items.updated_at";

fn item_from_row(r: &Row<'_>) -> rusqlite::Result<Item> {
    Ok(Item {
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
        updated_at: r.get(8)?,
    })
}

const PROGRESS_COLS: &str =
    "item_id, video_id, season, episode, position_ms, duration_ms, updated_at";

fn progress_from_row(r: &Row<'_>) -> rusqlite::Result<Progress> {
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
}

const WATCHED_COLS: &str = "item_id, video_id, season, episode, watched_at, plays";

fn watched_from_row(r: &Row<'_>) -> rusqlite::Result<Watched> {
    Ok(Watched {
        item_id: r.get(0)?,
        video: VideoRef {
            video_id: r.get(1)?,
            season: r.get(2)?,
            episode: r.get(3)?,
        },
        watched_at: r.get(4)?,
        plays: r.get(5)?,
    })
}

impl Library {
    /// Open (or create) the database file and bring its schema up to date.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::from_conn(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::from_conn(Connection::open_in_memory()?)
    }

    fn from_conn(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        schema::migrate(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Switch every holder of this library to another database file (a
    /// different profile). The old file is closed.
    pub fn switch_to(&self, path: impl AsRef<Path>) -> Result<()> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        schema::migrate(&mut conn)?;
        *self.conn() = conn;
        Ok(())
    }

    pub(crate) fn conn(&self) -> MutexGuard<'_, Connection> {
        // A panic while holding the lock cannot leave SQLite inconsistent.
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    // ---- items and library -------------------------------------------

    /// Insert the item or refresh its metadata.
    pub fn upsert_item(&self, meta: &ItemMeta, at: i64) -> Result<()> {
        upsert_item(&self.conn(), meta, at)
    }

    pub fn item(&self, id: &str) -> Result<Option<Item>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {ITEM_COLS} FROM items WHERE id = ?1"),
                [id],
                item_from_row,
            )
            .optional()?)
    }

    pub fn add_to_library(&self, meta: &ItemMeta, at: i64) -> Result<()> {
        let conn = self.conn();
        upsert_item(&conn, meta, at)?;
        conn.execute(
            "UPDATE items SET in_library = 1, added_at = COALESCE(added_at, ?2), library_at = ?2, updated_at = ?2
             WHERE id = ?1 AND in_library = 0",
            params![meta.id, at],
        )?;
        Ok(())
    }

    pub fn remove_from_library(&self, id: &str, at: i64) -> Result<()> {
        let n = self.conn().execute(
            "UPDATE items SET in_library = 0, added_at = NULL, library_at = ?2, updated_at = ?2 WHERE id = ?1",
            params![id, at],
        )?;
        if n == 0 {
            return Err(LibraryError::UnknownItem(id.into()));
        }
        Ok(())
    }

    pub fn in_library(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn()
            .query_row("SELECT in_library FROM items WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?
            .unwrap_or(false))
    }

    /// Saved items, optionally of one kind.
    pub fn library(&self, kind: Option<&str>, sort: LibrarySort) -> Result<Vec<Item>> {
        let order = match sort {
            LibrarySort::RecentlyAdded => "added_at DESC, name COLLATE NOCASE",
            LibrarySort::Name => "name COLLATE NOCASE, id",
            LibrarySort::LastWatched => {
                "MAX(COALESCE((SELECT MAX(updated_at) FROM progress p WHERE p.item_id = items.id), 0),
                     COALESCE((SELECT MAX(watched_at) FROM watched w WHERE w.item_id = items.id), 0)) DESC,
                 added_at DESC"
            }
        };
        let sql = format!(
            "SELECT {ITEM_COLS} FROM items WHERE in_library = 1 AND (?1 IS NULL OR kind = ?1) ORDER BY {order}"
        );
        let conn = self.conn();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([kind], item_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- progress -----------------------------------------------------

    /// Record the player's position. Call it periodically (every ~10 s),
    /// on pause and when playback stops.
    pub fn report_progress(
        &self,
        meta: &ItemMeta,
        video: &VideoRef,
        position_ms: i64,
        duration_ms: i64,
        at: i64,
    ) -> Result<ProgressOutcome> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        upsert_item(&tx, meta, at)?;
        let outcome = if duration_ms > 0
            && position_ms as f64 >= duration_ms as f64 * WATCHED_THRESHOLD
        {
            // The player keeps reporting through the credits: count a play
            // only once per viewing, i.e. when this viewing had a resume
            // point or the video was never watched.
            let had_progress: bool = tx
                .query_row(
                    "SELECT 1 FROM progress WHERE item_id = ?1 AND video_id = ?2",
                    [&meta.id, &video.video_id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            let was_watched: bool = tx
                .query_row(
                    "SELECT 1 FROM watched WHERE item_id = ?1 AND video_id = ?2",
                    [&meta.id, &video.video_id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if had_progress || !was_watched {
                mark_watched(&tx, &meta.id, video, at, 1)?;
            }
            ProgressOutcome::MarkedWatched
        } else if position_ms < MIN_RESUME_MS {
            if delete_progress(&tx, &meta.id, &video.video_id)? {
                add_tombstone(&tx, TOMB_PROGRESS, &meta.id, &video.video_id, at, 0)?;
            }
            ProgressOutcome::Ignored
        } else {
            tx.execute(
                "INSERT INTO progress (item_id, video_id, season, episode, position_ms, duration_ms, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (item_id, video_id) DO UPDATE SET
                    season = excluded.season, episode = excluded.episode,
                    position_ms = excluded.position_ms, duration_ms = excluded.duration_ms,
                    updated_at = excluded.updated_at",
                params![meta.id, video.video_id, video.season, video.episode, position_ms, duration_ms, at],
            )?;
            ProgressOutcome::Saved
        };
        tx.commit()?;
        Ok(outcome)
    }

    pub fn progress(&self, item_id: &str, video_id: &str) -> Result<Option<Progress>> {
        Ok(self
            .conn()
            .query_row(
                &format!(
                    "SELECT {PROGRESS_COLS} FROM progress WHERE item_id = ?1 AND video_id = ?2"
                ),
                [item_id, video_id],
                progress_from_row,
            )
            .optional()?)
    }

    /// Where to resume, if anywhere.
    pub fn resume_position(&self, item_id: &str, video_id: &str) -> Result<Option<i64>> {
        Ok(self.progress(item_id, video_id)?.map(|p| p.position_ms))
    }

    /// All resume points of an item (e.g. per episode).
    pub fn item_progress(&self, item_id: &str) -> Result<Vec<Progress>> {
        self.query(
            &format!(
                "SELECT {PROGRESS_COLS} FROM progress WHERE item_id = ?1 ORDER BY updated_at DESC"
            ),
            [item_id],
            progress_from_row,
        )
    }

    /// Merge a resume point from elsewhere (sync) that only knows the
    /// watched fraction. Ignored if the local one is newer or the video was
    /// watched after it. A known local duration is kept.
    pub fn merge_progress(
        &self,
        meta: &ItemMeta,
        video: &VideoRef,
        fraction: f64,
        at: i64,
    ) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        upsert_item(&tx, meta, at)?;
        let local: Option<(i64, i64)> = tx
            .query_row(
                "SELECT duration_ms, updated_at FROM progress WHERE item_id = ?1 AND video_id = ?2",
                [&meta.id, &video.video_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let watched_later: bool = tx
            .query_row(
                "SELECT 1 FROM watched WHERE item_id = ?1 AND video_id = ?2 AND watched_at >= ?3",
                params![meta.id, video.video_id, at],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        let stale = local.is_some_and(|(_, updated)| updated >= at);
        if !stale && !watched_later {
            let duration = local
                .map(|(d, _)| d)
                .filter(|&d| d > 0)
                .unwrap_or(REMOTE_PROGRESS_SCALE);
            let position = (fraction.clamp(0.0, 1.0) * duration as f64) as i64;
            tx.execute(
                "INSERT INTO progress (item_id, video_id, season, episode, position_ms, duration_ms, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (item_id, video_id) DO UPDATE SET
                    position_ms = excluded.position_ms, duration_ms = excluded.duration_ms,
                    updated_at = excluded.updated_at",
                params![meta.id, video.video_id, video.season, video.episode, position, duration, at],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn clear_progress(&self, item_id: &str, video_id: &str) -> Result<()> {
        let conn = self.conn();
        if delete_progress(&conn, item_id, video_id)? {
            add_tombstone(&conn, TOMB_PROGRESS, item_id, video_id, crate::now_ms(), 0)?;
        }
        Ok(())
    }

    /// Resume points changed after `since` (for sync).
    pub fn progress_since(&self, since: i64) -> Result<Vec<Progress>> {
        self.query(
            &format!(
                "SELECT {PROGRESS_COLS} FROM progress WHERE updated_at > ?1 ORDER BY updated_at"
            ),
            [since],
            progress_from_row,
        )
    }

    // ---- watched ------------------------------------------------------

    /// Mark a video watched (one more play) and drop its resume point.
    pub fn mark_watched(&self, meta: &ItemMeta, video: &VideoRef, at: i64) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        upsert_item(&tx, meta, at)?;
        mark_watched(&tx, &meta.id, video, at, 1)?;
        tx.commit()?;
        Ok(())
    }

    /// Merge a watched record from elsewhere (sync): keeps the later
    /// `watched_at` and the higher play count, and never adds a play.
    pub fn merge_watched(
        &self,
        meta: &ItemMeta,
        video: &VideoRef,
        watched_at: i64,
        plays: u32,
    ) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        upsert_item(&tx, meta, watched_at)?;
        tx.execute(
            "INSERT INTO watched (item_id, video_id, season, episode, watched_at, plays, origin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (item_id, video_id) DO UPDATE SET
                origin = CASE WHEN excluded.watched_at > watched_at THEN excluded.origin ELSE origin END,
                watched_at = MAX(watched_at, excluded.watched_at),
                plays = MAX(plays, excluded.plays)",
            params![
                meta.id,
                video.video_id,
                video.season,
                video.episode,
                watched_at,
                plays.max(1),
                ORIGIN_EXTERNAL
            ],
        )?;
        // An older resume point than the watch is stale.
        tx.execute(
            "DELETE FROM progress WHERE item_id = ?1 AND video_id = ?2 AND updated_at <= ?3",
            params![meta.id, video.video_id, watched_at],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn mark_unwatched(&self, item_id: &str, video_id: &str) -> Result<()> {
        self.mark_unwatched_at(item_id, video_id, crate::now_ms())
    }

    /// [`Self::mark_unwatched`] at a given time (Unix ms).
    pub fn mark_unwatched_at(&self, item_id: &str, video_id: &str, now: i64) -> Result<()> {
        let conn = self.conn();
        let plays: Option<u32> = conn
            .query_row(
                "DELETE FROM watched WHERE item_id = ?1 AND video_id = ?2 RETURNING plays",
                [item_id, video_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(plays) = plays {
            add_tombstone(&conn, TOMB_WATCHED, item_id, video_id, now, plays)?;
            // Same rule as sync: older resume points go with the mark.
            conn.execute(
                "DELETE FROM progress WHERE item_id = ?1 AND video_id = ?2 AND updated_at <= ?3",
                params![item_id, video_id, now],
            )?;
        }
        Ok(())
    }

    pub fn is_watched(&self, item_id: &str, video_id: &str) -> Result<bool> {
        Ok(self
            .conn()
            .query_row(
                "SELECT 1 FROM watched WHERE item_id = ?1 AND video_id = ?2",
                [item_id, video_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Watched videos of an item, for ticks on an episode list.
    pub fn watched_for_item(&self, item_id: &str) -> Result<Vec<Watched>> {
        self.query(
            &format!(
                "SELECT {WATCHED_COLS} FROM watched WHERE item_id = ?1 ORDER BY season, episode"
            ),
            [item_id],
            watched_from_row,
        )
    }

    /// Plays recorded on this device after `since`, not ones that came
    /// from another device or service. What gets pushed to Trakt.
    pub fn watched_here_since(&self, since: i64) -> Result<Vec<Watched>> {
        self.query(
            &format!(
                "SELECT {WATCHED_COLS} FROM watched WHERE watched_at > ?1 AND origin IS NULL ORDER BY watched_at"
            ),
            [since],
            watched_from_row,
        )
    }

    /// Watched records changed after `since` (for sync).
    pub fn watched_since(&self, since: i64) -> Result<Vec<Watched>> {
        self.query(
            &format!(
                "SELECT {WATCHED_COLS} FROM watched WHERE watched_at > ?1 ORDER BY watched_at"
            ),
            [since],
            watched_from_row,
        )
    }

    // ---- continue watching -------------------------------------------

    /// The continue-watching shelf, most recent first: items with a resume
    /// point, and series whose latest activity was finishing an episode.
    pub fn continue_watching(&self, limit: usize) -> Result<Vec<ContinueWatching>> {
        let conn = self.conn();
        let mut out: HashMap<String, ContinueWatching> = HashMap::new();

        let mut stmt = conn.prepare(&format!(
            "SELECT {ITEM_COLS}, p.item_id, p.video_id, p.season, p.episode, p.position_ms, p.duration_ms, p.updated_at
             FROM progress p JOIN items ON items.id = p.item_id
             WHERE items.cw_dismissed_at IS NULL OR p.updated_at > items.cw_dismissed_at
             ORDER BY p.updated_at DESC"
        ))?;
        let rows = stmt.query_map([], |r| {
            let item = item_from_row(r)?;
            let p = Progress {
                item_id: r.get(9)?,
                video: VideoRef {
                    video_id: r.get(10)?,
                    season: r.get(11)?,
                    episode: r.get(12)?,
                },
                position_ms: r.get(13)?,
                duration_ms: r.get(14)?,
                updated_at: r.get(15)?,
            };
            Ok((item, p))
        })?;
        for row in rows {
            let (item, p) = row?;
            // Rows come newest first; keep only the newest per item.
            out.entry(item.meta.id.clone()).or_insert(ContinueWatching {
                updated_at: p.updated_at,
                item: item.meta,
                kind: ContinueKind::Resume(p),
            });
        }

        // Latest finished episode per series.
        let mut stmt = conn.prepare(&format!(
            "SELECT {ITEM_COLS}, w.video_id, w.season, w.episode, w.watched_at
             FROM watched w JOIN items ON items.id = w.item_id
             WHERE items.kind = 'series'
               AND (items.cw_dismissed_at IS NULL OR w.watched_at > items.cw_dismissed_at)
               AND w.watched_at = (SELECT MAX(watched_at) FROM watched w2 WHERE w2.item_id = w.item_id)"
        ))?;
        let rows = stmt.query_map([], |r| {
            let item = item_from_row(r)?;
            let after = VideoRef {
                video_id: r.get(9)?,
                season: r.get(10)?,
                episode: r.get(11)?,
            };
            Ok((item, after, r.get::<_, i64>(12)?))
        })?;
        for row in rows {
            let (item, after, at) = row?;
            let newer = out.get(&item.meta.id).is_none_or(|cw| at > cw.updated_at);
            if newer {
                out.insert(
                    item.meta.id.clone(),
                    ContinueWatching {
                        item: item.meta,
                        kind: ContinueKind::NextUp { after },
                        updated_at: at,
                    },
                );
            }
        }

        let mut list: Vec<ContinueWatching> = out.into_values().collect();
        list.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.item.id.cmp(&b.item.id))
        });
        list.truncate(limit);
        Ok(list)
    }

    /// Series the user follows (see [`FollowedSeries`]), most recently
    /// watched first, then saved ones; at most `limit`.
    pub fn followed_series(&self, limit: usize) -> Result<Vec<FollowedSeries>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {ITEM_COLS}, items.cw_dismissed_at, w.video_id, w.season, w.episode, w.watched_at
             FROM items LEFT JOIN watched w ON w.item_id = items.id
               AND w.watched_at = (SELECT MAX(watched_at) FROM watched w2 WHERE w2.item_id = items.id)
             WHERE items.kind = 'series'
               AND (items.in_library = 1 OR w.item_id IS NOT NULL)
             ORDER BY w.watched_at IS NULL, w.watched_at DESC, items.added_at DESC
             LIMIT ?1"
        ))?;
        let rows = stmt.query_map([limit as i64], |r| {
            let item = item_from_row(r)?;
            let video_id: Option<String> = r.get(10)?;
            let at: Option<i64> = r.get(13)?;
            let last = video_id.zip(at).map(|(video_id, at)| {
                (
                    VideoRef {
                        video_id,
                        season: r.get(11).ok().flatten(),
                        episode: r.get(12).ok().flatten(),
                    },
                    at,
                )
            });
            Ok(FollowedSeries {
                item: item.meta,
                last,
                dismissed_at: r.get(9)?,
                in_library: item.in_library,
            })
        })?;
        let mut out: Vec<FollowedSeries> = Vec::new();
        for row in rows {
            let f = row?;
            // Two episodes finished in the same millisecond: keep one.
            if !out.iter().any(|o| o.item.id == f.item.id) {
                out.push(f);
            }
        }
        Ok(out)
    }

    /// Titles the user watched (finished, or got at least a fifth into),
    /// most recent first, at most `limit`, with when they last watched
    /// them. What "For you" recommendations start from.
    pub fn recent_titles(&self, limit: usize) -> Result<Vec<(ItemMeta, i64)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {ITEM_COLS}, MAX(a.at) AS last
             FROM (SELECT item_id, watched_at AS at FROM watched
                   UNION ALL
                   SELECT item_id, updated_at AS at FROM progress
                   WHERE duration_ms > 0 AND position_ms * 5 >= duration_ms) a
             JOIN items ON items.id = a.item_id
             GROUP BY items.id
             ORDER BY last DESC, items.id
             LIMIT ?1"
        ))?;
        let rows = stmt.query_map([limit as i64], |r| {
            let item = item_from_row(r)?;
            Ok((item.meta, r.get::<_, i64>(9)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Ids of every title with any watched video or resume point (so
    /// recommendations can leave out what the user already started).
    pub fn started_ids(&self) -> Result<std::collections::HashSet<String>> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT item_id FROM watched UNION SELECT item_id FROM progress")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Hide an item from continue watching until it is played again.
    pub fn dismiss_continue_watching(&self, item_id: &str, at: i64) -> Result<()> {
        self.conn().execute(
            "UPDATE items SET cw_dismissed_at = ?2 WHERE id = ?1",
            params![item_id, at],
        )?;
        Ok(())
    }

    // ---- key/value ----------------------------------------------------

    pub fn kv_get(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row("SELECT value FROM kv WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn kv_set(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    pub fn kv_delete(&self, key: &str) -> Result<()> {
        self.conn()
            .execute("DELETE FROM kv WHERE key = ?1", [key])?;
        Ok(())
    }

    fn query<T, P: rusqlite::Params>(
        &self,
        sql: &str,
        params: P,
        f: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(params, f)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn upsert_item(conn: &Connection, meta: &ItemMeta, at: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO items (id, kind, name, poster, background, year, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (id) DO UPDATE SET
            kind = excluded.kind, name = excluded.name,
            poster = COALESCE(excluded.poster, poster),
            background = COALESCE(excluded.background, background),
            year = COALESCE(excluded.year, year)",
        params![
            meta.id,
            meta.kind,
            meta.name,
            meta.poster,
            meta.background,
            meta.year,
            at
        ],
    )?;
    Ok(())
}

fn mark_watched(
    conn: &Connection,
    item_id: &str,
    video: &VideoRef,
    at: i64,
    plays: u32,
) -> Result<()> {
    conn.execute(
        "INSERT INTO watched (item_id, video_id, season, episode, watched_at, plays)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (item_id, video_id) DO UPDATE SET
            watched_at = MAX(watched_at, excluded.watched_at),
            plays = plays + excluded.plays,
            origin = NULL",
        params![
            item_id,
            video.video_id,
            video.season,
            video.episode,
            at,
            plays
        ],
    )?;
    delete_progress(conn, item_id, &video.video_id)?;
    Ok(())
}

/// True if there was one.
fn delete_progress(conn: &Connection, item_id: &str, video_id: &str) -> Result<bool> {
    let n = conn.execute(
        "DELETE FROM progress WHERE item_id = ?1 AND video_id = ?2",
        [item_id, video_id],
    )?;
    Ok(n > 0)
}

pub(crate) const TOMB_PROGRESS: &str = "progress";
pub(crate) const TOMB_WATCHED: &str = "watched";
/// `watched.origin` of plays merged from a service such as Trakt.
pub const ORIGIN_EXTERNAL: &str = "external";

pub(crate) fn add_tombstone(
    conn: &Connection,
    kind: &str,
    item_id: &str,
    video_id: &str,
    at: i64,
    plays: u32,
) -> Result<()> {
    conn.execute(
        "INSERT INTO tombstones (kind, item_id, video_id, at, plays) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (kind, item_id, video_id) DO UPDATE SET
            at = MAX(at, excluded.at), plays = MAX(plays, excluded.plays)",
        params![kind, item_id, video_id, at, plays],
    )?;
    Ok(())
}
