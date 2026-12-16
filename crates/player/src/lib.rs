//! Public player API. Phase 0 stub: libmpv is wired in by the spike.

#[derive(Debug, thiserror::Error)]
pub enum PlayerError {
    #[error("player backend not available yet")]
    Unavailable,
}

/// Playback state as seen by the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackState {
    #[default]
    Idle,
    Loading,
    Playing,
    Paused,
    Ended,
}

/// Placeholder player handle.
#[derive(Debug, Default)]
pub struct Player {
    state: PlaybackState,
}

impl Player {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn state(&self) -> PlaybackState {
        self.state
    }
    pub fn load(&mut self, _url: &str) -> Result<(), PlayerError> {
        Err(PlayerError::Unavailable)
    }
}
