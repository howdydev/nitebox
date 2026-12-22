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

/// Film series (keep in step with COLLECTIONS in the server's tmdb.rs).
/// Cards in the "Collections" row have ids `nbcol:<label>` and open the
/// `collection` catalog with the label as its genre.
const COLLECTIONS: &[&str] = &[
    "James Bond",
    "Harry Potter",
    "The Lord of the Rings",
    "The Hobbit",
    "Star Wars",
    "The Avengers",
    "Iron Man",
    "Captain America",
    "Thor",
    "Guardians of the Galaxy",
    "Spider-Man (MCU)",
    "X-Men",
    "The Dark Knight",
    "Jurassic Park",
    "Mission: Impossible",
    "Fast & Furious",
    "John Wick",
    "The Matrix",
    "Indiana Jones",
    "Back to the Future",
    "Pirates of the Caribbean",
    "The Bourne films",
    "The Hunger Games",
    "Alien",
    "Terminator",
    "Rocky",
    "Creed",
    "Die Hard",
    "The Godfather",
    "Toy Story",
    "Shrek",
    "How to Train Your Dragon",
    "Despicable Me",
    "Kung Fu Panda",
    "Mad Max",
    "Planet of the Apes",
    "Ocean's",
    "Men in Black",
    "The Conjuring",
    "Dune",
];
/// Collections a kids profile sees (keep in step with the server).
const KIDS_COLLECTIONS: &[&str] = &[
    "Toy Story",
    "Shrek",
    "How to Train Your Dragon",
    "Despicable Me",
    "Kung Fu Panda",
];
/// The catalog that lists one collection's films in watch order.
pub const COLLECTION_CATALOG: &str = "collection";
const COLLECTION_PREFIX: &str = "nbcol:";
/// The catalog that lists one person's films or series; its genre is the
/// TMDB person id. Not in the manifest: only cast buttons open it.
pub const PERSON_CATALOG: &str = "person";

/// "For you": films and series like the given titles (genre = IMDb ids,
/// comma-separated, most recent first). Not in the manifest: Home asks
/// for it with what the user watched. The cards mix films and series.
pub const FOR_YOU_CATALOG: &str = "foryou";
/// Most watched titles "For you" starts from (the server takes 8).
pub const FOR_YOU_SEEDS: usize = 8;

/// The "For you" catalog, added to the built-in add-on for one request.
pub fn for_you_catalog() -> mp_core::addons::ManifestCatalog {
    serde_json::from_value(serde_json::json!({
        "type": "movie", "id": FOR_YOU_CATALOG, "name": "For you",
        "extra": [{ "name": "genre", "isRequired": true }],
    }))
    .expect("for you catalog")
}

/// Discover sources for a person's films and series (cast buttons).
pub fn person_sources() -> Vec<crate::catalog::CatalogSource> {
    [("movie", "Films"), ("series", "Series")]
        .into_iter()
        .map(|(type_, name)| crate::catalog::CatalogSource {
            addon_id: ID.to_owned(),
            addon_name: "Nitebox".to_owned(),
            type_: type_.to_owned(),
            id: PERSON_CATALOG.to_owned(),
            name: name.to_owned(),
            genres: Vec::new(),
            genre_required: true,
            paged: false,
        })
        .collect()
}

/// The collection a card stands for, from its id.
pub fn collection_of(id: &str) -> Option<&str> {
    id.strip_prefix(COLLECTION_PREFIX).filter(|l| !l.is_empty())
}

fn enabled() -> bool {
    !matches!(
        std::env::var("NITEBOX_CATALOG").as_deref(),
        Ok("0" | "false" | "off")
    )
}

/// The server in use (as for cloud sync), without the services handle,
/// with a self-hosted server's access code in the path.
pub fn server(services: Option<&crate::services::Services>) -> String {
    match services {
        Some(s) => mp_cloud::catalog_base(
            &crate::cloud::server_url(s),
            crate::cloud::access_code(s).as_deref(),
        ),
        None => mp_cloud::catalog_base(
            &std::env::var("NITEBOX_SYNC_URL")
                .ok()
                .filter(|u| !u.is_empty())
                .unwrap_or_else(|| mp_cloud::DEFAULT_SERVER.into()),
            std::env::var("NITEBOX_SYNC_CODE").ok().as_deref(),
        ),
    }
}

/// The manifest, built here so Home needs no extra request to start.
#[cfg(test)]
fn manifest() -> Manifest {
    manifest_for(false)
}

/// Whether the profile in use is a kids profile.
pub fn kids(services: Option<&crate::services::Services>) -> bool {
    services.is_some_and(|s| s.profile().kids)
}

fn manifest_for(kids: bool) -> Manifest {
    let collections: Vec<&str> = COLLECTIONS
        .iter()
        .copied()
        .filter(|c| !kids || KIDS_COLLECTIONS.contains(c))
        .collect();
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
        if type_ == "movie" {
            catalogs.push(serde_json::json!({
                "type": "movie", "id": "collections", "name": "Collections",
                "extra": [{ "name": "skip" }],
            }));
            catalogs.push(serde_json::json!({
                "type": "movie", "id": COLLECTION_CATALOG, "name": "Collection",
                "extra": [{ "name": "genre", "options": collections, "isRequired": true }],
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
/// installed it by hand). On a kids profile the built-in catalog is the
/// family one and other add-ons keep their streams but lose their
/// catalogs (so Home, Discover and search show family titles only).
pub fn with_builtin(
    mut addons: Vec<InstalledAddon>,
    services: Option<&crate::services::Services>,
) -> Vec<InstalledAddon> {
    let kids = kids(services);
    if kids {
        addons.retain(|a| a.manifest.id != ID);
        for a in &mut addons {
            a.manifest.catalogs.clear();
        }
    }
    if enabled() && !addons.iter().any(|a| a.manifest.id == ID) {
        let base = server(services);
        let path = if kids { "tmdb/kids" } else { "tmdb" };
        addons.insert(
            0,
            InstalledAddon {
                transport_url: format!("{}/{path}/manifest.json", base.trim_end_matches('/')),
                manifest: manifest_for(kids),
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

    #[test]
    fn for_you_is_not_a_home_row() {
        assert!(manifest().catalogs.iter().all(|c| c.id != FOR_YOU_CATALOG));
        let c = for_you_catalog();
        assert_eq!(
            (c.type_.as_str(), c.id.as_str()),
            ("movie", FOR_YOU_CATALOG)
        );
    }

    #[test]
    fn collection_cards() {
        assert_eq!(collection_of("nbcol:James Bond"), Some("James Bond"));
        assert_eq!(collection_of("nbcol:"), None);
        assert_eq!(collection_of("tt0113189"), None);
        // The films list is browsable (needs a genre) but never a Home row.
        let m = manifest();
        let c = m
            .catalogs
            .iter()
            .find(|c| c.id == COLLECTION_CATALOG)
            .unwrap();
        let src = crate::catalog::CatalogSource::from_manifest(ID, "Nitebox", c).unwrap();
        assert!(src.genre_required);
        assert_eq!(src.genres.len(), COLLECTIONS.len());
        let kids = manifest_for(true);
        let c = kids
            .catalogs
            .iter()
            .find(|c| c.id == COLLECTION_CATALOG)
            .unwrap();
        let src = crate::catalog::CatalogSource::from_manifest(ID, "Nitebox", c).unwrap();
        assert_eq!(src.genres.len(), KIDS_COLLECTIONS.len());
        assert!(KIDS_COLLECTIONS.iter().all(|k| COLLECTIONS.contains(k)));
    }
}
