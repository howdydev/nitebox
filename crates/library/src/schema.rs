//! Schema migrations, tracked with SQLite's `user_version`.

use rusqlite::Connection;

use crate::LibraryError;

/// Each entry upgrades from version `i` to `i + 1`.
const MIGRATIONS: &[&str] = &[
    // 0 -> 1
    r#"
    CREATE TABLE items (
        id            TEXT PRIMARY KEY,
        kind          TEXT NOT NULL,
        name          TEXT NOT NULL,
        poster        TEXT,
        background    TEXT,
        year          TEXT,
        in_library    INTEGER NOT NULL DEFAULT 0,
        added_at      INTEGER,
        cw_dismissed_at INTEGER,
        updated_at    INTEGER NOT NULL
    );
    CREATE INDEX items_library ON items(in_library, added_at);

    CREATE TABLE progress (
        item_id     TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
        video_id    TEXT NOT NULL,
        season      INTEGER,
        episode     INTEGER,
        position_ms INTEGER NOT NULL,
        duration_ms INTEGER NOT NULL,
        updated_at  INTEGER NOT NULL,
        PRIMARY KEY (item_id, video_id)
    );
    CREATE INDEX progress_recent ON progress(updated_at);

    CREATE TABLE watched (
        item_id    TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
        video_id   TEXT NOT NULL,
        season     INTEGER,
        episode    INTEGER,
        watched_at INTEGER NOT NULL,
        plays      INTEGER NOT NULL DEFAULT 1,
        PRIMARY KEY (item_id, video_id)
    );
    CREATE INDEX watched_recent ON watched(watched_at);

    -- Small key/value store for other modules (e.g. sync cursors).
    CREATE TABLE kv (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    "#,
    // 1 -> 2: device sync (see `sync.rs`).
    r#"
    -- When library membership last changed (add or remove), so devices can
    -- tell which change is newer.
    ALTER TABLE items ADD COLUMN library_at INTEGER;
    UPDATE items SET library_at = COALESCE(added_at, updated_at) WHERE in_library = 1;

    -- Which device recorded the latest play: NULL is this device, else a
    -- device id or 'external' (e.g. pulled from Trakt). Only this device's
    -- own plays are pushed to Trakt, so a play never gets there twice.
    ALTER TABLE watched ADD COLUMN origin TEXT;

    -- Deletions that must spread to other devices: a cleared resume point
    -- ('progress') or an unwatched mark ('watched'). Anything of that kind
    -- for the video dated at or before `at` is gone.
    CREATE TABLE tombstones (
        kind     TEXT NOT NULL,
        item_id  TEXT NOT NULL,
        video_id TEXT NOT NULL,
        at       INTEGER NOT NULL,
        -- For an unwatch, the play count it removed.
        plays    INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (kind, item_id, video_id)
    );
    "#,
];

pub fn migrate(conn: &mut Connection) -> Result<(), LibraryError> {
    conn.pragma_update(None, "foreign_keys", true)?;
    // WAL keeps readers (UI) from blocking on writes (player progress).
    // In-memory databases answer "memory", which is fine.
    let _: String = conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))?;

    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let target = MIGRATIONS.len() as i64;
    if version > target {
        return Err(LibraryError::FutureSchema(version));
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
        tracing::info!(version = i + 1, "library schema migrated");
    }
    Ok(())
}
