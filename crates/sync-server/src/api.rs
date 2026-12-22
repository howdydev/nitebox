//! HTTP API, version 1.
//!
//! Server info (always open): `GET /v1/info` -> `{name, version,
//! access_code, code_ok, signups, catalog}`. A self-hosted server may need
//! an access code on every other request (`X-Nitebox-Access` header or a
//! `/k/<code>/` path prefix; 401 `access_code` without it, see access.rs).
//!
//! Auth (email + password; the email isn't verified, it's only for resets):
//! - `POST /v1/auth/register {email, auth_key, device_name, public_key?}`:
//!   409 `email_taken` if it exists, 403 `signups_closed` if the server
//!   takes no new accounts.
//! - `POST /v1/auth/login {email, auth_key, device_name, public_key?}`:
//!   404 `no_account`, 401 `wrong_password`, 429 `locked` (10 misses).
//!   `auth_key` is derived from the password on the device (Argon2id); the
//!   password itself is never sent.
//! - `POST /v1/auth/reset/start {email}`: email a 6-digit reset code.
//! - `POST /v1/auth/reset/finish {email, code, auth_key, device_name}`: new
//!   password; signs out all devices and drops `keys_pw`.
//! - Sign in a TV: a signed-in device `POST /v1/link/create` gets a
//!   6-digit code (5 minutes, one use); the TV `POST /v1/link/claim
//!   {code, device_name, public_key}` (10 wrong codes per address per 10
//!   minutes); the signed-in device polls `GET /v1/link/status`, seals the
//!   account key to the TV's key and `POST /v1/link/approve {sealed_key}`;
//!   the TV polls `POST /v1/link/poll {claim}` for its token + sealed key.
//! - `POST /v1/auth/logout`: forget this device.
//!
//! Data (Bearer token):
//! - `GET /v1/blobs/{kind}`: the blob, `ETag: "<version>"`; 304 on a matching
//!   `If-None-Match`, 404 if none yet.
//! - `PUT /v1/blobs/{kind}` with `If-Match: "<version>"` (`"0"` to create):
//!   200 `{version}`, or 412 if another device wrote first (fetch, merge,
//!   retry).
//!   (`kind`: library, settings, addons, secrets, keys, keys_pw, or
//!   `library-<profile id>` for another profile's library)
//! - `DELETE /v1/blobs/{kind}`: 204 (also if there was none). Used to start
//!   fresh after a password reset without the recovery key.
//! - `GET /v1/devices`, `DELETE /v1/devices/{id}`.
//! - `GET /v1/account`, `GET /v1/account/export`, `DELETE /v1/account`.
//!
//! Crash reports (no account needed; only when the user presses Send):
//! - `POST /v1/crash {text}`: 200 `{code}`, an 8-character code to read it
//!   back with `GET /v1/crash/{code}` (plain text). Kept 30 days; at most
//!   20 per client address per hour.

use axum::extract::{DefaultBodyLimit, FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::Engine;
use rand::{Rng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::AppState;

/// Blob kinds a device may store.
/// `keys`: account key wrapped by the recovery key; `keys_pw`: wrapped by
/// a key derived from the password on the device.
const KINDS: &[&str] = &[
    "library", "settings", "addons", "secrets", "keys", "keys_pw",
];
/// Largest blob (already compressed and encrypted).
const MAX_BLOB: usize = 2 * 1024 * 1024;
const CODE_TTL: i64 = 10 * 60;
const CODE_TRIES: i32 = 5;
const RESEND_AFTER: i64 = 30;
const SENDS_PER_HOUR: i32 = 5;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/v1/info", get(crate::access::info))
        .route("/v1/auth/register", post(register))
        .route("/v1/auth/login", post(login))
        .route("/v1/auth/reset/start", post(reset_start))
        .route("/v1/auth/reset/finish", post(reset_finish))
        .route("/v1/link/create", post(link_create))
        .route("/v1/link/claim", post(link_claim))
        .route("/v1/link/status", get(link_status))
        .route("/v1/link/approve", post(link_approve))
        .route("/v1/link/poll", post(link_poll))
        .route("/v1/auth/logout", post(logout))
        .route(
            "/v1/blobs/{kind}",
            get(get_blob).put(put_blob).delete(delete_blob),
        )
        .route("/v1/devices", get(list_devices))
        .route("/v1/devices/{id}", delete(remove_device))
        .route("/v1/account", get(account_info).delete(delete_account))
        .route("/v1/account/export", get(export_account))
        .route("/v1/crash", post(crash_send))
        .route("/v1/crash/{code}", get(crash_get))
        .merge(crate::tmdb::router())
        .merge(crate::reviews::router())
        .merge(crate::privacy::router())
        .layer(DefaultBodyLimit::max(MAX_BLOB + 1024))
        .with_state(state)
}

// ---------- errors ----------

pub struct ApiError(StatusCode, &'static str);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        tracing::error!("database: {e}");
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, "server_error")
    }
}

type ApiResult<T> = Result<T, ApiError>;

fn bad(msg: &'static str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg)
}

// ---------- helpers ----------

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn sha(parts: &[&[u8]]) -> Vec<u8> {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p);
    }
    h.finalize().to_vec()
}

fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn normalize_email(e: &str) -> ApiResult<String> {
    let e = e.trim().to_lowercase();
    let ok = e.len() <= 254
        && e.split_once('@')
            .is_some_and(|(u, d)| !u.is_empty() && d.contains('.') && !d.starts_with('.'))
        && !e.chars().any(char::is_whitespace);
    if ok { Ok(e) } else { Err(bad("invalid_email")) }
}

fn clean_name(n: &str) -> String {
    let n: String = n
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    if n.is_empty() { "Device".into() } else { n }
}

fn clean_key(k: Option<String>) -> ApiResult<Option<String>> {
    match k {
        Some(k) if k.len() > 128 => Err(bad("public_key_too_long")),
        k => Ok(k.filter(|k| !k.is_empty())),
    }
}

/// Create a device for `user` and return `(device_id, token)`.
async fn new_device(
    db: &sqlx::PgPool,
    user: i64,
    name: &str,
    public_key: Option<&str>,
) -> ApiResult<(i64, String)> {
    let token = random_hex(32);
    let t = now();
    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO devices (user_id, name, public_key, token_hash, created_at, last_seen)
         VALUES ($1, $2, $3, $4, $5, $5) RETURNING id",
    )
    .bind(user)
    .bind(name)
    .bind(public_key)
    .bind(sha(&[token.as_bytes()]))
    .bind(t)
    .fetch_one(db)
    .await?;
    Ok((id, token))
}

/// Deletes expired codes now and then.
pub async fn cleanup_loop(db: sqlx::PgPool) {
    loop {
        let t = now();
        let _ = sqlx::query("DELETE FROM claim_fails WHERE window_start < $1")
            .bind(t - CLAIM_WINDOW)
            .execute(&db)
            .await;
        let _ = sqlx::query("DELETE FROM login_codes WHERE expires_at < $1 AND window_start < $2")
            .bind(t)
            .bind(t - 3600)
            .execute(&db)
            .await;
        let _ = sqlx::query("DELETE FROM link_codes WHERE expires_at < $1")
            .bind(t)
            .execute(&db)
            .await;
        crate::tmdb::cleanup(&db, t).await;
        tokio::time::sleep(std::time::Duration::from_secs(600)).await;
    }
}

// ---------- the signed-in device ----------

#[derive(Clone, Copy)]
pub struct Authed {
    user: i64,
    device: i64,
}

impl FromRequestParts<AppState> for Authed {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> ApiResult<Self> {
        let unauthorized = ApiError(StatusCode::UNAUTHORIZED, "unauthorized");
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(unauthorized)?;
        let row: Option<(i64, i64)> = sqlx::query_as(
            "UPDATE devices SET last_seen = $2 WHERE token_hash = $1 RETURNING id, user_id",
        )
        .bind(sha(&[token.trim().as_bytes()]))
        .bind(now())
        .fetch_optional(&st.db)
        .await?;
        let (device, user) = row.ok_or(ApiError(StatusCode::UNAUTHORIZED, "unauthorized"))?;
        Ok(Authed { user, device })
    }
}

#[derive(Serialize)]
struct SignedIn {
    token: String,
    user_id: i64,
    device_id: i64,
    /// The account had no devices before this one (set up encryption).
    new_account: bool,
    /// Account key sealed to this device's public key (device-code sign-in).
    #[serde(skip_serializing_if = "Option::is_none")]
    sealed_key: Option<String>,
}

// ---------- email + password ----------

/// Wrong passwords before a lockout, and its length.
const MAX_FAILED: i32 = 10;
const LOCKOUT: i64 = 15 * 60;

fn auth_hash(salt: &[u8], auth_key: &str) -> Vec<u8> {
    sha(&[b"nitebox-auth-v1", salt, auth_key.as_bytes()])
}

/// The app's derived auth key: 64 hex characters.
fn check_auth_key(k: &str) -> ApiResult<()> {
    if k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(bad("invalid_auth_key"))
    }
}

/// Byte-wise comparison that doesn't stop early.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[derive(Deserialize)]
struct Credentials {
    email: String,
    auth_key: String,
    device_name: String,
    public_key: Option<String>,
}

/// Create an account. The email is not verified; it's only used to reset
/// the password.
async fn register(
    State(st): State<AppState>,
    Json(req): Json<Credentials>,
) -> ApiResult<Json<SignedIn>> {
    if !st.access.signups {
        return Err(ApiError(StatusCode::FORBIDDEN, "signups_closed"));
    }
    let email = normalize_email(&req.email)?;
    check_auth_key(&req.auth_key)?;
    let public_key = clean_key(req.public_key)?;
    let mut salt = vec![0u8; 16];
    rand::rng().fill_bytes(&mut salt);
    let row: Option<(i64,)> = sqlx::query_as(
        "INSERT INTO users (email, created_at, auth_salt, auth_hash) VALUES ($1, $2, $3, $4)
         ON CONFLICT (email) DO NOTHING RETURNING id",
    )
    .bind(&email)
    .bind(now())
    .bind(&salt)
    .bind(auth_hash(&salt, &req.auth_key))
    .fetch_optional(&st.db)
    .await?;
    let (user,) = row.ok_or(ApiError(StatusCode::CONFLICT, "email_taken"))?;
    let (device_id, token) = new_device(
        &st.db,
        user,
        &clean_name(&req.device_name),
        public_key.as_deref(),
    )
    .await?;
    Ok(Json(SignedIn {
        token,
        user_id: user,
        device_id,
        new_account: true,
        sealed_key: None,
    }))
}

async fn login(
    State(st): State<AppState>,
    Json(req): Json<Credentials>,
) -> ApiResult<Json<SignedIn>> {
    let email = normalize_email(&req.email)?;
    check_auth_key(&req.auth_key)?;
    let public_key = clean_key(req.public_key)?;
    let t = now();
    let row: Option<(i64, Option<Vec<u8>>, Option<Vec<u8>>, i64)> =
        sqlx::query_as("SELECT id, auth_salt, auth_hash, locked_until FROM users WHERE email = $1")
            .bind(&email)
            .fetch_optional(&st.db)
            .await?;
    let Some((user, salt, hash, locked_until)) = row else {
        return Err(ApiError(StatusCode::NOT_FOUND, "no_account"));
    };
    if locked_until > t {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "locked"));
    }
    let ok = matches!((&salt, &hash), (Some(s), Some(h)) if same(h, &auth_hash(s, &req.auth_key)));
    if !ok {
        sqlx::query(
            "UPDATE users SET locked_until = CASE WHEN failed_logins + 1 >= $2 THEN $3 ELSE locked_until END,
                 failed_logins = CASE WHEN failed_logins + 1 >= $2 THEN 0 ELSE failed_logins + 1 END
             WHERE id = $1",
        )
        .bind(user)
        .bind(MAX_FAILED)
        .bind(t + LOCKOUT)
        .execute(&st.db)
        .await?;
        return Err(ApiError(StatusCode::UNAUTHORIZED, "wrong_password"));
    }
    sqlx::query("UPDATE users SET failed_logins = 0 WHERE id = $1")
        .bind(user)
        .execute(&st.db)
        .await?;
    let (device_id, token) = new_device(
        &st.db,
        user,
        &clean_name(&req.device_name),
        public_key.as_deref(),
    )
    .await?;
    Ok(Json(SignedIn {
        token,
        user_id: user,
        device_id,
        new_account: false,
        sealed_key: None,
    }))
}

#[derive(Deserialize)]
struct EmailStart {
    email: String,
}

/// Forgot password: email a 6-digit reset code. Answers the same whether or
/// not the account exists.
async fn reset_start(
    State(st): State<AppState>,
    Json(req): Json<EmailStart>,
) -> ApiResult<StatusCode> {
    let email = normalize_email(&req.email)?;
    let (exists,): (bool,) = sqlx::query_as("SELECT EXISTS (SELECT 1 FROM users WHERE email = $1)")
        .bind(&email)
        .fetch_one(&st.db)
        .await?;
    if !exists {
        return Ok(StatusCode::NO_CONTENT);
    }
    let t = now();
    let prev: Option<(i64, i64, i32)> = sqlx::query_as(
        "SELECT last_sent, window_start, sent_in_window FROM login_codes WHERE email = $1",
    )
    .bind(&email)
    .fetch_optional(&st.db)
    .await?;
    let (window_start, sent) = match prev {
        Some((last, _, _)) if t - last < RESEND_AFTER => {
            return Err(ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "wait_before_resending",
            ));
        }
        Some((_, ws, n)) if t - ws < 3600 => {
            if n >= SENDS_PER_HOUR {
                return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too_many_codes"));
            }
            (ws, n + 1)
        }
        _ => (t, 1),
    };
    let code = format!("{:06}", rand::rng().random_range(0..1_000_000u32));
    sqlx::query(
        "INSERT INTO login_codes (email, code_hash, expires_at, attempts, last_sent, window_start, sent_in_window)
         VALUES ($1, $2, $3, 0, $4, $5, $6)
         ON CONFLICT (email) DO UPDATE SET code_hash = $2, expires_at = $3, attempts = 0,
             last_sent = $4, window_start = $5, sent_in_window = $6",
    )
    .bind(&email)
    .bind(sha(&[email.as_bytes(), code.as_bytes()]))
    .bind(t + CODE_TTL)
    .bind(t)
    .bind(window_start)
    .bind(sent)
    .execute(&st.db)
    .await?;
    if let Err(e) = st.mail.send_code(&email, &code).await {
        tracing::error!("sending code: {e}");
        return Err(ApiError(StatusCode::BAD_GATEWAY, "email_failed"));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct ResetFinish {
    email: String,
    code: String,
    auth_key: String,
    device_name: String,
    public_key: Option<String>,
}

/// Set a new password with the emailed code. Signs out every device and
/// drops the password-wrapped key (it can't be opened any more); synced
/// data stays and the recovery key still unlocks it.
async fn reset_finish(
    State(st): State<AppState>,
    Json(req): Json<ResetFinish>,
) -> ApiResult<Json<SignedIn>> {
    let email = normalize_email(&req.email)?;
    check_auth_key(&req.auth_key)?;
    let public_key = clean_key(req.public_key)?;
    let t = now();
    let wrong = ApiError(StatusCode::UNAUTHORIZED, "wrong_or_expired_code");
    let row: Option<(Vec<u8>, i64, i32)> = sqlx::query_as(
        "UPDATE login_codes SET attempts = attempts + 1 WHERE email = $1
         RETURNING code_hash, expires_at, attempts",
    )
    .bind(&email)
    .fetch_optional(&st.db)
    .await?;
    let Some((hash, expires, attempts)) = row else {
        return Err(wrong);
    };
    if expires < t
        || attempts > CODE_TRIES
        || !same(&hash, &sha(&[email.as_bytes(), req.code.trim().as_bytes()]))
    {
        return Err(wrong);
    }
    sqlx::query("UPDATE login_codes SET expires_at = 0 WHERE email = $1")
        .bind(&email)
        .execute(&st.db)
        .await?;
    let mut salt = vec![0u8; 16];
    rand::rng().fill_bytes(&mut salt);
    let (user,): (i64,) = sqlx::query_as(
        "UPDATE users SET auth_salt = $2, auth_hash = $3, failed_logins = 0, locked_until = 0
         WHERE email = $1 RETURNING id",
    )
    .bind(&email)
    .bind(&salt)
    .bind(auth_hash(&salt, &req.auth_key))
    .fetch_optional(&st.db)
    .await?
    .ok_or(wrong)?;
    sqlx::query("DELETE FROM devices WHERE user_id = $1")
        .bind(user)
        .execute(&st.db)
        .await?;
    sqlx::query("DELETE FROM blobs WHERE user_id = $1 AND kind = 'keys_pw'")
        .bind(user)
        .execute(&st.db)
        .await?;
    let (device_id, token) = new_device(
        &st.db,
        user,
        &clean_name(&req.device_name),
        public_key.as_deref(),
    )
    .await?;
    Ok(Json(SignedIn {
        token,
        user_id: user,
        device_id,
        new_account: false,
        sealed_key: None,
    }))
}

// ---------- sign in a TV with a code ----------

const LINK_TTL: i64 = 5 * 60;
/// Wrong codes allowed per client address per window.
const CLAIM_FAILS: i32 = 10;
const CLAIM_WINDOW: i64 = 10 * 60;

fn client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|v| v.trim().to_owned())
        .unwrap_or_else(|| "unknown".into())
}

/// A signed-in device asks for a 6-digit code (replacing any it had).
async fn link_create(State(st): State<AppState>, me: Authed) -> ApiResult<Json<serde_json::Value>> {
    sqlx::query("DELETE FROM link_codes WHERE user_id = $1")
        .bind(me.user)
        .execute(&st.db)
        .await?;
    let t = now();
    for _ in 0..10 {
        let code = format!("{:06}", rand::rng().random_range(0..1_000_000u32));
        let res = sqlx::query(
            "INSERT INTO link_codes (code_hash, user_id, expires_at) VALUES ($1, $2, $3)
             ON CONFLICT (code_hash) DO NOTHING",
        )
        .bind(sha(&[b"link", code.as_bytes()]))
        .bind(me.user)
        .bind(t + LINK_TTL)
        .execute(&st.db)
        .await?;
        if res.rows_affected() == 1 {
            return Ok(Json(json!({ "code": code, "expires_in": LINK_TTL })));
        }
    }
    Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, "try_again"))
}

#[derive(Deserialize)]
struct LinkClaim {
    code: String,
    device_name: String,
    public_key: String,
}

/// The TV types the code and sends a fresh public key. Returns a secret
/// `claim` for polling.
async fn link_claim(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LinkClaim>,
) -> ApiResult<Json<serde_json::Value>> {
    let public_key = clean_key(Some(req.public_key))?.ok_or(bad("public_key_required"))?;
    let ip = client_ip(&headers);
    let t = now();
    let fails: Option<(i64, i32)> =
        sqlx::query_as("SELECT window_start, fails FROM claim_fails WHERE ip = $1")
            .bind(&ip)
            .fetch_optional(&st.db)
            .await?;
    if let Some((ws, n)) = fails
        && t - ws < CLAIM_WINDOW
        && n >= CLAIM_FAILS
    {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too_many_tries"));
    }
    let claim = random_hex(32);
    let code: String = req.code.chars().filter(char::is_ascii_digit).collect();
    let res = sqlx::query(
        "UPDATE link_codes SET claim_hash = $2, device_name = $3, public_key = $4
         WHERE code_hash = $1 AND expires_at >= $5 AND claim_hash IS NULL",
    )
    .bind(sha(&[b"link", code.as_bytes()]))
    .bind(sha(&[claim.as_bytes()]))
    .bind(clean_name(&req.device_name))
    .bind(&public_key)
    .bind(t)
    .execute(&st.db)
    .await?;
    if res.rows_affected() != 1 {
        sqlx::query(
            "INSERT INTO claim_fails (ip, window_start, fails) VALUES ($1, $2, 1)
             ON CONFLICT (ip) DO UPDATE SET
                 fails = CASE WHEN $2 - claim_fails.window_start < $3 THEN claim_fails.fails + 1 ELSE 1 END,
                 window_start = CASE WHEN $2 - claim_fails.window_start < $3 THEN claim_fails.window_start ELSE $2 END",
        )
        .bind(&ip)
        .bind(t)
        .bind(CLAIM_WINDOW)
        .execute(&st.db)
        .await?;
        return Err(ApiError(StatusCode::NOT_FOUND, "wrong_or_expired_code"));
    }
    Ok(Json(json!({ "claim": claim })))
}

/// The signed-in device checks whether a TV typed its code.
async fn link_status(State(st): State<AppState>, me: Authed) -> ApiResult<Json<serde_json::Value>> {
    let row: Option<(i64, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT expires_at, device_name, public_key FROM link_codes WHERE user_id = $1",
    )
    .bind(me.user)
    .fetch_optional(&st.db)
    .await?;
    Ok(Json(match row {
        Some((exp, Some(name), Some(pk))) if exp >= now() => {
            json!({ "state": "claimed", "device_name": name, "public_key": pk })
        }
        Some((exp, ..)) if exp >= now() => json!({ "state": "waiting" }),
        _ => json!({ "state": "expired" }),
    }))
}

#[derive(Deserialize)]
struct LinkApprove {
    sealed_key: String,
}

/// The signed-in device hands over the account key sealed to the TV's key.
async fn link_approve(
    State(st): State<AppState>,
    me: Authed,
    Json(req): Json<LinkApprove>,
) -> ApiResult<StatusCode> {
    if req.sealed_key.len() > 512 {
        return Err(bad("sealed_key_too_long"));
    }
    let res = sqlx::query(
        "UPDATE link_codes SET sealed_key = $2
         WHERE user_id = $1 AND claim_hash IS NOT NULL AND expires_at >= $3",
    )
    .bind(me.user)
    .bind(&req.sealed_key)
    .bind(now())
    .execute(&st.db)
    .await?;
    if res.rows_affected() == 1 {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError(StatusCode::NOT_FOUND, "no_such_code"))
    }
}

#[derive(Deserialize)]
struct LinkPoll {
    claim: String,
}

/// The TV waits: 202 until approved, then its token and the sealed key.
async fn link_poll(State(st): State<AppState>, Json(req): Json<LinkPoll>) -> ApiResult<Response> {
    let hash = sha(&[req.claim.trim().as_bytes()]);
    let row: Option<(i64, i64, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT user_id, expires_at, device_name, public_key, sealed_key
         FROM link_codes WHERE claim_hash = $1",
    )
    .bind(&hash)
    .fetch_optional(&st.db)
    .await?;
    let Some((user, expires, name, public_key, sealed)) = row else {
        return Err(ApiError(StatusCode::GONE, "expired"));
    };
    let Some(sealed) = sealed else {
        if expires < now() {
            return Err(ApiError(StatusCode::GONE, "expired"));
        }
        return Ok((StatusCode::ACCEPTED, Json(json!({ "status": "pending" }))).into_response());
    };
    let claimed = sqlx::query("DELETE FROM link_codes WHERE claim_hash = $1")
        .bind(&hash)
        .execute(&st.db)
        .await?;
    if claimed.rows_affected() != 1 {
        return Err(ApiError(StatusCode::GONE, "expired"));
    }
    let (device_id, token) = new_device(&st.db, user, &name, public_key.as_deref()).await?;
    Ok(Json(SignedIn {
        token,
        user_id: user,
        device_id,
        new_account: false,
        sealed_key: Some(sealed),
    })
    .into_response())
}

async fn logout(State(st): State<AppState>, me: Authed) -> ApiResult<StatusCode> {
    sqlx::query("DELETE FROM devices WHERE id = $1")
        .bind(me.device)
        .execute(&st.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- blobs ----------

/// `library-<id>`: another profile's library (id: 1-16 letters / digits).
fn profile_library(kind: &str) -> bool {
    kind.strip_prefix("library-").is_some_and(|id| {
        !id.is_empty() && id.len() <= 16 && id.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

fn check_kind(kind: &str) -> ApiResult<()> {
    if KINDS.contains(&kind) || profile_library(kind) {
        Ok(())
    } else {
        Err(ApiError(StatusCode::NOT_FOUND, "unknown_kind"))
    }
}

fn etag(version: i64) -> HeaderValue {
    HeaderValue::from_str(&format!("\"{version}\"")).expect("ascii")
}

fn parse_tag(v: Option<&HeaderValue>) -> Option<i64> {
    v?.to_str()
        .ok()?
        .trim()
        .trim_start_matches("W/")
        .trim_matches('"')
        .parse()
        .ok()
}

async fn get_blob(
    State(st): State<AppState>,
    me: Authed,
    Path(kind): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_kind(&kind)?;
    let have = parse_tag(headers.get(header::IF_NONE_MATCH));
    let (version,): (i64,) =
        match sqlx::query_as("SELECT version FROM blobs WHERE user_id = $1 AND kind = $2")
            .bind(me.user)
            .bind(&kind)
            .fetch_optional(&st.db)
            .await?
        {
            Some(v) => v,
            None => return Err(ApiError(StatusCode::NOT_FOUND, "no_data")),
        };
    if have == Some(version) {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, etag(version))]).into_response());
    }
    let (version, data): (i64, Vec<u8>) =
        sqlx::query_as("SELECT version, data FROM blobs WHERE user_id = $1 AND kind = $2")
            .bind(me.user)
            .bind(&kind)
            .fetch_one(&st.db)
            .await?;
    Ok((
        [
            (header::ETAG, etag(version)),
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            ),
        ],
        data,
    )
        .into_response())
}

async fn delete_blob(
    State(st): State<AppState>,
    me: Authed,
    Path(kind): Path<String>,
) -> ApiResult<StatusCode> {
    check_kind(&kind)?;
    sqlx::query("DELETE FROM blobs WHERE user_id = $1 AND kind = $2")
        .bind(me.user)
        .bind(&kind)
        .execute(&st.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn put_blob(
    State(st): State<AppState>,
    me: Authed,
    Path(kind): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> ApiResult<Response> {
    check_kind(&kind)?;
    if body.len() > MAX_BLOB {
        return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, "too_large"));
    }
    let expected = parse_tag(headers.get(header::IF_MATCH)).ok_or(ApiError(
        StatusCode::PRECONDITION_REQUIRED,
        "if_match_required",
    ))?;
    let t = now();
    let res = if expected == 0 {
        sqlx::query(
            "INSERT INTO blobs (user_id, kind, version, data, updated_at) VALUES ($1, $2, 1, $3, $4)
             ON CONFLICT (user_id, kind) DO NOTHING",
        )
        .bind(me.user)
        .bind(&kind)
        .bind(body.as_ref())
        .bind(t)
        .execute(&st.db)
        .await?
    } else {
        sqlx::query(
            "UPDATE blobs SET data = $3, version = version + 1, updated_at = $4
             WHERE user_id = $1 AND kind = $2 AND version = $5",
        )
        .bind(me.user)
        .bind(&kind)
        .bind(body.as_ref())
        .bind(t)
        .bind(expected)
        .execute(&st.db)
        .await?
    };
    if res.rows_affected() != 1 {
        return Err(ApiError(
            StatusCode::PRECONDITION_FAILED,
            "changed_elsewhere",
        ));
    }
    let version = expected + 1;
    Ok((
        [(header::ETAG, etag(version))],
        Json(json!({ "version": version })),
    )
        .into_response())
}

// ---------- devices and account ----------

async fn list_devices(
    State(st): State<AppState>,
    me: Authed,
) -> ApiResult<Json<serde_json::Value>> {
    let rows: Vec<(i64, String, i64, i64)> = sqlx::query_as(
        "SELECT id, name, created_at, last_seen FROM devices WHERE user_id = $1 ORDER BY id",
    )
    .bind(me.user)
    .fetch_all(&st.db)
    .await?;
    let list: Vec<_> = rows
        .into_iter()
        .map(|(id, name, created, seen)| {
            json!({ "id": id, "name": name, "created_at": created, "last_seen": seen, "this_device": id == me.device })
        })
        .collect();
    Ok(Json(json!({ "devices": list })))
}

async fn remove_device(
    State(st): State<AppState>,
    me: Authed,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let res = sqlx::query("DELETE FROM devices WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(me.user)
        .execute(&st.db)
        .await?;
    if res.rows_affected() == 1 {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError(StatusCode::NOT_FOUND, "no_such_device"))
    }
}

async fn account_info(
    State(st): State<AppState>,
    me: Authed,
) -> ApiResult<Json<serde_json::Value>> {
    let (email, created): (String, i64) =
        sqlx::query_as("SELECT email, created_at FROM users WHERE id = $1")
            .bind(me.user)
            .fetch_one(&st.db)
            .await?;
    Ok(Json(json!({ "email": email, "created_at": created })))
}

/// Everything held about the account (blobs stay encrypted).
async fn export_account(
    State(st): State<AppState>,
    me: Authed,
) -> ApiResult<Json<serde_json::Value>> {
    let Json(account) = account_info(State(st.clone()), me).await?;
    let blobs: Vec<(String, i64, Vec<u8>, i64)> = sqlx::query_as(
        "SELECT kind, version, data, updated_at FROM blobs WHERE user_id = $1 ORDER BY kind",
    )
    .bind(me.user)
    .fetch_all(&st.db)
    .await?;
    let b64 = base64::engine::general_purpose::STANDARD;
    let blobs: Vec<_> = blobs
        .into_iter()
        .map(|(kind, version, data, at)| {
            json!({ "kind": kind, "version": version, "updated_at": at, "data_base64": b64.encode(data) })
        })
        .collect();
    let Json(devices) = list_devices(State(st), me).await?;
    Ok(Json(
        json!({ "account": account, "devices": devices["devices"], "blobs": blobs }),
    ))
}

/// Delete the account and everything stored for it, now.
async fn delete_account(State(st): State<AppState>, me: Authed) -> ApiResult<StatusCode> {
    let (email,): (String,) = sqlx::query_as("SELECT email FROM users WHERE id = $1")
        .bind(me.user)
        .fetch_one(&st.db)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(me.user)
        .execute(&st.db)
        .await?;
    sqlx::query("DELETE FROM login_codes WHERE email = $1")
        .bind(email)
        .execute(&st.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails() {
        assert_eq!(normalize_email(" A@B.co ").ok().as_deref(), Some("a@b.co"));
        assert!(normalize_email("nope").is_err());
        assert!(normalize_email("a@b").is_err());
        assert!(normalize_email("a b@c.d").is_err());
    }

    #[test]
    fn codes() {
        assert_eq!(random_hex(32).len(), 64);
        assert_eq!(parse_tag(Some(&HeaderValue::from_static("\"7\""))), Some(7));
        assert_eq!(
            parse_tag(Some(&HeaderValue::from_static("W/\"3\""))),
            Some(3)
        );
    }
}

// ---------- crash reports ----------

const CRASH_MAX: usize = 256 * 1024;
const CRASH_KEEP: i64 = 30 * 24 * 3600;
const CRASH_PER_HOUR: i64 = 20;
/// No 0/O/1/I, so a code read off a TV is typed back right.
const CRASH_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

#[derive(Deserialize)]
struct CrashSend {
    text: String,
}

async fn crash_send(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CrashSend>,
) -> ApiResult<Json<serde_json::Value>> {
    if req.text.trim().is_empty() || req.text.len() > CRASH_MAX {
        return Err(ApiError(StatusCode::BAD_REQUEST, "bad_report"));
    }
    let t = now();
    sqlx::query("DELETE FROM crash_reports WHERE created_at < $1")
        .bind(t - CRASH_KEEP)
        .execute(&st.db)
        .await?;
    // Rate limit per address, counted from the reports themselves.
    let ip = client_ip(&headers);
    let recent: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM crash_reports WHERE created_at > $1 AND body LIKE $2",
    )
    .bind(t - 3600)
    .bind(format!("From: {ip}\n%"))
    .fetch_one(&st.db)
    .await?;
    if recent >= CRASH_PER_HOUR {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too_many"));
    }
    let body = format!("From: {ip}\n{}", req.text);
    for _ in 0..10 {
        let code: String = (0..8)
            .map(|_| CRASH_ALPHABET[rand::rng().random_range(0..CRASH_ALPHABET.len())] as char)
            .collect();
        let res = sqlx::query(
            "INSERT INTO crash_reports (code, created_at, body) VALUES ($1, $2, $3)
             ON CONFLICT (code) DO NOTHING",
        )
        .bind(&code)
        .bind(t)
        .bind(&body)
        .execute(&st.db)
        .await?;
        if res.rows_affected() == 1 {
            return Ok(Json(json!({ "code": code })));
        }
    }
    Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, "try_again"))
}

async fn crash_get(State(st): State<AppState>, Path(code): Path<String>) -> ApiResult<Response> {
    let body: Option<String> =
        sqlx::query_scalar("SELECT body FROM crash_reports WHERE code = $1 AND created_at > $2")
            .bind(code.trim().to_ascii_uppercase())
            .bind(now() - CRASH_KEEP)
            .fetch_optional(&st.db)
            .await?;
    let Some(body) = body else {
        return Err(ApiError(StatusCode::NOT_FOUND, "not_found"));
    };
    // The sender's address stays on the server.
    let text = body
        .split_once('\n')
        .map_or(body.as_str(), |(_, t)| t)
        .to_owned();
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response())
}
