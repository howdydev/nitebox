//! Subtitles.
//!
//! * [`SubtitleTrack`]: one subtitle choice, from an add-on, OpenSubtitles
//!   or the video file itself, with a normalized [`Language`].
//! * [`rank_tracks`]: orders tracks by the user's preferred languages.
//! * [`opensubtitles`]: search and download from OpenSubtitles.com,
//!   including the file-hash match that finds subtitles synced to the
//!   exact release.
//! * [`SubtitleSettings`]: sync offset and styling, turned into mpv
//!   properties by [`SubtitleSettings::mpv_options`].
//!
//! mpv loads SRT, VTT and ASS files straight from their URLs
//! (`sub-add <url>`), so no subtitle parsing happens here.

mod hash;
mod lang;
pub mod opensubtitles;
mod style;
mod track;

pub use hash::{HashError, movie_hash};
pub use lang::Language;
pub use style::{Color, OFFSET_STEP_MS, SubtitleSettings, SubtitleStyle, VerticalAlign};
pub use track::{SubtitleSource, SubtitleTrack, rank_tracks};
