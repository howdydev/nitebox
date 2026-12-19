//! Optional metadata enrichment on top of add-on metadata.
//!
//! Add-ons such as Cinemeta give a title, poster, description and episode
//! list. This crate adds what they lack, from services the user opts into
//! by entering their own API key:
//!
//! - **TMDB**: cast with photos, crew, trailers, tagline, better
//!   descriptions, logos and backdrops, certification, studios and similar
//!   titles.
//! - **OMDb**: IMDb, Rotten Tomatoes and Metacritic ratings, awards.
//! - **MDBList**: the same plus Rotten Tomatoes audience score, Letterboxd,
//!   Trakt and more, in one request.
//! - **Fanart.tv**: clear logos (the transparent title art over backdrops).
//!
//! With no keys, [`Enricher::enrich`] returns an empty [`Enrichment`]
//! without any request. Every provider is independent: one failing or
//! missing never hides what the others returned. Responses are cached on
//! disk ([`cache`]) so reopening a title is instant and quota-friendly.

pub mod cache;
pub mod fanart;
pub mod mdblist;
pub mod omdb;
pub mod tmdb;
pub mod trailer;
pub mod youtube;

use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use cache::MetaCache;
pub use trailer::{TrailerPlan, find_ytdlp, plan_trailer};

/// An enrichment service the user can enable with their own key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Provider {
    Tmdb,
    Omdb,
    MdbList,
    FanartTv,
}

impl Provider {
    pub const ALL: [Self; 4] = [Self::Tmdb, Self::Omdb, Self::MdbList, Self::FanartTv];

    /// Stable id, used for credential and cache keys.
    pub fn id(self) -> &'static str {
        match self {
            Self::Tmdb => "tmdb",
            Self::Omdb => "omdb",
            Self::MdbList => "mdblist",
            Self::FanartTv => "fanart",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Tmdb => "TMDB",
            Self::Omdb => "OMDb",
            Self::MdbList => "MDBList",
            Self::FanartTv => "Fanart.tv",
        }
    }

    /// What enabling it adds, for the Settings screen.
    pub fn blurb(self) -> &'static str {
        match self {
            Self::Tmdb => {
                "Cast and crew with photos, trailers, logos, backdrops and similar titles"
            }
            Self::Omdb => "IMDb, Rotten Tomatoes and Metacritic ratings, awards",
            Self::MdbList => {
                "IMDb, Rotten Tomatoes (critics and audience), Metacritic, Letterboxd and Trakt ratings"
            }
            Self::FanartTv => "High-quality title logos and extra artwork",
        }
    }

    /// Where the user gets a free key.
    pub fn signup_url(self) -> &'static str {
        match self {
            Self::Tmdb => "https://www.themoviedb.org/settings/api",
            Self::Omdb => "https://www.omdbapi.com/apikey.aspx",
            Self::MdbList => "https://mdblist.com/preferences/",
            Self::FanartTv => "https://fanart.tv/get-an-api-key/",
        }
    }
}

/// The user's keys. `None` or blank disables that provider.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keys {
    pub tmdb: Option<String>,
    pub omdb: Option<String>,
    pub mdblist: Option<String>,
    pub fanart: Option<String>,
}

impl Keys {
    pub fn get(&self, p: Provider) -> Option<&str> {
        let k = match p {
            Provider::Tmdb => &self.tmdb,
            Provider::Omdb => &self.omdb,
            Provider::MdbList => &self.mdblist,
            Provider::FanartTv => &self.fanart,
        };
        k.as_deref().map(str::trim).filter(|k| !k.is_empty())
    }

    pub fn set(&mut self, p: Provider, key: Option<String>) {
        let key = key.map(|k| k.trim().to_owned()).filter(|k| !k.is_empty());
        match p {
            Provider::Tmdb => self.tmdb = key,
            Provider::Omdb => self.omdb = key,
            Provider::MdbList => self.mdblist = key,
            Provider::FanartTv => self.fanart = key,
        }
    }

    pub fn any(&self) -> bool {
        Provider::ALL.iter().any(|&p| self.get(p).is_some())
    }
}

/// Base URLs, overridable for tests.
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub tmdb: String,
    pub tmdb_images: String,
    pub omdb: String,
    pub mdblist: String,
    pub fanart: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            tmdb: tmdb::DEFAULT_BASE.into(),
            tmdb_images: tmdb::IMAGE_BASE.into(),
            omdb: omdb::DEFAULT_BASE.into(),
            mdblist: mdblist::DEFAULT_BASE.into(),
            fanart: fanart::DEFAULT_BASE.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaKind {
    Movie,
    Series,
}

impl MediaKind {
    /// From a Stremio type (`movie`, `series`, `anime`...). Unknown types
    /// are not enriched.
    pub fn from_stremio(type_: &str) -> Option<Self> {
        match type_ {
            "movie" => Some(Self::Movie),
            "series" | "tv" | "anime" => Some(Self::Series),
            _ => None,
        }
    }

    pub fn stremio_type(self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Series => "series",
        }
    }
}

/// What to enrich: at least one id. Add-on meta ids are usually IMDb
/// (`tt0111161`), sometimes `tmdb:603`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Request {
    pub kind: MediaKind,
    pub imdb_id: Option<String>,
    pub tmdb_id: Option<u64>,
}

impl Request {
    /// Build from a Stremio meta type and id. Episode ids
    /// (`tt0903747:1:2`) map to their series.
    pub fn from_stremio(type_: &str, id: &str) -> Option<Self> {
        let kind = MediaKind::from_stremio(type_)?;
        let base = id.split(':').next().unwrap_or(id);
        if base.starts_with("tt") && base.len() > 2 && base[2..].bytes().all(|b| b.is_ascii_digit())
        {
            return Some(Self {
                kind,
                imdb_id: Some(base.to_owned()),
                tmdb_id: None,
            });
        }
        if let Some(rest) = id.strip_prefix("tmdb:") {
            let n = rest.split(':').next()?.parse().ok()?;
            return Some(Self {
                kind,
                imdb_id: None,
                tmdb_id: Some(n),
            });
        }
        None
    }

    fn cache_id(&self) -> String {
        match (&self.imdb_id, self.tmdb_id) {
            (Some(i), _) => i.clone(),
            (None, Some(t)) => format!("tmdb{t}"),
            (None, None) => "none".into(),
        }
    }
}

/// Where a rating comes from, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RatingSource {
    Imdb,
    RottenTomatoes,
    RottenTomatoesAudience,
    Metacritic,
    Letterboxd,
    Tmdb,
    Trakt,
    MyAnimeList,
}

impl RatingSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Imdb => "IMDb",
            Self::RottenTomatoes => "Rotten Tomatoes",
            Self::RottenTomatoesAudience => "Audience",
            Self::Metacritic => "Metacritic",
            Self::Letterboxd => "Letterboxd",
            Self::Tmdb => "TMDB",
            Self::Trakt => "Trakt",
            Self::MyAnimeList => "MyAnimeList",
        }
    }

    /// Short id for UI badge styling.
    pub fn id(self) -> &'static str {
        match self {
            Self::Imdb => "imdb",
            Self::RottenTomatoes => "rt",
            Self::RottenTomatoesAudience => "rt-audience",
            Self::Metacritic => "metacritic",
            Self::Letterboxd => "letterboxd",
            Self::Tmdb => "tmdb",
            Self::Trakt => "trakt",
            Self::MyAnimeList => "mal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rating {
    pub source: RatingSource,
    /// As the source shows it: `8.4`, `94%`, `77`, `3.9`.
    pub display: String,
    /// Normalised to 0..=100, for colouring (fresh/rotten, green/red).
    pub score: Option<u8>,
    pub votes: Option<u64>,
    pub url: Option<String>,
}

impl Rating {
    /// Rotten Tomatoes "fresh" (60% and up).
    pub fn is_fresh(&self) -> Option<bool> {
        matches!(
            self.source,
            RatingSource::RottenTomatoes | RatingSource::RottenTomatoesAudience
        )
        .then(|| self.score.map(|s| s >= 60))
        .flatten()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastMember {
    pub name: String,
    pub character: Option<String>,
    /// Profile photo URL.
    pub photo: Option<String>,
    pub tmdb_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrewMember {
    pub name: String,
    /// `Director`, `Writer`, `Creator`, `Screenplay`...
    pub job: String,
    pub photo: Option<String>,
    pub tmdb_id: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoSite {
    YouTube,
    Vimeo,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trailer {
    pub name: String,
    pub site: VideoSite,
    /// Site video id (YouTube `v=`).
    pub key: String,
    /// `Trailer`, `Teaser`, `Clip`...
    pub kind: String,
    pub official: bool,
    pub language: Option<String>,
}

impl Trailer {
    pub fn watch_url(&self) -> Option<String> {
        match self.site {
            VideoSite::YouTube => Some(format!("https://www.youtube.com/watch?v={}", self.key)),
            VideoSite::Vimeo => Some(format!("https://vimeo.com/{}", self.key)),
            VideoSite::Other => None,
        }
    }

    /// Thumbnail to show on the trailer card.
    pub fn thumbnail(&self) -> Option<String> {
        match self.site {
            VideoSite::YouTube => {
                Some(format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", self.key))
            }
            _ => None,
        }
    }
}

/// A related title. TMDB does not give IMDb ids in lists, so opening one
/// needs [`Enricher::imdb_id`] first (add-ons key on IMDb ids).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimilarTitle {
    pub tmdb_id: u64,
    pub kind: MediaKind,
    pub name: String,
    pub year: Option<String>,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
}

/// Everything the enabled providers found. Empty fields mean "unknown";
/// the UI falls back to the add-on's meta for each.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Enrichment {
    pub imdb_id: Option<String>,
    pub tmdb_id: Option<u64>,
    pub title: Option<String>,
    pub tagline: Option<String>,
    pub overview: Option<String>,
    pub genres: Vec<String>,
    pub runtime_minutes: Option<u32>,
    pub release_date: Option<String>,
    /// Age rating, e.g. `PG-13`, `TV-MA`.
    pub certification: Option<String>,
    /// `Released`, `Returning Series`, `Ended`...
    pub status: Option<String>,
    /// Studios for films, networks for series.
    pub studios: Vec<String>,
    pub awards: Option<String>,
    pub ratings: Vec<Rating>,
    pub cast: Vec<CastMember>,
    pub crew: Vec<CrewMember>,
    pub trailers: Vec<Trailer>,
    pub logo: Option<String>,
    pub backdrops: Vec<String>,
    pub similar: Vec<SimilarTitle>,
    /// Providers that failed this time (key rejected, network...), for a
    /// quiet hint in Settings. Never shown on the detail page.
    #[serde(skip)]
    pub errors: Vec<(Provider, String)>,
}

impl Enrichment {
    /// Nothing beyond the ids the request already had.
    pub fn is_empty(&self) -> bool {
        *self
            == Self {
                imdb_id: self.imdb_id.clone(),
                tmdb_id: self.tmdb_id,
                errors: self.errors.clone(),
                ..Self::default()
            }
    }

    pub fn rating(&self, source: RatingSource) -> Option<&Rating> {
        self.ratings.iter().find(|r| r.source == source)
    }

    /// Directors (films) or creators (series), for "Directed by".
    pub fn directors(&self) -> impl Iterator<Item = &CrewMember> {
        self.crew
            .iter()
            .filter(|c| c.job == "Director" || c.job == "Creator")
    }

    /// The trailer to play first: official YouTube trailers in the
    /// preferred language, then teasers.
    pub fn best_trailer(&self) -> Option<&Trailer> {
        self.trailers.first()
    }

    /// Add a rating unless one from that source is already there (the
    /// first provider to answer wins, so call in priority order).
    pub(crate) fn add_rating(&mut self, r: Rating) {
        if self.rating(r.source).is_none() {
            self.ratings.push(r);
        }
    }

    fn finish(&mut self) {
        self.ratings.sort_by_key(|r| r.source);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MetaError {
    #[error("{0} rejected the API key")]
    InvalidKey(&'static str),
    #[error("{0}: not found")]
    NotFound(&'static str),
    #[error("{0} rate limit reached")]
    RateLimited(&'static str),
    #[error("{0} answered {1}")]
    Status(&'static str, u16),
    #[error("http error: {0}")]
    Http(String),
    #[error("unexpected response: {0}")]
    Decode(String),
}

impl From<reqwest::Error> for MetaError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_decode() {
            Self::Decode(e.to_string())
        } else {
            Self::Http(e.to_string())
        }
    }
}

pub(crate) fn status_error(provider: Provider, status: reqwest::StatusCode) -> MetaError {
    match status.as_u16() {
        401 | 403 => MetaError::InvalidKey(provider.name()),
        404 => MetaError::NotFound(provider.name()),
        429 => MetaError::RateLimited(provider.name()),
        s => MetaError::Status(provider.name(), s),
    }
}

/// Cache lifetimes per provider.
#[derive(Debug, Clone)]
pub struct Ttls {
    pub tmdb: Duration,
    pub omdb: Duration,
    pub mdblist: Duration,
    pub fanart: Duration,
    /// For "not found" answers, so missing titles are retried now and then.
    pub not_found: Duration,
}

impl Default for Ttls {
    fn default() -> Self {
        const DAY: u64 = 24 * 60 * 60;
        Self {
            tmdb: Duration::from_secs(7 * DAY),
            omdb: Duration::from_secs(3 * DAY),
            mdblist: Duration::from_secs(DAY),
            fanart: Duration::from_secs(14 * DAY),
            not_found: Duration::from_secs(DAY),
        }
    }
}

/// Fetches and merges enrichment from the enabled providers.
#[derive(Clone)]
pub struct Enricher {
    inner: Arc<Inner>,
}

struct Inner {
    http: reqwest::Client,
    keys: RwLock<Keys>,
    endpoints: Endpoints,
    cache: Option<MetaCache>,
    ttls: Ttls,
    /// TMDB language, e.g. `en-US`.
    language: RwLock<String>,
}

impl std::fmt::Debug for Enricher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Enricher { .. }")
    }
}

impl Enricher {
    /// `cache_dir: None` disables the disk cache (tests).
    pub fn new(keys: Keys, cache_dir: Option<PathBuf>) -> Self {
        Self::with_endpoints(keys, cache_dir, Endpoints::default())
    }

    pub fn with_endpoints(keys: Keys, cache_dir: Option<PathBuf>, endpoints: Endpoints) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("mp-meta/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_default();
        Self {
            inner: Arc::new(Inner {
                http,
                keys: RwLock::new(keys),
                endpoints,
                cache: cache_dir.map(MetaCache::new),
                ttls: Ttls::default(),
                language: RwLock::new("en-US".into()),
            }),
        }
    }

    pub fn keys(&self) -> Keys {
        self.inner
            .keys
            .read()
            .map(|k| k.clone())
            .unwrap_or_default()
    }

    /// Replace the keys (after the user edits them in Settings).
    pub fn set_keys(&self, keys: Keys) {
        if let Ok(mut k) = self.inner.keys.write() {
            *k = keys;
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.keys().any()
    }

    /// Preferred language as BCP 47 (`en-US`, `de-DE`, or just `fr`).
    pub fn set_language(&self, lang: &str) {
        if let Ok(mut l) = self.inner.language.write() {
            *l = lang.to_owned();
        }
    }

    fn language(&self) -> String {
        self.inner
            .language
            .read()
            .map(|l| l.clone())
            .unwrap_or_else(|_| "en-US".into())
    }

    pub fn cache(&self) -> Option<&MetaCache> {
        self.inner.cache.as_ref()
    }

    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.inner.http
    }

    pub(crate) fn endpoints(&self) -> &Endpoints {
        &self.inner.endpoints
    }

    /// Everything the enabled providers know about a title. Never fails:
    /// provider errors are listed in [`Enrichment::errors`].
    pub async fn enrich(&self, req: &Request) -> Enrichment {
        let keys = self.keys();
        let lang = self.language();
        let mut out = Enrichment {
            imdb_id: req.imdb_id.clone(),
            tmdb_id: req.tmdb_id,
            ..Enrichment::default()
        };
        if !keys.any() {
            return out;
        }

        // TMDB first: it maps ids (IMDb <-> TMDB <-> TVDB) for the rest.
        let mut tvdb_id = None;
        if let Some(key) = keys.get(Provider::Tmdb) {
            match self
                .cached(
                    Provider::Tmdb,
                    &format!("{}:{lang}", req.cache_id()),
                    req.kind,
                    || tmdb::fetch(self, key, req, &lang),
                )
                .await
            {
                Ok(Some(v)) => {
                    tvdb_id = tmdb::apply(
                        &v,
                        req.kind,
                        &self.inner.endpoints.tmdb_images,
                        &lang,
                        &mut out,
                    );
                }
                Ok(None) => {}
                Err(e) => out.errors.push((Provider::Tmdb, e.to_string())),
            }
        }

        let imdb = out.imdb_id.clone();
        let mdb = async {
            let (Some(key), Some(id)) = (keys.get(Provider::MdbList), imdb.as_deref()) else {
                return None;
            };
            Some(
                self.cached(Provider::MdbList, id, req.kind, || {
                    mdblist::fetch(self, key, id, req.kind)
                })
                .await,
            )
        };
        let omdb = async {
            let (Some(key), Some(id)) = (keys.get(Provider::Omdb), imdb.as_deref()) else {
                return None;
            };
            Some(
                self.cached(Provider::Omdb, id, req.kind, || omdb::fetch(self, key, id))
                    .await,
            )
        };
        let fanart_id = match req.kind {
            MediaKind::Movie => out.tmdb_id.map(|t| t.to_string()).or_else(|| imdb.clone()),
            MediaKind::Series => tvdb_id.map(|t| t.to_string()),
        };
        let fan = async {
            let (Some(key), Some(id)) = (keys.get(Provider::FanartTv), fanart_id.as_deref()) else {
                return None;
            };
            Some(
                self.cached(Provider::FanartTv, id, req.kind, || {
                    fanart::fetch(self, key, id, req.kind)
                })
                .await,
            )
        };
        let (mdb, omdb, fan) = tokio::join!(mdb, omdb, fan);

        // MDBList covers more sources, so it goes first; OMDb fills gaps.
        match mdb {
            Some(Ok(Some(v))) => mdblist::apply(&v, &mut out),
            Some(Err(e)) => out.errors.push((Provider::MdbList, e.to_string())),
            _ => {}
        }
        match omdb {
            Some(Ok(Some(v))) => omdb::apply(&v, &mut out),
            Some(Err(e)) => out.errors.push((Provider::Omdb, e.to_string())),
            _ => {}
        }
        match fan {
            Some(Ok(Some(v))) => fanart::apply(&v, req.kind, &lang, &mut out),
            Some(Err(e)) => out.errors.push((Provider::FanartTv, e.to_string())),
            _ => {}
        }
        out.finish();
        out
    }

    /// IMDb id for a TMDB title (to open a [`SimilarTitle`] with add-ons).
    pub async fn imdb_id(
        &self,
        kind: MediaKind,
        tmdb_id: u64,
    ) -> Result<Option<String>, MetaError> {
        let keys = self.keys();
        let Some(key) = keys.get(Provider::Tmdb) else {
            return Ok(None);
        };
        let v = self
            .cached(Provider::Tmdb, &format!("ext:{tmdb_id}"), kind, || {
                tmdb::external_ids(self, key, kind, tmdb_id)
            })
            .await?;
        Ok(v.and_then(|v| {
            v["imdb_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        }))
    }

    /// Check a key before saving it: one cheap request.
    pub async fn check_key(&self, provider: Provider, key: &str) -> Result<(), MetaError> {
        let key = key.trim();
        if key.is_empty() {
            return Err(MetaError::InvalidKey(provider.name()));
        }
        match provider {
            Provider::Tmdb => tmdb::check_key(self, key).await,
            Provider::Omdb => omdb::check_key(self, key).await,
            Provider::MdbList => mdblist::check_key(self, key).await,
            Provider::FanartTv => fanart::check_key(self, key).await,
        }
    }

    /// Serve from cache when fresh; otherwise fetch, store, and fall back
    /// to a stale entry if the fetch fails. `Ok(None)` is "not found".
    async fn cached<F, Fut>(
        &self,
        provider: Provider,
        id: &str,
        kind: MediaKind,
        fetch: F,
    ) -> Result<Option<serde_json::Value>, MetaError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Option<serde_json::Value>, MetaError>>,
    {
        let key = format!("{}:{}:{id}", provider.id(), kind.stremio_type());
        let ttl = match provider {
            Provider::Tmdb => self.inner.ttls.tmdb,
            Provider::Omdb => self.inner.ttls.omdb,
            Provider::MdbList => self.inner.ttls.mdblist,
            Provider::FanartTv => self.inner.ttls.fanart,
        };
        let cache = self.inner.cache.as_ref();
        let stale = match cache.and_then(|c| c.load(&key)) {
            Some(e) if e.is_fresh(cache::unix_now(), ttl, self.inner.ttls.not_found) => {
                return Ok(e.body);
            }
            other => other,
        };
        match fetch().await {
            Ok(v) => {
                if let Some(c) = cache {
                    c.store(&key, v.clone());
                }
                Ok(v)
            }
            // A bad key must surface, not hide behind old data.
            Err(e @ MetaError::InvalidKey(_)) => Err(e),
            Err(e) => match stale {
                Some(s) => {
                    tracing::debug!(provider = provider.id(), error = %e, "serving stale metadata");
                    Ok(s.body)
                }
                None => Err(e),
            },
        }
    }
}

/// Parse a leading number from strings like `8.4/10`, `94%`, `1,234,567`.
pub(crate) fn parse_number(s: &str) -> Option<f64> {
    let cleaned: String = s
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
        .filter(|c| *c != ',')
        .collect();
    cleaned.parse().ok()
}

pub(crate) fn clamp_score(v: f64) -> Option<u8> {
    v.is_finite().then(|| v.round().clamp(0.0, 100.0) as u8)
}

/// Year from a date like `2010-07-15`.
pub(crate) fn year_of(date: Option<&str>) -> Option<String> {
    let d = date?;
    (d.len() >= 4 && d[..4].bytes().all(|b| b.is_ascii_digit())).then(|| d[..4].to_owned())
}

#[cfg(test)]
mod tests;
