//! The sync server's HTTP API (see `crates/sync-server/src/api.rs`).

use reqwest::{Method, RequestBuilder, Response, StatusCode, header};
use serde::Deserialize;
use serde_json::json;

use crate::crypto::PasswordKeys;
use crate::{Error, Result};

#[derive(Debug, Clone)]
pub struct Client {
    base: String,
    http: reqwest::Client,
    token: Option<String>,
    /// A self-hosted server's access code, sent with every request.
    access_code: Option<String>,
}

/// What a server needs (`GET /v1/info`).
#[derive(Debug, Clone, Deserialize)]
pub struct ServerInfo {
    #[serde(default)]
    pub name: String,
    /// The server needs an access code.
    #[serde(default)]
    pub access_code: bool,
    /// The code sent was right (or none is needed).
    #[serde(default = "yes")]
    pub code_ok: bool,
    /// New accounts can be made.
    #[serde(default = "yes")]
    pub signups: bool,
    /// The built-in catalog works.
    #[serde(default)]
    pub catalog: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct SignIn {
    pub token: String,
    pub user_id: i64,
    pub device_id: i64,
    /// First device on the account: set up encryption.
    pub new_account: bool,
    #[serde(default)]
    pub sealed_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Blob {
    /// Nothing stored yet.
    Missing,
    /// Same version as the one asked about.
    Unchanged,
    Data {
        version: i64,
        bytes: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum LinkStatus {
    Waiting,
    Claimed {
        device_name: String,
        public_key: String,
    },
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Put {
    Saved(i64),
    /// Another device wrote first: fetch, merge, retry.
    Conflict,
}

/// Sends a request through [`Client::send`] (with the fallback address).
trait Via {
    async fn via(self, client: &Client) -> reqwest::Result<Response>;
}

impl Via for RequestBuilder {
    async fn via(self, client: &Client) -> reqwest::Result<Response> {
        client.send(self).await
    }
}

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
}

impl Client {
    pub fn new(base: &str, token: Option<String>) -> Self {
        Self {
            base: base.trim_end_matches('/').to_owned(),
            http: reqwest::Client::builder()
                .user_agent(concat!("Nitebox/", env!("CARGO_PKG_VERSION")))
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .unwrap_or_default(),
            token,
            access_code: None,
        }
    }

    /// Send `code` with every request (a self-hosted server's access code).
    pub fn with_access_code(mut self, code: Option<String>) -> Self {
        self.access_code = code.filter(|c| !c.trim().is_empty());
        self
    }

    /// What the server needs, to check an address and access code.
    pub async fn server_info(&self) -> Result<ServerInfo> {
        let res = self.req(Method::GET, "/v1/info").via(self).await?;
        let res = Self::check(res).await?;
        res.json::<ServerInfo>()
            .await
            .map_err(|_| crate::Error::Server(200, "not_nitebox".into()))
    }

    pub fn set_token(&mut self, token: Option<String>) {
        self.token = token;
    }

    pub fn is_signed_in(&self) -> bool {
        self.token.is_some()
    }

    /// Send a request; if the hosted server's own domain can't be reached,
    /// send it again to its Railway address.
    async fn send(&self, rb: RequestBuilder) -> reqwest::Result<Response> {
        let retry = rb.try_clone();
        let err = match rb.send().await {
            Err(e) if e.is_connect() && self.base == crate::DEFAULT_SERVER => e,
            other => return other,
        };
        let Some(Ok(mut req)) = retry.map(|r| r.build()) else {
            return Err(err);
        };
        let url = req
            .url()
            .as_str()
            .replacen(crate::DEFAULT_SERVER, crate::FALLBACK_SERVER, 1);
        let Ok(url) = reqwest::Url::parse(&url) else {
            return Err(err);
        };
        tracing::warn!(
            "sync server unreachable ({err}); trying {}",
            crate::FALLBACK_SERVER
        );
        *req.url_mut() = url;
        self.http.execute(req).await
    }

    fn req(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self.http.request(method, format!("{}{path}", self.base));
        if let Some(code) = &self.access_code {
            r = r.header("x-nitebox-access", code.trim());
        }
        match &self.token {
            Some(t) => r.bearer_auth(t),
            None => r,
        }
    }

    async fn check(res: reqwest::Response) -> Result<reqwest::Response> {
        let status = res.status();
        if status.is_success() {
            return Ok(res);
        }
        let code = res
            .json::<ErrorBody>()
            .await
            .map(|b| b.error)
            .unwrap_or_default();
        Err(Error::Server(status.as_u16(), code))
    }

    async fn credentials(
        &self,
        path: &str,
        email: &str,
        pw: &PasswordKeys,
        device_name: &str,
    ) -> Result<SignIn> {
        let res = self
            .req(Method::POST, path)
            .json(&json!({ "email": email, "auth_key": pw.auth_key, "device_name": device_name }))
            .via(self)
            .await?;
        Ok(Self::check(res).await?.json().await?)
    }

    /// Create an account (fails with `email_taken`).
    pub async fn register(
        &self,
        email: &str,
        pw: &PasswordKeys,
        device_name: &str,
    ) -> Result<SignIn> {
        self.credentials("/v1/auth/register", email, pw, device_name)
            .await
    }

    /// Sign in (fails with `no_account`, `wrong_password` or `locked`).
    pub async fn login(&self, email: &str, pw: &PasswordKeys, device_name: &str) -> Result<SignIn> {
        self.credentials("/v1/auth/login", email, pw, device_name)
            .await
    }

    /// Email a password reset code.
    pub async fn reset_start(&self, email: &str) -> Result<()> {
        let res = self
            .req(Method::POST, "/v1/auth/reset/start")
            .json(&json!({ "email": email }))
            .via(self)
            .await?;
        Self::check(res).await?;
        Ok(())
    }

    /// Set a new password with the emailed code. Signs out every device;
    /// the data then needs the recovery key.
    pub async fn reset_finish(
        &self,
        email: &str,
        code: &str,
        pw: &PasswordKeys,
        device_name: &str,
    ) -> Result<SignIn> {
        let res = self
            .req(Method::POST, "/v1/auth/reset/finish")
            .json(&json!({ "email": email, "code": code, "auth_key": pw.auth_key, "device_name": device_name }))
            .via(self)
            .await?;
        Ok(Self::check(res).await?.json().await?)
    }

    /// Signed-in device: a 6-digit code (5 minutes) to sign in a TV.
    pub async fn link_create(&self) -> Result<String> {
        let res = self.req(Method::POST, "/v1/link/create").via(self).await?;
        let v: serde_json::Value = Self::check(res).await?.json().await?;
        Ok(v["code"].as_str().unwrap_or_default().to_owned())
    }

    /// Signed-in device: whether a TV typed the code (its name and key).
    pub async fn link_status(&self) -> Result<LinkStatus> {
        let res = self.req(Method::GET, "/v1/link/status").via(self).await?;
        let v: serde_json::Value = Self::check(res).await?.json().await?;
        Ok(match v["state"].as_str() {
            Some("claimed") => LinkStatus::Claimed {
                device_name: v["device_name"].as_str().unwrap_or("TV").to_owned(),
                public_key: v["public_key"].as_str().unwrap_or_default().to_owned(),
            },
            Some("waiting") => LinkStatus::Waiting,
            _ => LinkStatus::Expired,
        })
    }

    pub async fn link_approve(&self, sealed_key: &str) -> Result<()> {
        let res = self
            .req(Method::POST, "/v1/link/approve")
            .json(&json!({ "sealed_key": sealed_key }))
            .via(self)
            .await?;
        Self::check(res).await?;
        Ok(())
    }

    /// New device: claim a code with this device's public key.
    pub async fn link_claim(
        &self,
        code: &str,
        device_name: &str,
        public_key: &str,
    ) -> Result<String> {
        let res = self
            .req(Method::POST, "/v1/link/claim")
            .json(&json!({ "code": code, "device_name": device_name, "public_key": public_key }))
            .via(self)
            .await?;
        let v: serde_json::Value = Self::check(res).await?.json().await?;
        Ok(v["claim"].as_str().unwrap_or_default().to_owned())
    }

    /// New device: `None` until the signed-in device approves.
    pub async fn link_poll(&self, claim: &str) -> Result<Option<SignIn>> {
        let res = self
            .req(Method::POST, "/v1/link/poll")
            .json(&json!({ "claim": claim }))
            .via(self)
            .await?;
        if res.status() == StatusCode::ACCEPTED {
            return Ok(None);
        }
        Ok(Some(Self::check(res).await?.json().await?))
    }

    /// The account's email.
    pub async fn account_email(&self) -> Result<String> {
        let res = self.req(Method::GET, "/v1/account").via(self).await?;
        let v: serde_json::Value = Self::check(res).await?.json().await?;
        Ok(v["email"].as_str().unwrap_or_default().to_owned())
    }

    /// Forget this device on the server.
    pub async fn logout(&self) -> Result<()> {
        let res = self.req(Method::POST, "/v1/auth/logout").via(self).await?;
        Self::check(res).await?;
        Ok(())
    }

    /// Delete the account and everything stored for it.
    pub async fn delete_account(&self) -> Result<()> {
        let res = self.req(Method::DELETE, "/v1/account").via(self).await?;
        Self::check(res).await?;
        Ok(())
    }

    pub async fn get_blob(&self, kind: &str, have: Option<i64>) -> Result<Blob> {
        let mut r = self.req(Method::GET, &format!("/v1/blobs/{kind}"));
        if let Some(v) = have {
            r = r.header(header::IF_NONE_MATCH, format!("\"{v}\""));
        }
        let res = r.via(self).await?;
        match res.status() {
            StatusCode::NOT_FOUND => return Ok(Blob::Missing),
            StatusCode::NOT_MODIFIED => return Ok(Blob::Unchanged),
            _ => {}
        }
        let res = Self::check(res).await?;
        let version = res
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim_start_matches("W/").trim_matches('"').parse().ok())
            .ok_or_else(|| Error::Server(200, "missing_etag".into()))?;
        let bytes = res.bytes().await?.to_vec();
        Ok(Blob::Data { version, bytes })
    }

    /// Remove a blob (fine if there was none).
    pub async fn delete_blob(&self, kind: &str) -> Result<()> {
        let res = self
            .req(Method::DELETE, &format!("/v1/blobs/{kind}"))
            .via(self)
            .await?;
        Self::check(res).await?;
        Ok(())
    }

    /// Store `bytes` if the server still has `expected` (0: nothing yet).
    pub async fn put_blob(&self, kind: &str, expected: i64, bytes: Vec<u8>) -> Result<Put> {
        let res = self
            .req(Method::PUT, &format!("/v1/blobs/{kind}"))
            .header(header::IF_MATCH, format!("\"{expected}\""))
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(bytes)
            .via(self)
            .await?;
        if res.status() == StatusCode::PRECONDITION_FAILED {
            return Ok(Put::Conflict);
        }
        #[derive(Deserialize)]
        struct Saved {
            version: i64,
        }
        let saved: Saved = Self::check(res).await?.json().await?;
        Ok(Put::Saved(saved.version))
    }
}
