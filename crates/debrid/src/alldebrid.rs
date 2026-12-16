//! AllDebrid (<https://alldebrid.com>), API v4 / v4.1.
//!
//! AllDebrid removed its instant-availability endpoint, so
//! [`AllDebrid::check_cached`] only knows about magnets that are already
//! ready in the user's account; the rest are [`Availability::Unknown`].
//! Sign in with an API key, or with the PIN flow in [`PinAuth`].

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, Method, RequestBuilder};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::http::{Poll, poll, send, trim_base};
use crate::{
    AccountInfo, AddedTorrent, Availability, CandidateFile, CloudFile, CloudItem, DebridError,
    DebridProvider, InfoHash, ProviderKind, ResolveOptions, ResolvedLink, TorrentRef,
    default_client, pick_file,
};

pub const DEFAULT_BASE: &str = "https://api.alldebrid.com";
/// Sent as `agent`, which AllDebrid asks every client to identify itself with.
pub const DEFAULT_AGENT: &str = "mp-media-player";
/// `statusCode` of a magnet that is ready; above it are errors.
const STATUS_READY: i64 = 4;

/// The transport shared by [`AllDebrid`] and [`PinAuth`].
#[derive(Clone)]
struct Api {
    http: Client,
    base: String,
    agent: String,
}

impl Api {
    fn new(http: Client) -> Self {
        Self {
            http,
            base: DEFAULT_BASE.into(),
            agent: DEFAULT_AGENT.into(),
        }
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        key: Option<&str>,
        build: impl FnOnce(RequestBuilder) -> RequestBuilder,
    ) -> Result<T, DebridError> {
        let mut req = self
            .http
            .request(method, format!("{}{}", self.base, path))
            .query(&[("agent", self.agent.as_str())]);
        if let Some(key) = key {
            req = req.bearer_auth(key);
        }
        let raw = send(build(req)).await?;
        if raw.status == reqwest::StatusCode::UNAUTHORIZED && raw.body.is_empty() {
            return Err(DebridError::Unauthenticated);
        }
        let env: Envelope<T> = raw.json()?;
        match env {
            Envelope {
                status,
                data: Some(data),
                ..
            } if status == "success" => Ok(data),
            Envelope { error: Some(e), .. } => Err(map_error(&e.code, e.message)),
            _ => Err(DebridError::Decode(format!(
                "AllDebrid {path}: {}",
                raw.text()
            ))),
        }
    }
}

pub struct AllDebrid {
    api: Api,
    key: String,
}

impl AllDebrid {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self::with_client(default_client(), api_key)
    }

    pub fn with_client(http: Client, api_key: impl Into<String>) -> Self {
        Self {
            api: Api::new(http),
            key: api_key.into(),
        }
    }

    pub fn with_base_url(mut self, base: impl Into<String>) -> Self {
        self.api.base = trim_base(base);
        self
    }

    pub fn with_agent(mut self, agent: impl Into<String>) -> Self {
        self.api.agent = agent.into();
        self
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        build: impl FnOnce(RequestBuilder) -> RequestBuilder,
    ) -> Result<T, DebridError> {
        self.api.call(method, path, Some(&self.key), build).await
    }

    async fn upload(&self, torrent: &TorrentRef) -> Result<UploadedMagnet, DebridError> {
        let magnet = torrent.magnet_uri();
        let data: UploadData = self
            .call(Method::POST, "/v4/magnet/upload", |r| {
                r.form(&[("magnets[]", magnet)])
            })
            .await?;
        let m = data
            .magnets
            .into_iter()
            .next()
            .ok_or_else(|| DebridError::Decode("no magnet in upload".into()))?;
        if let Some(e) = m.error {
            return Err(map_error(&e.code, e.message));
        }
        Ok(m)
    }

    async fn status(&self, id: u64) -> Result<MagnetStatus, DebridError> {
        let data: StatusData = self
            .call(Method::POST, "/v4.1/magnet/status", |r| {
                r.form(&[("id", id.to_string())])
            })
            .await?;
        match data.magnets {
            OneOrMany::One(m) => Ok(m),
            OneOrMany::Many(v) => v.into_iter().find(|m| m.id == id).ok_or_else(|| {
                DebridError::provider(Some("MAGNET_INVALID_ID".into()), "magnet not found")
            }),
        }
    }

    async fn all_magnets(&self) -> Result<Vec<MagnetStatus>, DebridError> {
        let data: StatusData = self
            .call(Method::POST, "/v4.1/magnet/status", |r| r)
            .await?;
        Ok(match data.magnets {
            OneOrMany::One(m) => vec![m],
            OneOrMany::Many(v) => v,
        })
    }

    /// Flattened files of a ready magnet: (path, size, locked link).
    async fn files(&self, id: u64) -> Result<Vec<(CandidateFile, String)>, DebridError> {
        let data: FilesData = self
            .call(Method::POST, "/v4/magnet/files", |r| {
                r.form(&[("id[]", id.to_string())])
            })
            .await?;
        let entry = data
            .magnets
            .into_iter()
            .next()
            .ok_or(DebridError::NoPlayableFile)?;
        if let Some(e) = entry.error {
            return Err(map_error(&e.code, e.message));
        }
        let mut out = Vec::new();
        flatten(&entry.files, "", &mut out);
        // Torrent order is the order AllDebrid lists the leaves in.
        for (i, (f, _)) in out.iter_mut().enumerate() {
            f.torrent_index = Some(i as u32);
        }
        Ok(out)
    }

    async fn unlock(&self, link: &str) -> Result<ResolvedLink, DebridError> {
        let data: UnlockData = self
            .call(Method::GET, "/v4/link/unlock", |r| {
                r.query(&[("link", link)])
            })
            .await?;
        if let Some(url) = data.link.filter(|l| !l.is_empty()) {
            return Ok(ResolvedLink {
                url,
                filename: data.filename,
                size: data.filesize,
            });
        }
        // Some links are generated in the background.
        let delayed = data
            .delayed
            .ok_or_else(|| DebridError::Decode("unlock returned no link".into()))?;
        let opts = ResolveOptions {
            poll_interval: Duration::from_secs(1),
            max_wait: Duration::from_secs(30),
        };
        let url = poll(&opts, || async {
            let d: DelayedData = self
                .call(Method::GET, "/v4/link/delayed", |r| {
                    r.query(&[("id", delayed.to_string())])
                })
                .await?;
            match d.status {
                2 => Ok(Poll::Ready(d.link.unwrap_or_default())),
                3 | 4 => Err(DebridError::provider(
                    Some("DELAYED_FAILED".into()),
                    "link generation failed",
                )),
                _ => Ok(Poll::Pending { progress: None }),
            }
        })
        .await?;
        Ok(ResolvedLink {
            url,
            filename: data.filename,
            size: data.filesize,
        })
    }
}

#[async_trait]
impl DebridProvider for AllDebrid {
    fn kind(&self) -> ProviderKind {
        ProviderKind::AllDebrid
    }

    async fn cloud_list(&self) -> Result<Vec<CloudItem>, DebridError> {
        Ok(self
            .all_magnets()
            .await?
            .into_iter()
            .map(|m| {
                let size = m.size.unwrap_or(0);
                CloudItem {
                    id: m.id.to_string(),
                    name: m.filename.or(m.hash).unwrap_or_else(|| m.id.to_string()),
                    size,
                    // statusCode 4: ready.
                    ready: m.status_code == 4,
                    progress: (size > 0).then(|| m.downloaded.unwrap_or(0) as f32 / size as f32),
                    files: Vec::new(),
                }
            })
            .collect())
    }

    async fn cloud_files(&self, item: &CloudItem) -> Result<Vec<CloudFile>, DebridError> {
        let id = item
            .id
            .parse()
            .map_err(|_| DebridError::Decode("bad AllDebrid id".into()))?;
        Ok(self
            .files(id)
            .await?
            .into_iter()
            .map(|(f, link)| CloudFile {
                id: link,
                name: f.path,
                size: f.size,
            })
            .collect())
    }

    async fn cloud_link(
        &self,
        _item: &CloudItem,
        file: &CloudFile,
    ) -> Result<ResolvedLink, DebridError> {
        self.unlock(&file.id).await
    }

    async fn account(&self) -> Result<AccountInfo, DebridError> {
        let data: UserData = self.call(Method::GET, "/v4/user", |r| r).await?;
        let u = data.user;
        Ok(AccountInfo {
            username: u.username,
            premium: u.is_premium,
            premium_until: u.premium_until.filter(|&t| t > 0),
        })
    }

    async fn check_cached(&self, hashes: &[InfoHash]) -> Result<Vec<Availability>, DebridError> {
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let mine = self.all_magnets().await?;
        Ok(hashes
            .iter()
            .map(|h| {
                let ready = mine.iter().any(|m| {
                    m.hash
                        .as_deref()
                        .is_some_and(|mh| mh.eq_ignore_ascii_case(h.as_str()))
                        && m.status_code == STATUS_READY
                });
                if ready {
                    Availability::Cached
                } else {
                    Availability::Unknown
                }
            })
            .collect())
    }

    async fn add(&self, torrent: &TorrentRef) -> Result<AddedTorrent, DebridError> {
        let m = self.upload(torrent).await?;
        Ok(AddedTorrent {
            id: m.id.to_string(),
            ready: m.ready,
        })
    }

    async fn resolve(
        &self,
        torrent: &TorrentRef,
        opts: &ResolveOptions,
    ) -> Result<ResolvedLink, DebridError> {
        // Uploading a magnet that is already in the account returns the same id.
        let m = self.upload(torrent).await?;
        if !m.ready {
            poll(opts, || async {
                let s = self.status(m.id).await?;
                match s.status_code {
                    STATUS_READY => Ok(Poll::Ready(())),
                    c if c > STATUS_READY => Err(DebridError::provider(
                        Some(format!("MAGNET_STATUS_{c}")),
                        s.status.unwrap_or_else(|| "magnet failed".into()),
                    )),
                    _ => {
                        let progress = match (s.downloaded, s.size) {
                            (Some(d), Some(t)) if t > 0 => Some(d as f32 / t as f32),
                            _ => None,
                        };
                        Ok(Poll::Pending { progress })
                    }
                }
            })
            .await?;
        }
        let files = self.files(m.id).await?;
        let candidates: Vec<CandidateFile> = files.iter().map(|(f, _)| f.clone()).collect();
        let pos = pick_file(&candidates, torrent)?;
        self.unlock(&files[pos].1).await
    }
}

fn flatten(nodes: &[FileNode], prefix: &str, out: &mut Vec<(CandidateFile, String)>) {
    for n in nodes {
        let path = if prefix.is_empty() {
            n.n.clone()
        } else {
            format!("{prefix}/{}", n.n)
        };
        if let Some(children) = &n.e {
            flatten(children, &path, out);
        } else if let Some(link) = &n.l {
            out.push((
                CandidateFile {
                    torrent_index: None,
                    path,
                    size: n.s.unwrap_or(0),
                },
                link.clone(),
            ));
        }
    }
}

fn map_error(code: &str, message: String) -> DebridError {
    match code {
        "AUTH_MISSING_APIKEY"
        | "AUTH_BAD_APIKEY"
        | "AUTH_BLOCKED"
        | "AUTH_USER_BANNED"
        | "AUTH_MISSING_AGENT"
        | "AUTH_BAD_AGENT" => DebridError::Unauthenticated,
        "MUST_BE_PREMIUM" | "FREE_TRIAL_LIMIT_REACHED" => DebridError::NotPremium,
        "MAGNET_MUST_BE_PREMIUM" => DebridError::NotPremium,
        "PIN_EXPIRED" | "PIN_INVALID" => DebridError::AuthorizationExpired,
        "MAGNET_FILE_UPLOAD_FAILED" | "MAGNET_INVALID_URI" | "MAGNET_NO_URI" => {
            DebridError::provider(Some(code.to_owned()), message)
        }
        c if c.starts_with("LINK_HOST_") || c == "LINK_DOWN" => DebridError::Blocked(message),
        c if c.contains("TOO_MANY") || c.contains("FLOOD") => {
            DebridError::RateLimited { retry_after: None }
        }
        _ => DebridError::provider(Some(code.to_owned()), message),
    }
}

/// AllDebrid PIN sign-in: show `user_url` (or `pin` at
/// <https://alldebrid.com/pin>) and wait until the user approves; the result
/// is a regular API key.
pub struct PinAuth {
    api: Api,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Pin {
    pub pin: String,
    pub check: String,
    /// Opens the approval page with the PIN filled in.
    pub user_url: String,
    pub base_url: Option<String>,
    pub expires_in: u64,
}

impl Default for PinAuth {
    fn default() -> Self {
        Self::new()
    }
}

impl PinAuth {
    pub fn new() -> Self {
        Self::with_client(default_client())
    }

    pub fn with_client(http: Client) -> Self {
        Self {
            api: Api::new(http),
        }
    }

    pub fn with_base_url(mut self, base: impl Into<String>) -> Self {
        self.api.base = trim_base(base);
        self
    }

    pub async fn start(&self) -> Result<Pin, DebridError> {
        self.api
            .call(Method::GET, "/v4.1/pin/get", None, |r| r)
            .await
    }

    /// One check; the API key once approved, else
    /// [`DebridError::AuthorizationPending`].
    pub async fn poll(&self, pin: &Pin) -> Result<String, DebridError> {
        let data: PinCheck = self
            .api
            .call(Method::POST, "/v4/pin/check", None, |r| {
                r.form(&[("pin", pin.pin.as_str()), ("check", pin.check.as_str())])
            })
            .await?;
        match data.apikey {
            Some(k) if data.activated && !k.is_empty() => Ok(k),
            _ => Err(DebridError::AuthorizationPending),
        }
    }

    pub async fn wait(&self, pin: &Pin) -> Result<String, DebridError> {
        let opts = ResolveOptions {
            poll_interval: Duration::from_secs(5),
            max_wait: Duration::from_secs(pin.expires_in),
        };
        poll(&opts, || async {
            match self.poll(pin).await {
                Ok(k) => Ok(Poll::Ready(k)),
                Err(DebridError::AuthorizationPending) => Ok(Poll::Pending { progress: None }),
                Err(e) => Err(e),
            }
        })
        .await
        .map_err(|e| match e {
            DebridError::NotReady { .. } => DebridError::AuthorizationExpired,
            e => e,
        })
    }
}

#[derive(Deserialize)]
struct Envelope<T> {
    status: String,
    data: Option<T>,
    error: Option<ApiError>,
}

#[derive(Deserialize)]
struct ApiError {
    code: String,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany<T> {
    Many(Vec<T>),
    One(T),
}

#[derive(Deserialize)]
struct UserData {
    user: User,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct User {
    username: Option<String>,
    #[serde(default)]
    is_premium: bool,
    premium_until: Option<u64>,
}

#[derive(Deserialize)]
struct UploadData {
    magnets: Vec<UploadedMagnet>,
}

#[derive(Deserialize)]
struct UploadedMagnet {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    ready: bool,
    error: Option<ApiError>,
}

#[derive(Deserialize)]
struct StatusData {
    magnets: OneOrMany<MagnetStatus>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MagnetStatus {
    id: u64,
    hash: Option<String>,
    status: Option<String>,
    status_code: i64,
    downloaded: Option<u64>,
    size: Option<u64>,
    filename: Option<String>,
}

#[derive(Deserialize)]
struct FilesData {
    magnets: Vec<FilesEntry>,
}

#[derive(Deserialize)]
struct FilesEntry {
    #[serde(default)]
    files: Vec<FileNode>,
    error: Option<ApiError>,
}

/// AllDebrid's compact file tree: `n` name, `s` size, `l` link, `e` children.
#[derive(Deserialize)]
struct FileNode {
    n: String,
    s: Option<u64>,
    l: Option<String>,
    e: Option<Vec<FileNode>>,
}

#[derive(Deserialize)]
struct UnlockData {
    link: Option<String>,
    filename: Option<String>,
    filesize: Option<u64>,
    delayed: Option<u64>,
}

#[derive(Deserialize)]
struct DelayedData {
    status: i64,
    link: Option<String>,
}

#[derive(Deserialize)]
struct PinCheck {
    #[serde(default)]
    activated: bool,
    apikey: Option<String>,
}
