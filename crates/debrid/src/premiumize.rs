//! Premiumize (<https://www.premiumize.me>).
//!
//! Premiumize still has a real cache check (`/cache/check`), and resolves a
//! cached magnet in one call (`/transfer/directdl`), so it does not need to
//! wait on a download.

use async_trait::async_trait;
use reqwest::{Client, Method, RequestBuilder, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::http::{send, trim_base};
use crate::{
    AccountInfo, AddedTorrent, Availability, CandidateFile, CloudFile, CloudItem, DebridError,
    DebridProvider, InfoHash, ProviderKind, ResolveOptions, ResolvedLink, TorrentRef,
    default_client, pick_file,
};

pub const DEFAULT_BASE: &str = "https://www.premiumize.me/api";
/// Hashes per `/cache/check` request, to keep the URL short.
const CHECK_BATCH: usize = 100;

pub struct Premiumize {
    http: Client,
    base: String,
    key: String,
}

impl Premiumize {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self::with_client(default_client(), api_key)
    }

    pub fn with_client(http: Client, api_key: impl Into<String>) -> Self {
        Self {
            http,
            base: DEFAULT_BASE.into(),
            key: api_key.into(),
        }
    }

    pub fn with_base_url(mut self, base: impl Into<String>) -> Self {
        self.base = trim_base(base);
        self
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        build: impl FnOnce(RequestBuilder) -> RequestBuilder,
    ) -> Result<T, DebridError> {
        let req = self
            .http
            .request(method, format!("{}{}", self.base, path))
            .query(&[("apikey", self.key.as_str())]);
        let raw = send(build(req)).await?;
        if raw.status == StatusCode::UNAUTHORIZED {
            return Err(DebridError::Unauthenticated);
        }
        let status: StatusOnly = raw.json()?;
        if status.status != "success" {
            return Err(map_error(status.message.unwrap_or_default()));
        }
        raw.json()
    }
}

#[async_trait]
impl DebridProvider for Premiumize {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Premiumize
    }

    /// Every file in the cloud, one item each (Premiumize keeps folders,
    /// not torrents).
    async fn cloud_list(&self) -> Result<Vec<CloudItem>, DebridError> {
        let all: ListAll = self.call(Method::GET, "/item/listall", |r| r).await?;
        Ok(all
            .files
            .into_iter()
            .map(|f| {
                let path = f.path.unwrap_or_else(|| f.name.clone());
                CloudItem {
                    id: f.id.clone(),
                    name: f.name,
                    size: f.size.unwrap_or(0),
                    ready: true,
                    progress: None,
                    files: vec![CloudFile {
                        id: f.id,
                        name: path,
                        size: f.size.unwrap_or(0),
                    }],
                }
            })
            .collect())
    }

    async fn cloud_link(
        &self,
        _item: &CloudItem,
        file: &CloudFile,
    ) -> Result<ResolvedLink, DebridError> {
        let d: ItemDetails = self
            .call(Method::GET, "/item/details", |r| {
                r.query(&[("id", file.id.as_str())])
            })
            .await?;
        let url = d
            .link
            .filter(|l| !l.is_empty())
            .ok_or_else(|| DebridError::Decode("item/details returned no link".into()))?;
        Ok(ResolvedLink {
            url,
            filename: d.name,
            size: d.size.or(Some(file.size)),
        })
    }

    async fn account(&self) -> Result<AccountInfo, DebridError> {
        let a: AccountResponse = self.call(Method::GET, "/account/info", |r| r).await?;
        let until = a.premium_until.filter(|&t| t > 0);
        Ok(AccountInfo {
            username: a.customer_id.map(|c| match c {
                serde_json::Value::String(s) => s,
                other => other.to_string(),
            }),
            premium: until.is_some(),
            premium_until: until,
        })
    }

    async fn check_cached(&self, hashes: &[InfoHash]) -> Result<Vec<Availability>, DebridError> {
        let mut out = Vec::with_capacity(hashes.len());
        for chunk in hashes.chunks(CHECK_BATCH) {
            let items: Vec<(&str, &str)> = chunk.iter().map(|h| ("items[]", h.as_str())).collect();
            let r: CacheCheck = self
                .call(Method::GET, "/cache/check", |r| r.query(&items))
                .await?;
            if r.response.len() != chunk.len() {
                return Err(DebridError::Decode(format!(
                    "cache/check answered {} of {} items",
                    r.response.len(),
                    chunk.len()
                )));
            }
            out.extend(r.response.into_iter().map(|c| {
                if c {
                    Availability::Cached
                } else {
                    Availability::NotCached
                }
            }));
        }
        Ok(out)
    }

    async fn add(&self, torrent: &TorrentRef) -> Result<AddedTorrent, DebridError> {
        let magnet = torrent.magnet_uri();
        let t: TransferCreate = self
            .call(Method::POST, "/transfer/create", |r| {
                r.form(&[("src", magnet)])
            })
            .await?;
        // A cached item is finished straight away and shows up as a file.
        Ok(AddedTorrent {
            id: t.id,
            ready: t.kind.as_deref() == Some("file"),
        })
    }

    async fn resolve(
        &self,
        torrent: &TorrentRef,
        _opts: &ResolveOptions,
    ) -> Result<ResolvedLink, DebridError> {
        let magnet = torrent.magnet_uri();
        let d: DirectDl = self
            .call(Method::POST, "/transfer/directdl", |r| {
                r.form(&[("src", magnet)])
            })
            .await
            .map_err(|e| match e {
                // directdl fails this way when the item is not in the cache.
                DebridError::Provider { .. } => DebridError::NotCached,
                e => e,
            })?;
        if d.content.is_empty() {
            return Err(DebridError::NotCached);
        }
        // Premiumize lists files in torrent order.
        let candidates: Vec<CandidateFile> = d
            .content
            .iter()
            .enumerate()
            .map(|(i, c)| CandidateFile {
                torrent_index: Some(i as u32),
                path: c.path.clone(),
                size: c.size,
            })
            .collect();
        let pos = pick_file(&candidates, torrent)?;
        let file = &d.content[pos];
        let filename = file.path.rsplit('/').next().map(str::to_owned);
        Ok(ResolvedLink {
            url: file.link.clone(),
            filename,
            size: Some(file.size),
        })
    }
}

fn map_error(message: String) -> DebridError {
    let lower = message.to_ascii_lowercase();
    if lower.contains("not logged in") || lower.contains("auth") || lower.contains("api key") {
        DebridError::Unauthenticated
    } else if lower.contains("premium") {
        DebridError::NotPremium
    } else if lower.contains("too many") || lower.contains("limit") {
        DebridError::RateLimited { retry_after: None }
    } else {
        DebridError::provider(None, message)
    }
}

#[derive(Deserialize)]
struct StatusOnly {
    status: String,
    message: Option<String>,
}

#[derive(Deserialize)]
struct AccountResponse {
    customer_id: Option<serde_json::Value>,
    premium_until: Option<u64>,
}

#[derive(Deserialize)]
struct CacheCheck {
    response: Vec<bool>,
}

#[derive(Deserialize)]
struct TransferCreate {
    id: String,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct DirectDl {
    #[serde(default)]
    content: Vec<DirectDlFile>,
}

#[derive(Deserialize)]
struct DirectDlFile {
    path: String,
    size: u64,
    link: String,
}

#[derive(Deserialize)]
struct ListAll {
    #[serde(default)]
    files: Vec<ListFile>,
}

#[derive(Deserialize)]
struct ListFile {
    id: String,
    name: String,
    size: Option<u64>,
    path: Option<String>,
}

#[derive(Deserialize)]
struct ItemDetails {
    name: Option<String>,
    size: Option<u64>,
    link: Option<String>,
}
