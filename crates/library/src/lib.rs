//! Local library and watch state, stored in SQLite.
//!
//! * the user's **library** (saved movies and series),
//! * **resume points** per video,
//! * **watched** marks with play counts (the history Trakt sync uses),
//! * **continue watching**, built from the two above,
//! * [`sync`]: all of it as a mergeable document for syncing devices.
//!
//! [`Library`] is synchronous (SQLite is local and fast); call it from
//! `spawn_blocking` in async code. All timestamps are Unix milliseconds.

mod model;
mod next;
mod schema;
mod store;
pub mod sync;

pub use model::*;
pub use next::next_episode;
pub use store::{Library, ORIGIN_EXTERNAL};
pub use sync::{LibraryState, MergeStats};

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("unknown item {0}")]
    UnknownItem(String),
    #[error("database is from a newer version of the app (schema {0})")]
    FutureSchema(i64),
}

/// Current time in Unix milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
