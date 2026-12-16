//! Models and a small HTTP client for the Stremio-compatible add-on protocol.
//!
//! This crate only describes the public protocol (manifest, catalog, meta,
//! stream and subtitles responses). It ships no add-on and no content source.

pub mod client;
pub mod models;

pub use client::{AddonClient, AddonError};
pub use models::*;
