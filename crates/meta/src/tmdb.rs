//! TMDB API v3 (<https://developer.themoviedb.org/reference/intro/getting-started>).
//!
//! Accepts either key form TMDB hands out: the short v3 "API key" (sent as
//! `api_key=`) or the long v4 "API read access token" (sent as a bearer
//! token). One details request per title, with credits, videos, images,
//! recommendations and ids appended.

use std::collections::HashSet;

use serde_json::Value;

use crate::{
    CastMember, CrewMember, Enricher, Enrichment, MediaKind, MetaError, Provider, Rating,
    RatingSource, Request, SimilarTitle, Trailer, VideoSite, clamp_score, status_error, year_of,
};

pub const DEFAULT_BASE: &str = "https://api.themoviedb.org/3";
pub const IMAGE_BASE: &str = "https://image.tmdb.org/t/p";

const MAX_CAST: usize = 24;
const MAX_SIMILAR: usize = 20;
const MAX_BACKDROPS: usize = 8;

fn path_kind(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Movie => "movie",
        MediaKind::Series => "tv",
    }
}

/// v4 read access tokens are JWTs.
fn is_bearer(key: &str) -> bool {
    key.starts_with("eyJ")
}

async fn get(
    e: &Enricher,
    key: &str,
    path: &str,
    query: &[(&str, String)],
) -> Result<Option<Value>, MetaError> {
    let url = format!("{}{path}", e.endpoints().tmdb);
    let mut rb = e.http().get(&url).query(query);
    rb = if is_bearer(key) {
        rb.bearer_auth(key)
    } else {
        rb.query(&[("api_key", key)])
    };
    let resp = rb.send().await?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(status_error(Provider::Tmdb, status));
    }
    Ok(Some(resp.json().await?))
}

/// `en-US` -> `en`.
fn lang2(lang: &str) -> &str {
    lang.split(['-', '_']).next().unwrap_or("en")
}

/// `en-US` -> `US`; plain `en` -> `US`.
fn region(lang: &str) -> String {
    lang.split(['-', '_'])
        .nth(1)
        .map(|r| r.to_ascii_uppercase())
        .unwrap_or_else(|| "US".into())
}

pub(crate) async fn fetch(
    e: &Enricher,
    key: &str,
    req: &Request,
    lang: &str,
) -> Result<Option<Value>, MetaError> {
    let id = match (req.tmdb_id, &req.imdb_id) {
        (Some(id), _) => id,
        (None, Some(imdb)) => {
            let Some(found) = get(
                e,
                key,
                &format!("/find/{imdb}"),
                &[("external_source", "imdb_id".into())],
            )
            .await?
            else {
                return Ok(None);
            };
            let list = match req.kind {
                MediaKind::Movie => "movie_results",
                MediaKind::Series => "tv_results",
            };
            match found[list][0]["id"].as_u64() {
                Some(id) => id,
                None => return Ok(None),
            }
        }
        (None, None) => return Ok(None),
    };
    let append = match req.kind {
        MediaKind::Movie => {
            "credits,videos,images,recommendations,similar,external_ids,release_dates"
        }
        MediaKind::Series => {
            "aggregate_credits,videos,images,recommendations,similar,external_ids,content_ratings"
        }
    };
    let l2 = lang2(lang);
    let langs = if l2 == "en" {
        "en,null".to_owned()
    } else {
        format!("{l2},en,null")
    };
    get(
        e,
        key,
        &format!("/{}/{id}", path_kind(req.kind)),
        &[
            ("language", lang.to_owned()),
            ("append_to_response", append.into()),
            ("include_image_language", langs.clone()),
            ("include_video_language", langs),
        ],
    )
    .await
}

pub(crate) async fn external_ids(
    e: &Enricher,
    key: &str,
    kind: MediaKind,
    id: u64,
) -> Result<Option<Value>, MetaError> {
    get(
        e,
        key,
        &format!("/{}/{id}/external_ids", path_kind(kind)),
        &[],
    )
    .await
}

pub(crate) async fn check_key(e: &Enricher, key: &str) -> Result<(), MetaError> {
    get(e, key, "/configuration", &[]).await.map(|_| ())
}

fn s(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn img(base: &str, size: &str, path: &Value) -> Option<String> {
    s(path).map(|p| format!("{base}/{size}{p}"))
}

/// Fill `out` from a details response. Returns the TVDB id (Fanart.tv
/// keys series on it).
pub(crate) fn apply(
    v: &Value,
    kind: MediaKind,
    img_base: &str,
    lang: &str,
    out: &mut Enrichment,
) -> Option<u64> {
    out.tmdb_id = v["id"].as_u64().or(out.tmdb_id);
    if out.imdb_id.is_none() {
        out.imdb_id = s(&v["external_ids"]["imdb_id"]).or_else(|| s(&v["imdb_id"]));
    }
    out.title = s(&v["title"]).or_else(|| s(&v["name"]));
    out.tagline = s(&v["tagline"]);
    out.overview = s(&v["overview"]);
    out.genres = v["genres"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| s(&g["name"]))
        .collect();
    out.runtime_minutes = v["runtime"]
        .as_u64()
        .or_else(|| v["episode_run_time"][0].as_u64())
        .filter(|&m| m > 0)
        .map(|m| m as u32);
    out.release_date = s(&v["release_date"]).or_else(|| s(&v["first_air_date"]));
    out.status = s(&v["status"]);
    let studios = match kind {
        MediaKind::Movie => &v["production_companies"],
        MediaKind::Series => &v["networks"],
    };
    out.studios = studios
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| s(&c["name"]))
        .take(3)
        .collect();
    out.certification = certification(v, kind, &region(lang));

    if let (Some(avg), Some(count)) = (v["vote_average"].as_f64(), v["vote_count"].as_u64())
        && count >= 10
        && avg > 0.0
    {
        out.add_rating(Rating {
            source: RatingSource::Tmdb,
            display: format!("{avg:.1}"),
            score: clamp_score(avg * 10.0),
            votes: Some(count),
            url: out
                .tmdb_id
                .map(|id| format!("https://www.themoviedb.org/{}/{id}", path_kind(kind))),
        });
    }

    // Cast.
    let cast = match kind {
        MediaKind::Movie => &v["credits"]["cast"],
        MediaKind::Series => &v["aggregate_credits"]["cast"],
    };
    out.cast = cast
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            Some(CastMember {
                name: s(&c["name"])?,
                character: s(&c["character"]).or_else(|| s(&c["roles"][0]["character"])),
                photo: img(img_base, "w185", &c["profile_path"]),
                tmdb_id: c["id"].as_u64(),
            })
        })
        .take(MAX_CAST)
        .collect();

    // Crew: who made it.
    let mut crew = Vec::new();
    for c in v["created_by"].as_array().into_iter().flatten() {
        if let Some(name) = s(&c["name"]) {
            crew.push(CrewMember {
                name,
                job: "Creator".into(),
                photo: img(img_base, "w185", &c["profile_path"]),
                tmdb_id: c["id"].as_u64(),
            });
        }
    }
    let crew_src = match kind {
        MediaKind::Movie => &v["credits"]["crew"],
        MediaKind::Series => &v["aggregate_credits"]["crew"],
    };
    const JOBS: [&str; 5] = ["Director", "Screenplay", "Writer", "Story", "Novel"];
    for job in JOBS {
        for c in crew_src.as_array().into_iter().flatten() {
            let jobs: Vec<String> = match s(&c["job"]) {
                Some(j) => vec![j],
                None => c["jobs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|j| s(&j["job"]))
                    .collect(),
            };
            if !jobs.iter().any(|j| j == job) {
                continue;
            }
            let Some(name) = s(&c["name"]) else { continue };
            // Series crews list every episode director; keep films only.
            if kind == MediaKind::Series && job == "Director" {
                continue;
            }
            if crew
                .iter()
                .any(|m: &CrewMember| m.name == name && m.job == job)
            {
                continue;
            }
            crew.push(CrewMember {
                name,
                job: job.into(),
                photo: img(img_base, "w185", &c["profile_path"]),
                tmdb_id: c["id"].as_u64(),
            });
        }
    }
    out.crew = crew;

    out.trailers = trailers(&v["videos"]["results"], lang2(lang));

    // Logo: preferred language, then English, then most voted.
    let l2 = lang2(lang);
    let mut logos: Vec<&Value> = v["images"]["logos"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    logos.sort_by(|a, b| {
        let rank = |x: &Value| match x["iso_639_1"].as_str() {
            Some(l) if l == l2 => 0,
            Some("en") => 1,
            _ => 2,
        };
        rank(a).cmp(&rank(b)).then(
            b["vote_average"]
                .as_f64()
                .unwrap_or(0.0)
                .total_cmp(&a["vote_average"].as_f64().unwrap_or(0.0)),
        )
    });
    out.logo = logos
        .first()
        .and_then(|l| img(img_base, "w500", &l["file_path"]));

    // Backdrops: text-free ones first.
    let mut backdrops: Vec<&Value> = v["images"]["backdrops"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    backdrops.sort_by_key(|b| !b["iso_639_1"].is_null());
    out.backdrops = backdrops
        .iter()
        .filter_map(|b| img(img_base, "w1280", &b["file_path"]))
        .take(MAX_BACKDROPS)
        .collect();

    // Similar: recommendations are better curated; top up from similar.
    let mut seen = HashSet::new();
    out.similar = v["recommendations"]["results"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(v["similar"]["results"].as_array().into_iter().flatten())
        .filter_map(|r| {
            let id = r["id"].as_u64()?;
            if !seen.insert(id) {
                return None;
            }
            Some(SimilarTitle {
                tmdb_id: id,
                kind,
                name: s(&r["title"]).or_else(|| s(&r["name"]))?,
                year: year_of(
                    r["release_date"]
                        .as_str()
                        .or_else(|| r["first_air_date"].as_str()),
                ),
                poster: img(img_base, "w342", &r["poster_path"]),
                backdrop: img(img_base, "w780", &r["backdrop_path"]),
            })
        })
        .filter(|t| t.poster.is_some())
        .take(MAX_SIMILAR)
        .collect();

    v["external_ids"]["tvdb_id"].as_u64()
}

fn certification(v: &Value, kind: MediaKind, region: &str) -> Option<String> {
    let pick = |r: &str| -> Option<String> {
        match kind {
            MediaKind::Movie => {
                let entry = v["release_dates"]["results"]
                    .as_array()?
                    .iter()
                    .find(|x| x["iso_3166_1"] == r)?;
                let dates = entry["release_dates"].as_array()?;
                // Prefer the theatrical (3) rating, then any.
                dates
                    .iter()
                    .filter(|d| d["type"] == 3)
                    .chain(dates.iter())
                    .find_map(|d| s(&d["certification"]))
            }
            MediaKind::Series => v["content_ratings"]["results"]
                .as_array()?
                .iter()
                .find(|x| x["iso_3166_1"] == r)
                .and_then(|x| s(&x["rating"])),
        }
    };
    pick(region).or_else(|| pick("US"))
}

fn trailers(videos: &Value, lang: &str) -> Vec<Trailer> {
    let mut out: Vec<(Trailer, Option<String>)> = videos
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let kind = s(&v["type"])?;
            if kind != "Trailer" && kind != "Teaser" {
                return None;
            }
            let site = match v["site"].as_str()? {
                "YouTube" => VideoSite::YouTube,
                "Vimeo" => VideoSite::Vimeo,
                _ => return None,
            };
            Some((
                Trailer {
                    name: s(&v["name"]).unwrap_or_else(|| kind.clone()),
                    site,
                    key: s(&v["key"])?,
                    kind,
                    official: v["official"].as_bool().unwrap_or(false),
                    language: s(&v["iso_639_1"]),
                },
                s(&v["published_at"]),
            ))
        })
        .collect();
    out.sort_by(|(a, ad), (b, bd)| {
        let rank = |t: &Trailer| {
            (
                t.kind != "Trailer",
                t.language.as_deref() != Some(lang),
                !t.official,
                t.site != VideoSite::YouTube,
            )
        };
        // Within a rank, newest first (the final trailer beats the first).
        rank(a).cmp(&rank(b)).then(bd.cmp(ad))
    });
    out.into_iter().map(|(t, _)| t).collect()
}
