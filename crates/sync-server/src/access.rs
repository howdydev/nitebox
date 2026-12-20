//! Who may use this server.
//!
//! The hosted server is open to everyone. A self-hosted server can set:
//! - `NITEBOX_ACCESS_CODE`: every request must carry the code, either in
//!   the `X-Nitebox-Access` header or as a `/k/<code>/` path prefix (used
//!   by the built-in catalog, whose add-on URLs can't carry headers).
//!   Without it the server answers 401 `access_code`. Only `/healthz`,
//!   `/`, `/privacy` and `/v1/info` stay open.
//! - `NITEBOX_SIGNUPS=closed`: nobody can create new accounts (existing
//!   ones keep working). Default `open`.
//!
//! The data is end-to-end encrypted either way; the code only decides who
//! can reach the server at all.

use axum::Json;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::AppState;

pub const HEADER: &str = "x-nitebox-access";

#[derive(Debug, Default)]
pub struct Access {
    code: Option<String>,
    pub signups: bool,
}

impl Access {
    pub fn from_env() -> Self {
        let code = std::env::var("NITEBOX_ACCESS_CODE")
            .ok()
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty());
        let signups = !matches!(
            std::env::var("NITEBOX_SIGNUPS")
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "closed" | "off" | "false" | "0" | "no"
        );
        if code.is_some() {
            tracing::info!("access code required");
        }
        if !signups {
            tracing::info!("sign-ups closed");
        }
        Self { code, signups }
    }

    #[cfg(test)]
    pub fn new(code: Option<&str>, signups: bool) -> Self {
        Self {
            code: code.map(str::to_owned),
            signups,
        }
    }

    pub fn needs_code(&self) -> bool {
        self.code.is_some()
    }

    /// Whether `given` is the code (compared as hashes, so the time taken
    /// says nothing about the code).
    pub fn matches(&self, given: &str) -> bool {
        match &self.code {
            None => true,
            Some(code) => {
                Sha256::digest(code.as_bytes()) == Sha256::digest(given.trim().as_bytes())
            }
        }
    }
}

/// Paths that work without the code.
fn open_path(path: &str) -> bool {
    matches!(path, "/" | "/healthz" | "/privacy" | "/v1/info")
}

/// Split `/k/<code>/rest` into the decoded code and `/rest`.
fn split_prefix(path: &str) -> Option<(String, String)> {
    let rest = path.strip_prefix("/k/")?;
    let (code, tail) = rest.split_once('/').unwrap_or((rest, ""));
    Some((percent_decode(code), format!("/{tail}")))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 <= b.len() - 1
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn header_code(headers: &HeaderMap) -> Option<&str> {
    headers.get(HEADER).and_then(|v| v.to_str().ok())
}

fn denied() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "access_code" })),
    )
        .into_response()
}

/// Runs before routing: checks the code and strips a `/k/<code>/` prefix.
pub async fn gate(State(st): State<AppState>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_owned();
    let mut ok = !st.access.needs_code()
        || open_path(&path)
        || header_code(req.headers()).is_some_and(|c| st.access.matches(c));
    if let Some((code, rest)) = split_prefix(&path) {
        ok = ok || st.access.matches(&code);
        let pq = match req.uri().query() {
            Some(q) => format!("{rest}?{q}"),
            None => rest,
        };
        match pq.parse::<Uri>() {
            Ok(uri) => *req.uri_mut() = uri,
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        }
    }
    if !ok {
        return denied();
    }
    next.run(req).await
}

/// `GET /v1/info`: what this server needs, so the app can check an address
/// and an access code before signing in. `code_ok` says whether the code
/// sent in the header (if any) is right.
pub async fn info(State(st): State<AppState>, headers: HeaderMap) -> Json<serde_json::Value> {
    let code_ok = !st.access.needs_code() || header_code(&headers).is_some_and(|c| st.access.matches(c));
    Json(json!({
        "name": "nitebox-sync",
        "version": env!("CARGO_PKG_VERSION"),
        "access_code": st.access.needs_code(),
        "code_ok": code_ok,
        "signups": st.access.signups,
        "catalog": st.tmdb.enabled(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix() {
        assert_eq!(
            split_prefix("/k/ab%20c/tmdb/manifest.json"),
            Some(("ab c".into(), "/tmdb/manifest.json".into()))
        );
        assert_eq!(split_prefix("/k/x"), Some(("x".into(), "/".into())));
        assert_eq!(split_prefix("/tmdb/manifest.json"), None);
    }

    #[test]
    fn code() {
        let a = Access::new(Some("secret"), true);
        assert!(a.matches("secret"));
        assert!(a.matches(" secret "));
        assert!(!a.matches("Secret"));
        assert!(Access::new(None, true).matches("anything"));
    }
}
