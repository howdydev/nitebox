//! Local media library ("My files"): the user picks folders (a local disk or
//! a network share such as `\\nas\video`), Nitebox finds the video files in
//! them, works out the title (and season / episode) from each file name and
//! matches it to an IMDb id through the same search the app already uses.
//! Matched files then show up as sources of that title next to add-on
//! streams; unmatched ones get a `local:` id and their own simple page.
//!
//! This crate is pure logic plus file system walking: no network, no UI.
//! The app glue (app-desktop `local.rs`) does the lookups and the UI.

pub mod index;
pub mod matcher;
pub mod parse;
pub mod scan;

pub use index::{FileEntry, Index, LOCAL_PREFIX, Lookup, Match, Title, TitleKind};
pub use matcher::{Candidate, choose};
pub use parse::{Parsed, ParsedKind, is_video, parse};
pub use scan::{ScanReport, scan};
