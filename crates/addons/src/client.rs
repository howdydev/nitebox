//! Minimal async client for Stremio-compatible add-ons.

use crate::models::*;
use serde::de::DeserializeOwned;
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum AddonError {
    #[error("invalid add-on url: {0}")]
    InvalidUrl(String),
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("invalid response body: {0}")]
    Decode(#[from] serde_json::Error),
}

/// A client bound to one add-on, addressed by its manifest URL.
#[derive(Debug, Clone)]
pub struct AddonClient {
    http: reqwest::Client,
    /// Base URL with a trailing slash, e.g. `https://example.org/`.
    base: Url,
}

impl AddonClient {
    pub fn new(manifest_url: &str) -> Result<Self, AddonError> {
        Self::with_http(reqwest::Client::new(), manifest_url)
    }

    pub fn with_http(http: reqwest::Client, manifest_url: &str) -> Result<Self, AddonError> {
        Ok(Self {
            http,
            base: base_url(manifest_url)?,
        })
    }

    pub fn base(&self) -> &Url {
        &self.base
    }

    pub async fn manifest(&self) -> Result<Manifest, AddonError> {
        self.get("manifest.json").await
    }

    pub async fn catalog(&self, type_: &str, id: &str) -> Result<CatalogResponse, AddonError> {
        self.get(&resource_path("catalog", type_, id, None)).await
    }

    pub async fn catalog_with_extra(
        &self,
        type_: &str,
        id: &str,
        extra: &[(&str, &str)],
    ) -> Result<CatalogResponse, AddonError> {
        self.get(&resource_path("catalog", type_, id, Some(extra)))
            .await
    }

    pub async fn meta(&self, type_: &str, id: &str) -> Result<MetaResponse, AddonError> {
        self.get(&resource_path("meta", type_, id, None)).await
    }

    pub async fn streams(&self, type_: &str, id: &str) -> Result<StreamResponse, AddonError> {
        self.get(&resource_path("stream", type_, id, None)).await
    }

    pub async fn subtitles(&self, type_: &str, id: &str) -> Result<SubtitlesResponse, AddonError> {
        self.get(&resource_path("subtitles", type_, id, None)).await
    }

    /// Absolute URL of a path relative to the add-on base.
    pub fn url_for(&self, path: &str) -> Result<Url, AddonError> {
        self.base
            .join(path)
            .map_err(|e| AddonError::InvalidUrl(e.to_string()))
    }

    /// Fetch a path relative to the add-on base and return the raw body.
    /// The response cache uses this to read `cacheMaxAge` before decoding.
    pub async fn get_bytes(&self, path: &str) -> Result<Vec<u8>, AddonError> {
        let url = self.url_for(path)?;
        tracing::debug!(%url, "add-on request");
        Ok(self
            .http
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?
            .to_vec())
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, AddonError> {
        Ok(serde_json::from_slice(&self.get_bytes(path).await?)?)
    }
}

/// Turn `https://host/path/manifest.json` into `https://host/path/`.
pub fn base_url(manifest_url: &str) -> Result<Url, AddonError> {
    let trimmed = manifest_url.trim();
    let base = trimmed.strip_suffix("manifest.json").unwrap_or(trimmed);
    let base = if base.ends_with('/') {
        base.to_owned()
    } else {
        format!("{base}/")
    };
    let url = Url::parse(&base).map_err(|e| AddonError::InvalidUrl(e.to_string()))?;
    match url.scheme() {
        "http" | "https" => Ok(url),
        s => Err(AddonError::InvalidUrl(format!("unsupported scheme {s}"))),
    }
}

/// Build `{resource}/{type}/{id}[/{k=v&..}].json` with each segment percent-encoded.
pub fn resource_path(
    resource: &str,
    type_: &str,
    id: &str,
    extra: Option<&[(&str, &str)]>,
) -> String {
    let mut path = format!("{resource}/{}/{}", enc(type_), enc(id));
    if let Some(extra) = extra.filter(|e| !e.is_empty()) {
        let joined: Vec<String> = extra
            .iter()
            .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
            .collect();
        path.push('/');
        path.push_str(&joined.join("&"));
    }
    path.push_str(".json");
    path
}

fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b':' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_strips_manifest() {
        assert_eq!(
            base_url("https://a.example/x/manifest.json")
                .unwrap()
                .as_str(),
            "https://a.example/x/"
        );
        assert_eq!(
            base_url("https://a.example/x").unwrap().as_str(),
            "https://a.example/x/"
        );
        assert!(base_url("ftp://a.example/manifest.json").is_err());
    }

    #[test]
    fn resource_paths() {
        assert_eq!(
            resource_path("catalog", "movie", "top", None),
            "catalog/movie/top.json"
        );
        assert_eq!(
            resource_path(
                "catalog",
                "movie",
                "top",
                Some(&[("search", "big buck"), ("skip", "20")])
            ),
            "catalog/movie/top/search=big%20buck&skip=20.json"
        );
        assert_eq!(
            resource_path("stream", "series", "tt1:1:2", None),
            "stream/series/tt1:1:2.json"
        );
    }
}
