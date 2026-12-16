//! Models, HTTP client and add-on manager for the Stremio-compatible add-on
//! protocol.
//!
//! This crate only implements the public protocol (manifest, catalog, meta,
//! stream and subtitles responses). It ships no add-on and no content
//! source: the add-on list starts empty and users install add-ons
//! themselves by manifest URL.

pub mod aggregate;
pub mod cache;
pub mod client;
pub mod manager;
pub mod models;
pub mod ranking;

pub use aggregate::{
    AddonFailure, AddonStream, Aggregated, Aggregator, CatalogPage, FailureKind, Tagged,
};
pub use cache::{CachePolicy, ResponseCache};
pub use client::{AddonClient, AddonError};
pub use manager::{
    AddonManager, InstallOutcome, InstalledAddon, ManagerError, OnDuplicate, ValidationError,
    validate_manifest,
};
pub use models::*;
pub use ranking::{Ranked, RankingConfig, StreamAttributes, rank_by, rank_streams};
