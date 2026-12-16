//! Fanart.tv API v3 (<https://fanart.tv/api-docs/>): curated HD clear
//! logos. Films are looked up by TMDB or IMDb id, series by TVDB id (which
//! comes from TMDB, so series logos need a TMDB key too).
//!
//! When enabled, its logo replaces TMDB's: these are hand-picked and
//! consistently high resolution.

use serde_json::Value;

use crate::{Enricher, Enrichment, MediaKind, MetaError, Provider, status_error};

pub const DEFAULT_BASE: &str = "https://webservice.fanart.tv/v3";

async fn get(e: &Enricher, key: &str, path: &str) -> Result<Option<Value>, MetaError> {
    let resp = e
        .http()
        .get(format!("{}{path}", e.endpoints().fanart))
        .query(&[("api_key", key)])
        .send()
        .await?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(status_error(Provider::FanartTv, status));
    }
    let v: Value = resp.json().await?;
    if v["status"] == "error" {
        return Ok(None);
    }
    Ok(Some(v))
}

pub(crate) async fn fetch(
    e: &Enricher,
    key: &str,
    id: &str,
    kind: MediaKind,
) -> Result<Option<Value>, MetaError> {
    let k = match kind {
        MediaKind::Movie => "movies",
        MediaKind::Series => "tv",
    };
    get(e, key, &format!("/{k}/{id}")).await
}

pub(crate) async fn check_key(e: &Enricher, key: &str) -> Result<(), MetaError> {
    // The Matrix: always present.
    get(e, key, "/movies/603").await.map(|_| ())
}

pub(crate) fn apply(v: &Value, kind: MediaKind, lang: &str, out: &mut Enrichment) {
    let lists: &[&str] = match kind {
        MediaKind::Movie => &["hdmovielogo", "movielogo"],
        MediaKind::Series => &["hdtvlogo", "clearlogo"],
    };
    let l2 = lang.split(['-', '_']).next().unwrap_or("en");
    let mut best: Option<(u8, u64, &str)> = None;
    for (tier, list) in lists.iter().enumerate() {
        for logo in v[*list].as_array().into_iter().flatten() {
            let Some(url) = logo["url"].as_str().filter(|u| u.starts_with("http")) else {
                continue;
            };
            let lang_rank = match logo["lang"].as_str() {
                Some(l) if l == l2 => 0,
                Some("en") => 1,
                Some("") | Some("00") | None => 2,
                _ => 3,
            };
            // Lower rank wins: language first, then HD over SD.
            let rank = lang_rank * 2 + tier as u8;
            let likes = logo["likes"]
                .as_str()
                .and_then(|l| l.parse().ok())
                .or_else(|| logo["likes"].as_u64())
                .unwrap_or(0);
            let better = match best {
                None => true,
                Some((r, l, _)) => rank < r || (rank == r && likes > l),
            };
            if better {
                best = Some((rank, likes, url));
            }
        }
    }
    if let Some((rank, _, url)) = best
        && rank < 6
    {
        out.logo = Some(url.to_owned());
    }
}
