//! Real-Debrid (<https://real-debrid.com>), REST API 1.0.
//!
//! Real-Debrid switched off its `instantAvailability` endpoint in November
//! 2024, so [`RealDebrid::check_cached`] can only report torrents that are
//! already downloaded in the user's own account; everything else is
//! [`Availability::Unknown`] until it is added.
//!
//! Two ways to sign in:
//! * a private API token from <https://real-debrid.com/apitoken>
//!   ([`Credentials::ApiToken`]), or
//! * the OAuth device-code flow ([`DeviceAuth`]) using Real-Debrid's client id
//!   for open-source apps, which gives a refreshable [`OAuthToken`].

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use reqwest::{Client, Method, RequestBuilder, StatusCode};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::http::{Poll, Raw, poll, send, trim_base};
use crate::{
    AccountInfo, AddedTorrent, Availability, CandidateFile, CloudFile, CloudItem, DebridError,
    DebridProvider, InfoHash, ProviderKind, ResolveOptions, ResolvedLink, TorrentRef,
    default_client, pick_file,
};

pub const DEFAULT_API_BASE: &str = "https://api.real-debrid.com/rest/1.0";
pub const DEFAULT_OAUTH_BASE: &str = "https://api.real-debrid.com/oauth/v2";
/// Real-Debrid's public client id for open-source apps.
pub const OPEN_SOURCE_CLIENT_ID: &str = "X245A4XAIBGVM";
const DEVICE_GRANT: &str = "http://oauth.net/grant_type/device/1.0";
/// Refresh this many seconds before the access token expires.
const REFRESH_MARGIN_SECS: u64 = 60;

/// How the user is signed in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Credentials {
    ApiToken(String),
    OAuth(OAuthToken),
}

/// Tokens from the device-code flow. Persist the whole struct: the client id
/// and secret are issued per user and are needed to refresh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthToken {
    pub client_id: String,
    pub client_secret: String,
    pub access_token: String,
    pub refresh_token: String,
    /// Unix seconds.
    pub expires_at: u64,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct RealDebrid {
    http: Client,
    base: String,
    oauth_base: String,
    creds: Mutex<Credentials>,
}

impl RealDebrid {
    pub fn new(creds: Credentials) -> Self {
        Self::with_client(default_client(), creds)
    }

    pub fn with_client(http: Client, creds: Credentials) -> Self {
        Self {
            http,
            base: DEFAULT_API_BASE.into(),
            oauth_base: DEFAULT_OAUTH_BASE.into(),
            creds: Mutex::new(creds),
        }
    }

    /// Point at another server (tests, proxies).
    pub fn with_base_urls(mut self, api: impl Into<String>, oauth: impl Into<String>) -> Self {
        self.base = trim_base(api);
        self.oauth_base = trim_base(oauth);
        self
    }

    /// Current credentials, including any refreshed OAuth token, so the app
    /// can persist them.
    pub async fn credentials(&self) -> Credentials {
        self.creds.lock().await.clone()
    }

    async fn bearer(&self) -> Result<String, DebridError> {
        let mut creds = self.creds.lock().await;
        match &*creds {
            Credentials::ApiToken(t) => Ok(t.clone()),
            Credentials::OAuth(tok) if tok.expires_at > now_secs() + REFRESH_MARGIN_SECS => {
                Ok(tok.access_token.clone())
            }
            Credentials::OAuth(tok) => {
                tracing::debug!("refreshing Real-Debrid access token");
                let fresh = DeviceAuth::with_client(self.http.clone(), &tok.client_id)
                    .with_base_url(&self.oauth_base)
                    .refresh(tok)
                    .await?;
                let access = fresh.access_token.clone();
                *creds = Credentials::OAuth(fresh);
                Ok(access)
            }
        }
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        build: impl FnOnce(RequestBuilder) -> RequestBuilder,
    ) -> Result<Raw, DebridError> {
        let token = self.bearer().await?;
        let req = self
            .http
            .request(method, format!("{}{}", self.base, path))
            .bearer_auth(token);
        let raw = send(build(req)).await?;
        if raw.status.is_success() {
            Ok(raw)
        } else {
            Err(map_error(&raw))
        }
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, DebridError> {
        self.call(Method::GET, path, |r| r).await?.json()
    }

    /// The user's most recent torrents (one page).
    async fn list_torrents(&self) -> Result<Vec<TorrentListItem>, DebridError> {
        let raw = self
            .call(Method::GET, "/torrents", |r| r.query(&[("limit", "100")]))
            .await?;
        // 204 No Content when the list is empty.
        if raw.status == StatusCode::NO_CONTENT || raw.body.is_empty() {
            return Ok(Vec::new());
        }
        raw.json()
    }

    async fn info(&self, id: &str) -> Result<TorrentInfo, DebridError> {
        self.get(&format!("/torrents/info/{id}")).await
    }

    async fn add_magnet(&self, torrent: &TorrentRef) -> Result<String, DebridError> {
        let magnet = torrent.magnet_uri();
        let raw = self
            .call(Method::POST, "/torrents/addMagnet", |r| {
                r.form(&[("magnet", magnet)])
            })
            .await?;
        Ok(raw.json::<AddMagnetResponse>()?.id)
    }

    async fn select_files(&self, id: &str, file_ids: &str) -> Result<(), DebridError> {
        self.call(Method::POST, &format!("/torrents/selectFiles/{id}"), |r| {
            r.form(&[("files", file_ids)])
        })
        .await
        .map(|_| ())
    }

    async fn unrestrict(&self, link: &str) -> Result<ResolvedLink, DebridError> {
        let raw = self
            .call(Method::POST, "/unrestrict/link", |r| {
                r.form(&[("link", link)])
            })
            .await?;
        let u: UnrestrictResponse = raw.json()?;
        Ok(ResolvedLink {
            url: u.download,
            filename: u.filename,
            size: u.filesize,
        })
    }

    /// Wait until the torrent's file list is known.
    async fn wait_for_files(
        &self,
        id: &str,
        opts: &ResolveOptions,
    ) -> Result<TorrentInfo, DebridError> {
        poll(opts, || async {
            let info = self.info(id).await?;
            check_status(&info)?;
            if info.status == "magnet_conversion" || info.files.is_empty() {
                Ok(Poll::Pending { progress: None })
            } else {
                Ok(Poll::Ready(info))
            }
        })
        .await
    }

    async fn wait_for_download(
        &self,
        id: &str,
        opts: &ResolveOptions,
    ) -> Result<TorrentInfo, DebridError> {
        poll(opts, || async {
            let info = self.info(id).await?;
            check_status(&info)?;
            if info.status == "downloaded" {
                Ok(Poll::Ready(info))
            } else {
                Ok(Poll::Pending {
                    progress: info.progress.map(|p| p / 100.0),
                })
            }
        })
        .await
    }

    /// Link for the chosen file of a downloaded torrent, if that file is
    /// among the selected ones. Real-Debrid lists one link per selected file,
    /// in file-id order.
    fn link_for(info: &TorrentInfo, file_id: u32) -> Option<&str> {
        let mut selected: Vec<u32> = info
            .files
            .iter()
            .filter(|f| f.selected == 1)
            .map(|f| f.id)
            .collect();
        selected.sort_unstable();
        let pos = selected.iter().position(|&id| id == file_id)?;
        info.links.get(pos).map(String::as_str)
    }

    fn candidates(info: &TorrentInfo) -> Vec<CandidateFile> {
        info.files
            .iter()
            .map(|f| CandidateFile {
                torrent_index: f.id.checked_sub(1),
                path: f.path.trim_start_matches('/').to_owned(),
                size: f.bytes,
            })
            .collect()
    }

    async fn link_from_downloaded(
        &self,
        info: &TorrentInfo,
        torrent: &TorrentRef,
    ) -> Result<Option<ResolvedLink>, DebridError> {
        let files = Self::candidates(info);
        let pos = pick_file(&files, torrent)?;
        match Self::link_for(info, info.files[pos].id) {
            Some(link) => self.unrestrict(link).await.map(Some),
            None => Ok(None),
        }
    }
}

#[async_trait]
impl DebridProvider for RealDebrid {
    fn kind(&self) -> ProviderKind {
        ProviderKind::RealDebrid
    }

    async fn cloud_list(&self) -> Result<Vec<CloudItem>, DebridError> {
        Ok(self
            .list_torrents()
            .await?
            .into_iter()
            .map(|t| CloudItem {
                ready: t.status == "downloaded",
                progress: t.progress.map(|p| p / 100.0),
                id: t.id,
                name: t.filename,
                size: t.bytes,
                files: Vec::new(),
            })
            .collect())
    }

    /// Selected files that have a hoster link.
    async fn cloud_files(&self, item: &CloudItem) -> Result<Vec<CloudFile>, DebridError> {
        let info = self.info(&item.id).await?;
        Ok(info
            .files
            .iter()
            .filter(|f| f.selected == 1)
            .filter_map(|f| {
                Some(CloudFile {
                    id: Self::link_for(&info, f.id)?.to_owned(),
                    name: f.path.trim_start_matches('/').to_owned(),
                    size: f.bytes,
                })
            })
            .collect())
    }

    async fn cloud_link(
        &self,
        _item: &CloudItem,
        file: &CloudFile,
    ) -> Result<ResolvedLink, DebridError> {
        self.unrestrict(&file.id).await
    }

    async fn account(&self) -> Result<AccountInfo, DebridError> {
        let u: UserResponse = self.get("/user").await?;
        let premium = u.kind.as_deref() == Some("premium");
        Ok(AccountInfo {
            username: u.username,
            premium,
            premium_until: premium.then(|| now_secs() + u.premium.unwrap_or(0)),
        })
    }

    async fn check_cached(&self, hashes: &[InfoHash]) -> Result<Vec<Availability>, DebridError> {
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let mine = self.list_torrents().await?;
        Ok(hashes
            .iter()
            .map(|h| {
                let done = mine
                    .iter()
                    .any(|t| t.hash.eq_ignore_ascii_case(h.as_str()) && t.status == "downloaded");
                if done {
                    Availability::Cached
                } else {
                    Availability::Unknown
                }
            })
            .collect())
    }

    async fn add(&self, torrent: &TorrentRef) -> Result<AddedTorrent, DebridError> {
        let id = self.add_magnet(torrent).await?;
        let info = self.info(&id).await?;
        check_status(&info)?;
        Ok(AddedTorrent {
            ready: info.status == "downloaded",
            id,
        })
    }

    async fn resolve(
        &self,
        torrent: &TorrentRef,
        opts: &ResolveOptions,
    ) -> Result<ResolvedLink, DebridError> {
        // Reuse a finished torrent from the account when it has our file.
        let existing = self.list_torrents().await?;
        for item in existing.iter().filter(|t| {
            t.hash.eq_ignore_ascii_case(torrent.info_hash.as_str()) && t.status == "downloaded"
        }) {
            let info = self.info(&item.id).await?;
            if let Some(link) = self.link_from_downloaded(&info, torrent).await? {
                return Ok(link);
            }
        }

        let id = self.add_magnet(torrent).await?;
        let info = self.wait_for_files(&id, opts).await?;
        let files = Self::candidates(&info);
        let pos = pick_file(&files, torrent)?;
        let file_id = info.files[pos].id;
        if info.status == "waiting_files_selection" {
            self.select_files(&id, &file_id.to_string()).await?;
        }
        let info = self.wait_for_download(&id, opts).await?;
        let link = Self::link_for(&info, file_id).ok_or(DebridError::NoPlayableFile)?;
        self.unrestrict(link).await
    }
}

fn check_status(info: &TorrentInfo) -> Result<(), DebridError> {
    match info.status.as_str() {
        "magnet_error" | "error" | "dead" => Err(DebridError::provider(
            Some(info.status.clone()),
            "torrent failed",
        )),
        "virus" => Err(DebridError::Blocked("virus".into())),
        _ => Ok(()),
    }
}

fn map_error(raw: &Raw) -> DebridError {
    let err: Option<RdError> = serde_json::from_slice(&raw.body).ok();
    let code = err.as_ref().and_then(|e| e.error_code);
    let message = err
        .as_ref()
        .and_then(|e| e.error.clone())
        .unwrap_or_else(|| raw.text());
    match (raw.status, code) {
        (_, Some(8 | 14 | 15)) | (StatusCode::UNAUTHORIZED, _) => DebridError::Unauthenticated,
        (_, Some(9 | 20)) => DebridError::NotPremium,
        (_, Some(34)) => DebridError::RateLimited { retry_after: None },
        (_, Some(35)) => DebridError::Blocked(message),
        (_, Some(36)) => DebridError::Blocked(message),
        (StatusCode::FORBIDDEN, None) => DebridError::NotPremium,
        _ => DebridError::provider(code.map(|c| c.to_string()), message),
    }
}

/// Real-Debrid OAuth device-code sign-in.
///
/// ```no_run
/// # async fn demo() -> Result<(), mp_debrid::DebridError> {
/// use mp_debrid::realdebrid::{Credentials, DeviceAuth, RealDebrid};
/// let auth = DeviceAuth::new();
/// let code = auth.start().await?;
/// println!("Go to {} and enter {}", code.verification_url, code.user_code);
/// let token = auth.wait(&code).await?;
/// let rd = RealDebrid::new(Credentials::OAuth(token));
/// # let _ = rd; Ok(()) }
/// ```
pub struct DeviceAuth {
    http: Client,
    base: String,
    client_id: String,
}

/// What to show the user while they approve the device.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_url: String,
    #[serde(default)]
    pub direct_verification_url: Option<String>,
    /// Seconds between polls.
    pub interval: u64,
    /// Seconds until the code expires.
    pub expires_in: u64,
}

impl Default for DeviceAuth {
    fn default() -> Self {
        Self::new()
    }
}

impl DeviceAuth {
    pub fn new() -> Self {
        Self::with_client(default_client(), OPEN_SOURCE_CLIENT_ID)
    }

    pub fn with_client(http: Client, client_id: &str) -> Self {
        Self {
            http,
            base: DEFAULT_OAUTH_BASE.into(),
            client_id: client_id.into(),
        }
    }

    pub fn with_base_url(mut self, base: impl Into<String>) -> Self {
        self.base = trim_base(base);
        self
    }

    /// Ask for a code to show the user.
    pub async fn start(&self) -> Result<DeviceCode, DebridError> {
        let raw = send(self.http.get(format!("{}/device/code", self.base)).query(&[
            ("client_id", self.client_id.as_str()),
            ("new_credentials", "yes"),
        ]))
        .await?;
        if !raw.status.is_success() {
            return Err(map_error(&raw));
        }
        raw.json()
    }

    /// One check. [`DebridError::AuthorizationPending`] until the user
    /// approves the code.
    pub async fn poll(&self, code: &DeviceCode) -> Result<OAuthToken, DebridError> {
        let raw = send(
            self.http
                .get(format!("{}/device/credentials", self.base))
                .query(&[
                    ("client_id", self.client_id.as_str()),
                    ("code", code.device_code.as_str()),
                ]),
        )
        .await?;
        if !raw.status.is_success() {
            // Real-Debrid answers 403 until the user has approved.
            return match raw.status {
                StatusCode::FORBIDDEN | StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND => {
                    Err(DebridError::AuthorizationPending)
                }
                _ => Err(map_error(&raw)),
            };
        }
        let creds: DeviceCredentials = raw.json()?;
        self.exchange(&creds.client_id, &creds.client_secret, &code.device_code)
            .await
    }

    /// Poll until the user approves or the code expires.
    pub async fn wait(&self, code: &DeviceCode) -> Result<OAuthToken, DebridError> {
        let opts = ResolveOptions {
            poll_interval: Duration::from_secs(code.interval.max(1)),
            max_wait: Duration::from_secs(code.expires_in),
        };
        poll(&opts, || async {
            match self.poll(code).await {
                Ok(t) => Ok(Poll::Ready(t)),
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

    /// Get a new access token with the refresh token.
    pub async fn refresh(&self, token: &OAuthToken) -> Result<OAuthToken, DebridError> {
        self.exchange(&token.client_id, &token.client_secret, &token.refresh_token)
            .await
    }

    async fn exchange(
        &self,
        client_id: &str,
        client_secret: &str,
        code: &str,
    ) -> Result<OAuthToken, DebridError> {
        let raw = send(self.http.post(format!("{}/token", self.base)).form(&[
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("code", code),
            ("grant_type", DEVICE_GRANT),
        ]))
        .await?;
        if !raw.status.is_success() {
            return Err(match map_error(&raw) {
                DebridError::Provider { .. } | DebridError::NotPremium => {
                    DebridError::Unauthenticated
                }
                e => e,
            });
        }
        let t: TokenResponse = raw.json()?;
        Ok(OAuthToken {
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            access_token: t.access_token,
            refresh_token: t.refresh_token,
            expires_at: now_secs() + t.expires_in,
        })
    }
}

#[derive(Deserialize)]
struct RdError {
    error: Option<String>,
    error_code: Option<i64>,
}

#[derive(Deserialize)]
struct DeviceCredentials {
    client_id: String,
    client_secret: String,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
    refresh_token: String,
}

#[derive(Deserialize)]
struct UserResponse {
    username: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    /// Seconds of premium left.
    premium: Option<u64>,
}

#[derive(Deserialize)]
struct TorrentListItem {
    id: String,
    hash: String,
    status: String,
    #[serde(default)]
    filename: String,
    #[serde(default)]
    bytes: u64,
    progress: Option<f32>,
}

#[derive(Deserialize)]
struct AddMagnetResponse {
    id: String,
}

#[derive(Deserialize)]
struct TorrentInfo {
    status: String,
    #[serde(default)]
    progress: Option<f32>,
    #[serde(default)]
    files: Vec<TorrentFile>,
    #[serde(default)]
    links: Vec<String>,
}

#[derive(Deserialize)]
struct TorrentFile {
    id: u32,
    path: String,
    bytes: u64,
    selected: u8,
}

#[derive(Deserialize)]
struct UnrestrictResponse {
    download: String,
    filename: Option<String>,
    filesize: Option<u64>,
}
