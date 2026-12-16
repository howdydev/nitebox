//! A small local HTTP server that mpv (or any player) can open. It serves
//! registered [`StreamSource`]s with full `Range` support, so the player can
//! seek; with torrents, every seek moves the download priority to the new
//! position.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, SeekFrom};
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio_util::io::ReaderStream;

use crate::range::ByteRange;

/// A seekable byte stream.
pub trait ReadSeek: AsyncRead + AsyncSeek + Send + Unpin {}
impl<T: AsyncRead + AsyncSeek + Send + Unpin> ReadSeek for T {}

/// Something the server can stream: a torrent file, or in tests a buffer.
pub trait StreamSource: Send + Sync + 'static {
    fn len(&self) -> u64;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn filename(&self) -> &str;
    /// A fresh reader positioned at 0. Each HTTP request gets its own.
    fn open(&self) -> io::Result<Box<dyn ReadSeek>>;
}

type Sources = Arc<RwLock<HashMap<String, Arc<dyn StreamSource>>>>;

/// Read buffer per request.
const CHUNK: usize = 64 * 1024;

pub struct StreamServer {
    addr: SocketAddr,
    sources: Sources,
    shutdown: Arc<Notify>,
}

impl StreamServer {
    /// Bind (use port 0 for any free port) and serve in the background.
    pub async fn start(bind: SocketAddr) -> io::Result<Self> {
        let listener = TcpListener::bind(bind).await?;
        let addr = listener.local_addr()?;
        let sources: Sources = Arc::default();
        let shutdown = Arc::new(Notify::new());
        let app = Router::new()
            .route("/stream/{token}/{*name}", get(serve).head(serve))
            .with_state(sources.clone());
        let stop = shutdown.clone();
        tokio::spawn(async move {
            let res = axum::serve(listener, app)
                .with_graceful_shutdown(async move { stop.notified().await })
                .await;
            if let Err(e) = res {
                tracing::error!(%e, "stream server stopped");
            }
        });
        tracing::info!(%addr, "stream server listening");
        Ok(Self {
            addr,
            sources,
            shutdown,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Make `source` available; returns its token.
    pub fn register(&self, source: Arc<dyn StreamSource>) -> String {
        let token = new_token();
        self.sources.write().unwrap().insert(token.clone(), source);
        token
    }

    pub fn unregister(&self, token: &str) -> bool {
        self.sources.write().unwrap().remove(token).is_some()
    }

    /// The URL to hand to the player.
    pub fn url(&self, token: &str) -> Option<String> {
        let sources = self.sources.read().unwrap();
        let src = sources.get(token)?;
        Some(format!(
            "http://{}/stream/{token}/{}",
            self.addr,
            encode_segment(src.filename())
        ))
    }

    pub fn shutdown(&self) {
        self.shutdown.notify_one();
    }
}

impl Drop for StreamServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn new_token() -> String {
    // RandomState is seeded from OS randomness; two draws make 128 bits.
    let rs = std::collections::hash_map::RandomState::new();
    let mut a = rs.build_hasher();
    a.write_u64(1);
    let mut b = rs.build_hasher();
    b.write_u64(2);
    format!("{:016x}{:016x}", a.finish(), b.finish())
}

fn encode_segment(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let mut out = String::with_capacity(file.len());
    for b in file.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    if out.is_empty() { "file".into() } else { out }
}

pub(crate) fn content_type(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "mkv" => "video/x-matroska",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mov" => "video/quicktime",
        "ts" | "m2ts" => "video/mp2t",
        "mpg" | "mpeg" => "video/mpeg",
        "ogv" => "video/ogg",
        "srt" => "application/x-subrip",
        "vtt" => "text/vtt",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        _ => "application/octet-stream",
    }
}

async fn serve(
    State(sources): State<Sources>,
    Path((token, _name)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let Some(src) = sources.read().unwrap().get(&token).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let len = src.len();
    let range = ByteRange::parse(
        headers.get(header::RANGE).and_then(|v| v.to_str().ok()),
        len,
    );

    let (status, start, count) = match range {
        ByteRange::Full => (StatusCode::OK, 0, len),
        ByteRange::Partial { start, end } => (StatusCode::PARTIAL_CONTENT, start, end - start + 1),
        ByteRange::Unsatisfiable => {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                .body(Body::empty())
                .unwrap();
        }
    };

    let mut resp = Response::builder()
        .status(status)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, content_type(src.filename()))
        .header(header::CONTENT_LENGTH, count)
        .header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if status == StatusCode::PARTIAL_CONTENT {
        resp = resp.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{len}", start + count - 1),
        );
    }
    if method == Method::HEAD {
        return resp.body(Body::empty()).unwrap();
    }

    let reader = match open_at(&*src, start).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(%e, "could not open stream");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let body = Body::from_stream(ReaderStream::with_capacity(reader.take(count), CHUNK));
    resp.body(body).unwrap()
}

async fn open_at(src: &dyn StreamSource, start: u64) -> io::Result<Box<dyn ReadSeek>> {
    let mut r = src.open()?;
    if start > 0 {
        r.seek(SeekFrom::Start(start)).await?;
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_names() {
        assert_eq!(
            encode_segment("Big Buck Bunny/bbb [1080p].mp4"),
            "bbb%20%5B1080p%5D.mp4"
        );
        assert_eq!(encode_segment(""), "file");
    }

    #[test]
    fn tokens_are_unique() {
        assert_ne!(new_token(), new_token());
        assert_eq!(new_token().len(), 32);
    }

    #[test]
    fn content_types() {
        assert_eq!(content_type("a.MKV"), "video/x-matroska");
        assert_eq!(content_type("noext"), "application/octet-stream");
    }
}
