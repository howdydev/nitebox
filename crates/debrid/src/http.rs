//! Small helpers shared by the provider clients.

use std::future::Future;
use std::time::Duration;

use reqwest::{RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;

use crate::{DebridError, ResolveOptions};

/// A raw response: status plus body, already read.
pub(crate) struct Raw {
    pub status: StatusCode,
    pub body: Vec<u8>,
}

impl Raw {
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, DebridError> {
        serde_json::from_slice(&self.body).map_err(|e| {
            let snippet: String = String::from_utf8_lossy(&self.body)
                .chars()
                .take(200)
                .collect();
            DebridError::Decode(format!("{e} in {snippet:?}"))
        })
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Send a request and read the body. Turns transport failures into
/// [`DebridError::Http`] and HTTP 429 into [`DebridError::RateLimited`].
pub(crate) async fn send(req: RequestBuilder) -> Result<Raw, DebridError> {
    let resp = req.send().await?;
    let status = resp.status();
    if status == StatusCode::TOO_MANY_REQUESTS {
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        return Err(DebridError::RateLimited { retry_after });
    }
    let body = resp.bytes().await?.to_vec();
    Ok(Raw { status, body })
}

/// Call `step` until it yields a value, sleeping `poll_interval` between
/// attempts. After `opts.max_wait` it gives up with
/// [`DebridError::NotReady`], carrying the last reported progress.
pub(crate) async fn poll<T, F, Fut>(opts: &ResolveOptions, mut step: F) -> Result<T, DebridError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Poll<T>, DebridError>>,
{
    let deadline = tokio::time::Instant::now() + opts.max_wait;
    loop {
        let progress = match step().await? {
            Poll::Ready(v) => return Ok(v),
            Poll::Pending { progress } => progress,
        };
        if tokio::time::Instant::now() + opts.poll_interval > deadline {
            return Err(DebridError::NotReady { progress });
        }
        tokio::time::sleep(opts.poll_interval).await;
    }
}

pub(crate) enum Poll<T> {
    Ready(T),
    Pending { progress: Option<f32> },
}

/// Normalize a base URL so joining with `/path` works.
pub(crate) fn trim_base(base: impl Into<String>) -> String {
    let mut b = base.into();
    while b.ends_with('/') {
        b.pop();
    }
    b
}
