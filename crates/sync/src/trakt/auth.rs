//! Trakt OAuth device-code sign-in and token refresh.

use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{TraktConfig, TraktError, default_client};

/// Tokens to persist after sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraktToken {
    pub access_token: String,
    pub refresh_token: String,
    /// Unix seconds.
    pub expires_at: i64,
}

impl TraktToken {
    /// Expired, or expiring within `margin_secs`.
    pub fn expires_within(&self, now_secs: i64, margin_secs: i64) -> bool {
        self.expires_at <= now_secs + margin_secs
    }
}

/// What to show the user while they approve the device.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeviceCode {
    pub device_code: String,
    /// Shown on screen, e.g. `5055CC52`.
    pub user_code: String,
    /// Usually `https://trakt.tv/activate`.
    pub verification_url: String,
    pub expires_in: u64,
    /// Seconds between polls.
    pub interval: u64,
}

pub struct DeviceAuth {
    http: Client,
    config: TraktConfig,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: String,
    expires_in: i64,
    created_at: Option<i64>,
}

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl DeviceAuth {
    pub fn new(config: TraktConfig) -> Self {
        Self::with_client(default_client(), config)
    }

    pub fn with_client(http: Client, config: TraktConfig) -> Self {
        Self { http, config }
    }

    async fn post(
        &self,
        path: &str,
        mut body: serde_json::Value,
    ) -> Result<(StatusCode, Vec<u8>), TraktError> {
        body["client_id"] = json!(self.config.client_id);
        let resp = self
            .http
            .post(format!("{}{}", self.config.auth_url, path))
            .header("trakt-api-version", "2")
            .header("trakt-api-key", &self.config.client_id)
            .json(&body)
            .send()
            .await?;
        let status = resp.status();
        Ok((status, resp.bytes().await?.to_vec()))
    }

    /// [`Self::post`] with the client secret, when the app has one. Apps
    /// without a secret leave the field out.
    async fn post_token(
        &self,
        path: &str,
        mut body: serde_json::Value,
    ) -> Result<(StatusCode, Vec<u8>), TraktError> {
        if let Some(secret) = &self.config.client_secret {
            body["client_secret"] = json!(secret);
        }
        self.post(path, body).await
    }

    /// Ask for a code to show the user.
    pub async fn start(&self) -> Result<DeviceCode, TraktError> {
        let (status, body) = self.post("/oauth/device/code", json!({})).await?;
        if !status.is_success() {
            return Err(api_error(status, &body));
        }
        serde_json::from_slice(&body).map_err(|e| TraktError::Decode(e.to_string()))
    }

    /// One poll. [`TraktError::AuthorizationPending`] until the user
    /// approves; [`TraktError::SlowDown`] means poll less often.
    pub async fn poll(&self, code: &DeviceCode) -> Result<TraktToken, TraktError> {
        let (status, body) = self
            .post_token(
                "/oauth/device/token",
                json!({
                    "code": code.device_code,
                }),
            )
            .await?;
        match status.as_u16() {
            200 => token_from(&body),
            400 => Err(TraktError::AuthorizationPending),
            404 | 409 => Err(TraktError::InvalidCode),
            410 => Err(TraktError::AuthorizationExpired),
            418 => Err(TraktError::AuthorizationDenied),
            429 => Err(TraktError::SlowDown),
            _ => Err(api_error(status, &body)),
        }
    }

    /// Poll until approved, denied or expired, honouring the interval
    /// (and backing off when asked to slow down).
    pub async fn wait(&self, code: &DeviceCode) -> Result<TraktToken, TraktError> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(code.expires_in);
        let mut interval = Duration::from_secs(code.interval.max(1));
        loop {
            tokio::time::sleep(interval).await;
            match self.poll(code).await {
                Ok(t) => return Ok(t),
                Err(TraktError::AuthorizationPending) => {}
                Err(TraktError::SlowDown) => interval += Duration::from_secs(1),
                Err(e) => return Err(e),
            }
            if tokio::time::Instant::now() + interval > deadline {
                return Err(TraktError::AuthorizationExpired);
            }
        }
    }

    /// New tokens from the refresh token.
    pub async fn refresh(&self, token: &TraktToken) -> Result<TraktToken, TraktError> {
        let (status, body) = self
            .post_token(
                "/oauth/token",
                json!({
                    "refresh_token": token.refresh_token,
                    "redirect_uri": "urn:ietf:wg:oauth:2.0:oob",
                    "grant_type": "refresh_token",
                }),
            )
            .await?;
        match status.as_u16() {
            200 => token_from(&body),
            400 | 401 | 403 => Err(TraktError::Unauthenticated),
            _ => Err(api_error(status, &body)),
        }
    }

    /// Sign out: revoke the access token.
    pub async fn revoke(&self, token: &TraktToken) -> Result<(), TraktError> {
        let (status, body) = self
            .post_token(
                "/oauth/revoke",
                json!({
                    "token": token.access_token,
                }),
            )
            .await?;
        if status.is_success() {
            Ok(())
        } else {
            Err(api_error(status, &body))
        }
    }
}

fn token_from(body: &[u8]) -> Result<TraktToken, TraktError> {
    let t: TokenResponse =
        serde_json::from_slice(body).map_err(|e| TraktError::Decode(e.to_string()))?;
    Ok(TraktToken {
        access_token: t.access_token,
        refresh_token: t.refresh_token,
        expires_at: t.created_at.unwrap_or_else(now_secs) + t.expires_in,
    })
}

pub(crate) fn api_error(status: StatusCode, body: &[u8]) -> TraktError {
    let message: String = String::from_utf8_lossy(body).chars().take(300).collect();
    TraktError::Api {
        status: status.as_u16(),
        message,
    }
}
