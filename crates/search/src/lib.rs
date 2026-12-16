//! Search across every installed add-on that can search, plus TMDB when
//! the user has entered a TMDB key.
//!
//! Add-ons search through the Stremio protocol: a catalog that declares the
//! `search` extra answers `catalog/{type}/{id}/search={query}.json`. Each
//! searchable catalog is queried in parallel; results arrive progressively,
//! are merged by IMDb id ([`merge`]), ranked by how well the title matches,
//! and grouped into Movies, Series and More. Finished searches are cached in
//! memory for a few minutes, and [`RecentSearches`] keeps the user's last
//! queries.
//!
//! The crate ships no add-on and queries nothing the user didn't install.

pub mod engine;
pub mod merge;
pub mod query;
pub mod recent;
pub mod tmdb;

pub use engine::{SearchEngine, SearchResults, SearchTarget, search_targets};
pub use merge::{Group, SearchHit};
pub use query::{MIN_QUERY_CHARS, Query};
pub use recent::RecentSearches;
pub use tmdb::TmdbSearch;

use std::time::Duration;

/// How long the UI waits after the last keystroke before searching.
pub const DEBOUNCE: Duration = Duration::from_millis(350);
