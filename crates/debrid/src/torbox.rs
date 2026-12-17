//! TorBox (<https://torbox.app>), API v1.
//!
//! TorBox has a real cache check (`/torrents/checkcached`). Resolving adds the
//! torrent (`createtorrent`), waits for it in `mylist`, then asks
//! `requestdl` for a link to the chosen file.

use async_trait::async_trait;
use reqwest::{Client, Method, RequestBuilder, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::http::{Poll, poll, send, trim_base};
use crate::{
    AccountInfo, AddedTorrent, Availability, CandidateFile, CloudFile, CloudItem, DebridError,
    DebridProvider, InfoHash, ProviderKind, ResolveOptions, ResolvedLink, TorrentRef,
    default_client, pick_file,
};

pub const DEFAULT_BASE: &str = "https://api.torbox.app/v1/api";
/// Hashes per `checkcached` request.
const CHECK_BATCH: usize = 100;

pub struct TorBox {
    http: Client,
    base: String,
    key: String,
}

impl TorBox {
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
    ) -> Result<Option<T>, DebridError> {
        let req = self
            .http
            .request(method, format!("{}{}", self.base, path))
            .bearer_auth(&self.key);
        let raw = send(build(req)).await?;
        let env: Envelope<T> = match raw.json() {
            Ok(env) => env,
            Err(_)
                if raw.status == StatusCode::UNAUTHORIZED
                    || raw.status == StatusCode::FORBIDDEN =>
            {
                return Err(DebridError::Unauthenticated);
            }
            Err(e) => return Err(e),
        };
        if env.success {
            Ok(env.data)
        } else {
            Err(map_error(
                env.error.as_deref(),
                env.detail.unwrap_or_default(),
            ))
        }
    }

    async fn create(&self, torrent: &TorrentRef) -> Result<Created, DebridError> {
        let form = reqwest::multipart::Form::new().text("magnet", torrent.magnet_uri());
        self.call(Method::POST, "/torrents/createtorrent", |r| {
            r.multipart(form)
        })
        .await?
        .ok_or_else(|| DebridError::Decode("createtorrent returned no data".into()))
    }

    async fn torrent(&self, id: u64) -> Result<MyTorrent, DebridError> {
        self.call(Method::GET, "/torrents/mylist", |r| {
            r.query(&[("id", id.to_string()), ("bypass_cache", "true".into())])
        })
        .await?
        .ok_or_else(|| DebridError::provider(Some("NOT_FOUND".into()), "torrent not in list"))
    }

    async fn request_link(&self, torrent_id: u64, file_id: u64) -> Result<String, DebridError> {
        self.call(Method::GET, "/torrents/requestdl", |r| {
            r.query(&[
                ("token", self.key.clone()),
                ("torrent_id", torrent_id.to_string()),
                ("file_id", file_id.to_string()),
                ("redirect", "false".into()),
            ])
        })
        .await?
        .ok_or_else(|| DebridError::Decode("requestdl returned no link".into()))
    }
}

#[async_trait]
impl DebridProvider for TorBox {
    fn kind(&self) -> ProviderKind {
        ProviderKind::TorBox
    }

    async fn account(&self) -> Result<AccountInfo, DebridError> {
        let u: Me = self
            .call(Method::GET, "/user/me", |r| r)
            .await?
            .ok_or_else(|| DebridError::Decode("user/me returned no data".into()))?;
        Ok(AccountInfo {
            username: u.email,
            premium: u.plan.unwrap_or(0) > 0,
            premium_until: None,
        })
    }

    async fn check_cached(&self, hashes: &[InfoHash]) -> Result<Vec<Availability>, DebridError> {
        let mut out = Vec::with_capacity(hashes.len());
        for chunk in hashes.chunks(CHECK_BATCH) {
            let joined = chunk
                .iter()
                .map(InfoHash::as_str)
                .collect::<Vec<_>>()
                .join(",");
            let cached: Vec<CachedItem> = self
                .call(Method::GET, "/torrents/checkcached", |r| {
                    r.query(&[
                        ("hash", joined.as_str()),
                        ("format", "list"),
                        ("list_files", "false"),
                    ])
                })
                .await?
                .unwrap_or_default();
            out.extend(chunk.iter().map(|h| {
                if cached
                    .iter()
                    .any(|c| c.hash.eq_ignore_ascii_case(h.as_str()))
                {
                    Availability::Cached
                } else {
                    Availability::NotCached
                }
            }));
        }
        Ok(out)
    }

    async fn add(&self, torrent: &TorrentRef) -> Result<AddedTorrent, DebridError> {
        let c = self.create(torrent).await?;
        let t = self.torrent(c.torrent_id).await?;
        Ok(AddedTorrent {
            id: c.torrent_id.to_string(),
            ready: t.download_present,
        })
    }

    async fn cloud_list(&self) -> Result<Vec<CloudItem>, DebridError> {
        let list: Vec<ListTorrent> = self
            .call(Method::GET, "/torrents/mylist", |r| {
                r.query(&[("bypass_cache", "true")])
            })
            .await?
            .unwrap_or_default();
        Ok(list
            .into_iter()
            .map(|t| CloudItem {
                id: t.id.to_string(),
                name: t.name,
                size: t.size,
                ready: t.download_present,
                progress: t.progress,
                files: t
                    .files
                    .into_iter()
                    .map(|f| CloudFile {
                        id: f.id.to_string(),
                        name: f.name,
                        size: f.size,
                    })
                    .collect(),
            })
            .collect())
    }

    async fn cloud_link(
        &self,
        item: &CloudItem,
        file: &CloudFile,
    ) -> Result<ResolvedLink, DebridError> {
        let bad = || DebridError::Decode("bad TorBox id".into());
        let url = self
            .request_link(
                item.id.parse().map_err(|_| bad())?,
                file.id.parse().map_err(|_| bad())?,
            )
            .await?;
        Ok(ResolvedLink {
            url,
            filename: Some(crate::file_name(&file.name)),
            size: Some(file.size),
        })
    }

    async fn resolve(
        &self,
        torrent: &TorrentRef,
        opts: &ResolveOptions,
    ) -> Result<ResolvedLink, DebridError> {
        let c = self.create(torrent).await?;
        let t = poll(opts, || async {
            let t = self.torrent(c.torrent_id).await?;
            if t.download_present && !t.files.is_empty() {
                Ok(Poll::Ready(t))
            } else {
                Ok(Poll::Pending {
                    progress: t.progress,
                })
            }
        })
        .await?;
        // TorBox file ids are its own numbering, not always torrent order:
        // pick_file trusts the file name and episode over the index.
        let candidates: Vec<CandidateFile> = t
            .files
            .iter()
            .map(|f| CandidateFile {
                torrent_index: u32::try_from(f.id).ok(),
                path: f.name.clone(),
                size: f.size,
            })
            .collect();
        let pos = pick_file(&candidates, torrent)?;
        let file = &t.files[pos];
        let url = self.request_link(t.id, file.id).await?;
        let filename = file
            .short_name
            .clone()
            .or_else(|| file.name.rsplit('/').next().map(str::to_owned));
        Ok(ResolvedLink {
            url,
            filename,
            size: Some(file.size),
        })
    }
}

fn map_error(code: Option<&str>, detail: String) -> DebridError {
    match code.unwrap_or_default() {
        "AUTH_ERROR" | "BAD_TOKEN" | "NO_AUTH" | "INVALID_TOKEN" => DebridError::Unauthenticated,
        "PLAN_RESTRICTED_FEATURE" | "PLAN_RESTRICTED" => DebridError::NotPremium,
        "DOWNLOAD_NOT_CACHED" => DebridError::NotCached,
        "ACTIVE_LIMIT" | "COOLDOWN_LIMIT" | "MONTHLY_LIMIT" => {
            DebridError::RateLimited { retry_after: None }
        }
        "" => DebridError::provider(None, detail),
        c => DebridError::provider(Some(c.to_owned()), detail),
    }
}

#[derive(Deserialize)]
struct Envelope<T> {
    success: bool,
    error: Option<String>,
    detail: Option<String>,
    data: Option<T>,
}

#[derive(Deserialize)]
struct Me {
    email: Option<String>,
    plan: Option<i64>,
}

#[derive(Deserialize)]
struct CachedItem {
    hash: String,
}

#[derive(Deserialize)]
struct Created {
    torrent_id: u64,
}

#[derive(Deserialize)]
struct MyTorrent {
    id: u64,
    #[serde(default)]
    download_present: bool,
    progress: Option<f32>,
    #[serde(default)]
    files: Vec<TbFile>,
}

#[derive(Deserialize)]
struct ListTorrent {
    id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    download_present: bool,
    progress: Option<f32>,
    #[serde(default)]
    files: Vec<TbFile>,
}

#[derive(Deserialize)]
struct TbFile {
    id: u64,
    name: String,
    short_name: Option<String>,
    size: u64,
}
