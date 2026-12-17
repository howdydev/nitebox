//! The built-in Nitebox catalog: Home rows (trending, popular, top rated,
//! by genre), search and title details from TMDB, served through the
//! Nitebox server (`crates/sync-server/src/tmdb.rs`) with its own key and
//! cache. It is a Stremio-style add-on that is always first in the list,
//! so users need neither Cinemeta nor their own TMDB key. Metadata only:
//! it never gives streams.
//!
//! When it answers, Cinemeta's Home rows are hidden (they would repeat
//! it); when it fails, they show as before. Set `NITEBOX_CATALOG=0` to
//! turn it off.

use mp_core::addons::{InstalledAddon, Manifest};

pub const ID: &str = "app.nitebox.catalog";
/// Cinemeta's add-on id: its rows are the fallback.
pub const CINEMETA: &str = "com.linvo.cinemeta";

/// Shown in Settings > About, as TMDB's terms ask.
pub const TMDB_NOTICE: &str =
    "This product uses the TMDB API but is not endorsed or certified by TMDB";

// Keep in step with MOVIE_GENRES / TV_GENRES in the server's tmdb.rs.
const MOVIE_GENRES: &[&str] = &[
    "Action",
    "Adventure",
    "Animation",
    "Comedy",
    "Crime",
    "Documentary",
    "Drama",
    "Family",
    "Fantasy",
    "History",
    "Horror",
    "Music",
    "Mystery",
    "Romance",
    "Science Fiction",
    "Thriller",
    "War",
    "Western",
];
const TV_GENRES: &[&str] = &[
    "Action & Adventure",
    "Animation",
    "Comedy",
    "Crime",
    "Documentary",
    "Drama",
    "Family",
    "Kids",
    "Mystery",
    "Reality",
    "Sci-Fi & Fantasy",
    "War & Politics",
    "Western",
];

fn enabled() -> bool {
    !matches!(
        std::env::var("NITEBOX_CATALOG").as_deref(),
        Ok("0" | "false" | "off")
    )
}

/// The server in use (as for cloud sync), without the services handle.
fn server(services: Option<&crate::services::Services>) -> String {
    match services {
        Some(s) => crate::cloud::server_url(s),
        None => std::env::var("NITEBOX_SYNC_URL")
            .ok()
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| mp_cloud::DEFAULT_SERVER.into()),
    }
}

/// The manifest, built here so Home needs no extra request to start.
fn manifest() -> Manifest {
    let mut catalogs = Vec::new();
    for (type_, genres) in [("movie", MOVIE_GENRES), ("series", TV_GENRES)] {
        for (id, name, genre) in [
            ("trending", "Trending", false),
            ("popular", "Popular", true),
            ("top", "Top rated", true),
        ] {
            let mut extra = vec![serde_json::json!({ "name": "skip" })];
            if genre {
                extra.insert(0, serde_json::json!({ "name": "genre", "options": genres }));
            }
            catalogs.push(serde_json::json!({
                "type": type_, "id": id, "name": name, "extra": extra,
            }));
        }
        catalogs.push(serde_json::json!({
            "type": type_, "id": "search", "name": "Search",
            "extra": [{ "name": "search", "isRequired": true }],
        }));
    }
    serde_json::from_value(serde_json::json!({
        "id": ID,
        "version": "1.0.0",
        "name": "Nitebox",
        "description": TMDB_NOTICE,
        "types": ["movie", "series"],
        "resources": ["catalog", { "name": "meta", "types": ["movie", "series"], "idPrefixes": ["tt"] }],
        "idPrefixes": ["tt"],
        "catalogs": catalogs,
    }))
    .expect("built-in manifest")
}

/// `addons` with the built-in catalog first (unless it is off, or the user
/// installed it by hand).
pub fn with_builtin(
    mut addons: Vec<InstalledAddon>,
    services: Option<&crate::services::Services>,
) -> Vec<InstalledAddon> {
    if enabled() && !addons.iter().any(|a| a.manifest.id == ID) {
        let base = server(services);
        addons.insert(
            0,
            InstalledAddon {
                transport_url: format!("{}/tmdb/manifest.json", base.trim_end_matches('/')),
                manifest: manifest(),
                enabled: true,
            },
        );
    }
    addons
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_is_valid() {
        let m = manifest();
        mp_core::addons::validate_manifest(&m).unwrap();
        assert!(m.supports("meta", "series", Some("tt0903747")));
        assert!(!m.supports("stream", "movie", Some("tt0903747")));
    }
}
