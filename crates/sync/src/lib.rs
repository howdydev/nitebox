//! Syncing watch state with other places.
//!
//! [`trakt`] signs in to Trakt with the device-code flow, scrobbles while
//! playing, and two-way syncs watched history and resume points with the
//! local [`mp_library::Library`].

pub mod trakt;
