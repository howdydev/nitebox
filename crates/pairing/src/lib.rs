//! Pair devices on the local network and keep their setup in sync.
//!
//! Watch progress already syncs through Trakt (`mp-sync`). This crate
//! covers the rest, with no server: the PC and the TV pair once, then copy
//! installed add-ons, settings and, only if the user agrees, debrid and
//! OpenSubtitles sign-ins.
//!
//! # Pairing
//!
//! The waiting device (usually the TV) calls [`SyncService::open_invite`]
//! and shows the code and QR code. The other device either scans the QR
//! ([`InviteLink`]) or finds the TV in [`SyncService::discovered`] (mDNS)
//! and the user types the code ([`SyncService::pair_with_code`]).
//!
//! # Security
//!
//! The code is the password of a SPAKE2 exchange, whose key becomes the PSK
//! of a `Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s` handshake. A wrong code
//! fails the handshake; an eavesdropper learns nothing it can brute-force
//! offline, and the invite closes after [`invite::MAX_ATTEMPTS`] wrong
//! codes or [`invite::INVITE_TTL`]. Paired devices keep each other's public
//! keys and later sync over `Noise_IK`, which rejects any device not paired.
//! Everything after the handshake is encrypted and authenticated.
//!
//! # Sync
//!
//! A three-way merge per key against the last synced state ([`merge`]):
//! one-sided changes win, removals spread, and when both devices changed
//! the same thing the device where "Sync now" was pressed wins (or the
//! other one, with [`SyncOptions::prefer_other`]). See [`data`] for what is
//! synced and what is kept per device.

pub mod data;
pub mod discovery;
pub mod identity;
pub mod invite;
pub mod merge;
pub mod peers;
pub mod service;
pub mod session;
pub mod wire;

pub use data::{AppSource, Section, SourceError, SyncSource};
pub use discovery::DiscoveredDevice;
pub use identity::{Identity, Platform};
pub use invite::{Invite, InviteLink, LinkError, QrMatrix};
pub use merge::Side;
pub use peers::PeerInfo;
pub use service::{SyncConfig, SyncOptions, SyncService};
pub use session::SyncReport;

/// Something the UI may want to react to.
#[derive(Debug, Clone)]
pub enum SyncEvent {
    /// The list from [`SyncService::discovered`] changed.
    DevicesChanged,
    /// A device was paired (from either side).
    Paired(PeerInfo),
    /// Another device synced with this one: reload settings and add-ons.
    Synced(SyncReport),
    /// Someone tried to pair with a wrong code.
    PairingFailed { reason: String },
    /// The open invite closed before use (too many wrong codes).
    InviteClosed { reason: String },
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network error: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not reach the device")]
    Unreachable,
    #[error("the device took too long to answer")]
    Timeout,
    #[error("the code is not right")]
    WrongCode,
    #[error("the device is not showing a pairing code")]
    NotPairing,
    #[error("the device is busy with another sync")]
    Busy,
    #[error("the other device no longer knows this one; pair again")]
    UnknownDevice,
    #[error("the device answering is not the one in the QR code")]
    KeyMismatch,
    #[error("the other device runs an incompatible version")]
    Version,
    #[error("not paired with {0}")]
    NotPaired(String),
    #[error("sharing sign-ins is turned off on this device")]
    CredentialsNotAllowed,
    #[error("refused: {0}")]
    Refused(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("{0}")]
    Source(SourceError),
    #[error("could not save paired devices: {0}")]
    Store(String),
}
