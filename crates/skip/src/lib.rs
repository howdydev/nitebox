//! Intro and credits detection, for the player's "Skip intro" and "Next
//! episode" buttons.
//!
//! Sources, best first (see [`SkipSegments::merge`]):
//! 1. [`chapters`]: chapter markers named like *Intro*, *Opening*,
//!    *Credits*, *Recap*, *Preview*.
//! 2. [`aniskip`]: crowd-sourced anime opening/ending times by MAL id.
//! 3. [`fingerprint`] + [`season`]: local detection. Audio that repeats
//!    across episodes of a season near the start is the intro, near the
//!    end the credits. Results are cached per show and season.
//!
//! [`overlay::prompt`] turns segments plus the playback position into what
//! the overlay should show. All times are seconds.

pub mod aniskip;
pub mod audio;
pub mod chapters;
pub mod fingerprint;
pub mod overlay;
pub mod season;
mod segment;

pub use segment::{Segment, SegmentKind, SkipSegments, SkipSource};
