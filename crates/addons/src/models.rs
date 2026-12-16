//! Serde models for Stremio-compatible add-on responses.
//!
//! Every struct is lenient: unknown fields are ignored and most fields are
//! optional, because add-ons in the wild vary a lot.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// `GET {base}/manifest.json`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub id: String,
    pub version: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default)]
    pub resources: Vec<Resource>,
    #[serde(default)]
    pub catalogs: Vec<ManifestCatalog>,
    #[serde(default)]
    pub id_prefixes: Option<Vec<String>>,
    #[serde(default)]
    pub behavior_hints: ManifestBehaviorHints,
}

impl Manifest {
    /// Whether the add-on offers `resource` (e.g. "stream") for `type_`
    /// and an item id, honouring per-resource and global `idPrefixes`.
    pub fn supports(&self, resource: &str, type_: &str, id: Option<&str>) -> bool {
        self.resources.iter().any(|r| {
            if r.name() != resource {
                return false;
            }
            let types = r.types().unwrap_or(&self.types);
            if !types.iter().any(|t| t == type_) {
                return false;
            }
            let prefixes = r.id_prefixes().or(self.id_prefixes.as_deref());
            match (id, prefixes) {
                (Some(id), Some(p)) => p.iter().any(|p| id.starts_with(p.as_str())),
                _ => true,
            }
        })
    }
}

/// A resource is either a bare name (`"stream"`) or a detailed object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Resource {
    Short(String),
    Full {
        name: String,
        #[serde(default)]
        types: Option<Vec<String>>,
        #[serde(default, rename = "idPrefixes")]
        id_prefixes: Option<Vec<String>>,
    },
}

impl Resource {
    pub fn name(&self) -> &str {
        match self {
            Resource::Short(n) => n,
            Resource::Full { name, .. } => name,
        }
    }
    pub fn types(&self) -> Option<&Vec<String>> {
        match self {
            Resource::Short(_) => None,
            Resource::Full { types, .. } => types.as_ref(),
        }
    }
    pub fn id_prefixes(&self) -> Option<&[String]> {
        match self {
            Resource::Short(_) => None,
            Resource::Full { id_prefixes, .. } => id_prefixes.as_deref(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestCatalog {
    #[serde(rename = "type")]
    pub type_: String,
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub extra: Vec<CatalogExtra>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogExtra {
    pub name: String,
    #[serde(default)]
    pub is_required: bool,
    #[serde(default)]
    pub options: Option<Vec<String>>,
    #[serde(default)]
    pub options_limit: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestBehaviorHints {
    #[serde(default)]
    pub adult: bool,
    #[serde(default)]
    pub p2p: bool,
    #[serde(default)]
    pub configurable: bool,
    #[serde(default)]
    pub configuration_required: bool,
}

/// `GET {base}/catalog/{type}/{id}[/{extra}].json`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogResponse {
    #[serde(default)]
    pub metas: Vec<MetaPreview>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaPreview {
    pub id: String,
    #[serde(rename = "type")]
    pub type_: String,
    pub name: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub poster_shape: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub release_info: Option<String>,
    #[serde(default)]
    pub imdb_rating: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub runtime: Option<String>,
}

/// `GET {base}/meta/{type}/{id}.json`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetaResponse {
    pub meta: MetaItem,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaItem {
    pub id: String,
    #[serde(rename = "type")]
    pub type_: String,
    pub name: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub release_info: Option<String>,
    #[serde(default)]
    pub runtime: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub videos: Vec<Video>,
    #[serde(default)]
    pub imdb_rating: Option<String>,
    /// Legacy cast / director lists (Cinemeta still sends them).
    #[serde(default, deserialize_with = "lenient_strings")]
    pub cast: Vec<String>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub director: Vec<String>,
    /// People and genres as links (`category` "Cast", "Directors", "Genres"...).
    #[serde(default)]
    pub links: Vec<MetaLink>,
    #[serde(default)]
    pub trailers: Vec<Trailer>,
}

impl MetaItem {
    /// Names from `links` of a category ("Cast", "Directors"), else `fallback`.
    pub fn people(&self, category: &str, fallback: &[String]) -> Vec<String> {
        let from_links: Vec<String> = self
            .links
            .iter()
            .filter(|l| l.category.eq_ignore_ascii_case(category))
            .map(|l| l.name.clone())
            .collect();
        if from_links.is_empty() {
            fallback.to_vec()
        } else {
            from_links
        }
    }

    /// The first YouTube trailer id, if any.
    pub fn trailer_youtube_id(&self) -> Option<&str> {
        self.trailers
            .iter()
            .find(|t| {
                t.type_
                    .as_deref()
                    .is_none_or(|k| k.eq_ignore_ascii_case("trailer"))
            })
            .or(self.trailers.first())
            .map(|t| t.source.as_str())
            .filter(|s| !s.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetaLink {
    pub name: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trailer {
    /// A YouTube video id.
    pub source: String,
    #[serde(rename = "type", default)]
    pub type_: Option<String>,
}

/// A list of strings, accepting null or a single string too.
fn lenient_strings<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        One(String),
        Many(Vec<serde_json::Value>),
        Null(()),
    }
    Ok(match Option::<Raw>::deserialize(d)? {
        Some(Raw::One(s)) => vec![s],
        Some(Raw::Many(v)) => v
            .into_iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    })
}

/// An episode (series) or a part of a channel.
///
/// Add-ons use `title` or `name` for the title and `episode` or `number`
/// for the episode, sometimes both at once; either spelling is accepted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "RawVideo")]
pub struct Video {
    pub id: String,
    pub title: Option<String>,
    pub released: Option<String>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub thumbnail: Option<String>,
    pub overview: Option<String>,
}

#[derive(Deserialize)]
struct RawVideo {
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    released: Option<String>,
    #[serde(default)]
    season: Option<u32>,
    #[serde(default)]
    episode: Option<u32>,
    #[serde(default)]
    number: Option<u32>,
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(default)]
    overview: Option<String>,
}

impl From<RawVideo> for Video {
    fn from(r: RawVideo) -> Self {
        Video {
            id: r.id,
            title: r.title.or(r.name),
            released: r.released,
            season: r.season,
            episode: r.episode.or(r.number),
            thumbnail: r.thumbnail,
            overview: r.overview,
        }
    }
}

/// `GET {base}/stream/{type}/{id}.json`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamResponse {
    #[serde(default)]
    pub streams: Vec<Stream>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stream {
    #[serde(flatten)]
    pub source: StreamSource,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub subtitles: Vec<Subtitle>,
    #[serde(default)]
    pub behavior_hints: StreamBehaviorHints,
}

/// Where the stream comes from. Exactly one of these is expected.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StreamSource {
    Url {
        url: String,
    },
    Torrent {
        #[serde(rename = "infoHash")]
        info_hash: String,
        #[serde(default, rename = "fileIdx")]
        file_idx: Option<u32>,
        #[serde(default)]
        sources: Vec<String>,
    },
    YouTube {
        #[serde(rename = "ytId")]
        yt_id: String,
    },
    External {
        #[serde(rename = "externalUrl")]
        external_url: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamBehaviorHints {
    #[serde(default)]
    pub not_web_ready: bool,
    #[serde(default)]
    pub binge_group: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub video_size: Option<u64>,
    #[serde(default)]
    pub proxy_headers: Option<ProxyHeaders>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProxyHeaders {
    #[serde(default)]
    pub request: HashMap<String, String>,
    #[serde(default)]
    pub response: HashMap<String, String>,
}

/// `GET {base}/subtitles/{type}/{id}[/{extra}].json`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitlesResponse {
    #[serde(default)]
    pub subtitles: Vec<Subtitle>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Subtitle {
    #[serde(default)]
    pub id: Option<String>,
    pub url: String,
    pub lang: String,
}

#[cfg(test)]
mod meta_tests {
    use super::*;

    #[test]
    fn people_and_trailers() {
        let m: MetaItem = serde_json::from_value(serde_json::json!({
            "id": "tt1", "type": "movie", "name": "X", "imdbRating": "7.9",
            "cast": ["A", "B"], "director": null,
            "links": [
                {"name": "Drama", "category": "Genres", "url": "stremio:///x"},
                {"name": "D1", "category": "Directors", "url": "stremio:///y"}
            ],
            "trailers": [{"source": "abc123", "type": "Trailer"}]
        }))
        .unwrap();
        assert_eq!(m.people("Cast", &m.cast), ["A", "B"]);
        assert_eq!(m.people("Directors", &m.director), ["D1"]);
        assert_eq!(m.trailer_youtube_id(), Some("abc123"));
        assert_eq!(m.imdb_rating.as_deref(), Some("7.9"));
        let bare: MetaItem = serde_json::from_value(
            serde_json::json!({"id": "tt2", "type": "movie", "name": "Y", "director": "Solo"}),
        )
        .unwrap();
        assert_eq!(bare.director, ["Solo"]);
        assert_eq!(bare.trailer_youtube_id(), None);
    }
}
