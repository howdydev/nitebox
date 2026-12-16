//! Detail page extras from the optional metadata providers (mp-meta):
//! ratings, logo, cast, trailers and "More like this".
//!
//! Each provider is enabled by the user's own API key, stored in the OS
//! credential store as `Account::Metadata`. For development the keys can
//! also come from `MP_TMDB_KEY`, `MP_OMDB_KEY`, `MP_MDBLIST_KEY` and
//! `MP_FANART_KEY`, and `MP_META_ENDPOINT` points every provider at one
//! test server (paths `/tmdb`, `/omdb`, `/mdb`, `/fanart`).

use std::collections::HashMap;
use std::path::Path;

use mp_meta::{Enrichment, Keys, Provider, RatingSource, TrailerPlan};
use mp_settings::secrets::{Account, MetadataService};
use slint::{Color, Image, ModelRc, SharedString, VecModel};

use crate::catalog::{self, Item, Kind};
use crate::detail::Detail;
use crate::sources::ArtSlot;
use crate::{CardData, DetailView, PersonData, RatingData};

fn service(p: Provider) -> MetadataService {
    match p {
        Provider::Tmdb => MetadataService::Tmdb,
        Provider::Omdb => MetadataService::Omdb,
        Provider::MdbList => MetadataService::MdbList,
        Provider::FanartTv => MetadataService::FanartTv,
    }
}

fn env_var(p: Provider) -> &'static str {
    match p {
        Provider::Tmdb => "MP_TMDB_KEY",
        Provider::Omdb => "MP_OMDB_KEY",
        Provider::MdbList => "MP_MDBLIST_KEY",
        Provider::FanartTv => "MP_FANART_KEY",
    }
}

/// The user's keys: credential store first, environment as a fallback.
pub fn load_keys(accounts: Option<&mp_settings::Accounts>) -> Keys {
    let mut keys = Keys::default();
    for p in Provider::ALL {
        let stored = accounts.and_then(|a| a.token(Account::Metadata(service(p))).ok().flatten());
        let key = stored.or_else(|| std::env::var(env_var(p)).ok());
        keys.set(p, key);
    }
    keys
}

/// The worker's enricher, with its cache under the data dir.
pub fn enricher(data_dir: &Path) -> mp_meta::Enricher {
    let (store, _) = mp_settings::secrets::default_store();
    let accounts = mp_settings::Accounts::new(store);
    let keys = load_keys(Some(&accounts));
    let cache = Some(data_dir.join("cache").join("metadata"));
    let e = match std::env::var("MP_META_ENDPOINT") {
        Ok(base) => {
            let base = base.trim_end_matches('/');
            mp_meta::Enricher::with_endpoints(
                keys,
                cache,
                mp_meta::Endpoints {
                    tmdb: format!("{base}/tmdb"),
                    tmdb_images: format!("{base}/img"),
                    omdb: format!("{base}/omdb"),
                    mdblist: format!("{base}/mdb"),
                    fanart: format!("{base}/fanart"),
                },
            )
        }
        Err(_) => mp_meta::Enricher::new(keys, cache),
    };
    let enabled: Vec<&str> = Provider::ALL
        .iter()
        .filter(|&&p| e.keys().get(p).is_some())
        .map(|p| p.name())
        .collect();
    if !enabled.is_empty() {
        tracing::info!(providers = ?enabled, "metadata providers enabled");
    }
    e
}

/// A catalog item for a "More like this" title, so the detail page can
/// open it. The id is filled in by `Home::add_item`.
pub fn similar_item(t: &mp_meta::SimilarTitle, id: String) -> Item {
    Item {
        id: 0,
        title: t.name.clone(),
        year: t.year.as_deref().and_then(|y| y.parse().ok()).unwrap_or(0),
        kind: match t.kind {
            mp_meta::MediaKind::Movie => Kind::Movie,
            mp_meta::MediaKind::Series => Kind::Series { seasons: 0 },
        },
        rating: String::new(),
        runtime_min: 0,
        genres: Vec::new(),
        description: String::new(),
        poster_url: t.poster.clone(),
        backdrop_url: t.backdrop.clone(),
        source: Some((t.kind.stremio_type().to_owned(), id)),
    }
}

/// Images to download for these extras.
pub fn art_jobs(e: &Enrichment) -> Vec<(ArtSlot, String)> {
    let mut jobs = Vec::new();
    if let Some(l) = &e.logo {
        jobs.push((ArtSlot::Logo, l.clone()));
    }
    for (i, c) in e.cast.iter().enumerate() {
        if let Some(p) = &c.photo {
            jobs.push((ArtSlot::Cast(i), p.clone()));
        }
    }
    for (i, t) in e.trailers.iter().enumerate() {
        if let Some(p) = t.thumbnail() {
            jobs.push((ArtSlot::Trailer(i), p));
        }
    }
    for (i, s) in e.similar.iter().enumerate() {
        if let Some(p) = &s.poster {
            jobs.push((ArtSlot::Similar(i), p.clone()));
        }
    }
    jobs
}

fn rgb(hex: u32) -> Color {
    Color::from_rgb_u8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Badge label and colours for a rating: brand colour for the label, and
/// for score-coloured sources (Rotten Tomatoes, Metacritic) the verdict.
fn rating_style(r: &mp_meta::Rating) -> (&'static str, u32, u32) {
    let score = r.score.unwrap_or(0);
    match r.source {
        RatingSource::Imdb => ("IMDb", 0xf5c518, 0x000000),
        RatingSource::RottenTomatoes if score >= 60 => ("Tomatometer", 0xfa320a, 0xffffff),
        RatingSource::RottenTomatoes => ("Tomatometer", 0x0ac855, 0x000000),
        RatingSource::RottenTomatoesAudience if score >= 60 => ("Audience", 0xfa320a, 0xffffff),
        RatingSource::RottenTomatoesAudience => ("Audience", 0x0ac855, 0x000000),
        RatingSource::Metacritic if score >= 61 => ("Metacritic", 0x66cc33, 0x000000),
        RatingSource::Metacritic if score >= 40 => ("Metacritic", 0xffcc33, 0x000000),
        RatingSource::Metacritic => ("Metacritic", 0xff0000, 0xffffff),
        RatingSource::Letterboxd => ("Letterboxd", 0x00e054, 0x000000),
        RatingSource::Tmdb => ("TMDB", 0x01b4e4, 0x000000),
        RatingSource::Trakt => ("Trakt", 0xed1c24, 0xffffff),
        RatingSource::MyAnimeList => ("MAL", 0x2e51a2, 0xffffff),
    }
}

/// "1 h 52 min · PG-13 · Legendary Pictures" style meta from the extras,
/// for when the add-on's meta line lacks them.
fn certification_line(e: &Enrichment) -> Option<String> {
    e.certification.clone()
}

/// "Directed by A · Written by B, C".
pub fn credits_line(e: &Enrichment) -> String {
    let names = |jobs: &[&str]| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for c in e.crew.iter().filter(|c| jobs.contains(&c.job.as_str())) {
            if !out.contains(&c.name) {
                out.push(c.name.clone());
            }
        }
        out.truncate(3);
        out
    };
    let mut parts = Vec::new();
    let creators = names(&["Creator"]);
    if !creators.is_empty() {
        parts.push(format!("Created by {}", creators.join(", ")));
    }
    let directors = names(&["Director"]);
    if !directors.is_empty() {
        parts.push(format!("Directed by {}", directors.join(", ")));
    }
    let writers = names(&["Screenplay", "Writer"]);
    if !writers.is_empty() && writers != directors {
        parts.push(format!("Written by {}", writers.join(", ")));
    }
    parts.join("  ·  ")
}

/// Studios / networks and awards.
pub fn info_line(e: &Enrichment) -> String {
    let mut parts = Vec::new();
    if !e.studios.is_empty() {
        parts.push(e.studios.join(", "));
    }
    if let Some(s) = e.status.as_deref().filter(|s| *s != "Released") {
        parts.push(s.to_owned());
    }
    if let Some(a) = &e.awards {
        parts.push(a.clone());
    }
    parts.join("  ·  ")
}

fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

/// Fill the extras part of the detail view.
pub fn apply(view: &mut DetailView, d: &Detail, art: &HashMap<ArtSlot, Image>, item: &Item) {
    view.extras_lane = d.extras_base() as i32;
    let Some(e) = d.extras.as_deref() else {
        return;
    };
    if let Some(logo) = art.get(&ArtSlot::Logo) {
        view.logo = logo.clone();
        view.has_logo = true;
    }
    view.tagline = e.tagline.clone().unwrap_or_default().into();
    // Meta line: add runtime and age rating when the add-on lacked them.
    let mut meta = view.meta.to_string();
    if item.runtime_min == 0
        && matches!(item.kind, Kind::Movie)
        && let Some(m) = e.runtime_minutes
    {
        let rt = catalog::fmt_runtime(m.min(u16::MAX as u32) as u16);
        meta = if meta.is_empty() {
            rt
        } else {
            format!("{meta} · {rt}")
        };
    }
    if meta.is_empty() && !e.genres.is_empty() {
        meta = e
            .genres
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
    }
    view.meta = meta.into();
    if let Some(c) = certification_line(e) {
        view.rating = c.into();
    }
    let ratings: Vec<RatingData> = e
        .ratings
        .iter()
        .map(|r| {
            let (label, bg, fg) = rating_style(r);
            RatingData {
                label: label.into(),
                value: r.display.as_str().into(),
                color: rgb(bg),
                on_color: rgb(fg),
            }
        })
        .collect();
    view.ratings = ModelRc::new(VecModel::from(ratings));
    view.credits = credits_line(e).into();
    view.info = info_line(e).into();
    view.has_trailer = !e.trailers.is_empty();
    let cast: Vec<PersonData> = e
        .cast
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let photo = art.get(&ArtSlot::Cast(i)).cloned();
            PersonData {
                name: c.name.as_str().into(),
                role: c.character.clone().unwrap_or_default().into(),
                has_photo: photo.is_some(),
                photo: photo.unwrap_or_default(),
                initials: initials(&c.name).into(),
            }
        })
        .collect();
    view.cast = ModelRc::new(VecModel::from(cast));
    let trailers: Vec<CardData> = e
        .trailers
        .iter()
        .enumerate()
        .map(|(i, t)| CardData {
            title: t.name.as_str().into(),
            subtitle: if t.official {
                format!("Official {}", t.kind.to_lowercase())
            } else {
                t.kind.clone()
            }
            .into(),
            badge: SharedString::new(),
            // No thumbnail (yet): the title's backdrop.
            art: art
                .get(&ArtSlot::Trailer(i))
                .cloned()
                .unwrap_or_else(|| view.backdrop.clone()),
            progress: -1.0,
        })
        .collect();
    view.trailers = ModelRc::new(VecModel::from(trailers));
    let similar: Vec<CardData> = e
        .similar
        .iter()
        .enumerate()
        .map(|(i, s)| CardData {
            title: s.name.as_str().into(),
            subtitle: s.year.clone().unwrap_or_default().into(),
            badge: SharedString::new(),
            art: art.get(&ArtSlot::Similar(i)).cloned().unwrap_or_default(),
            progress: -1.0,
        })
        .collect();
    view.similar = ModelRc::new(VecModel::from(similar));
}

/// Open a web page in the system browser.
pub fn open_url(url: &str) {
    let result = if cfg!(windows) {
        // `start` treats the first quoted argument as a window title.
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(url).spawn()
    };
    if let Err(e) = result {
        tracing::warn!("open {url}: {e}");
    }
}

/// How to play trailer `n`: in the player through yt-dlp when it is
/// installed, otherwise in the browser.
pub fn trailer_plan(e: &Enrichment, n: usize) -> Option<TrailerPlan> {
    let t = e.trailers.get(n)?;
    let ytdlp = mp_meta::find_ytdlp();
    mp_meta::plan_trailer(t, ytdlp.as_deref(), 1080)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mp_meta::CrewMember;

    fn crew(name: &str, job: &str) -> CrewMember {
        CrewMember {
            name: name.into(),
            job: job.into(),
            photo: None,
            tmdb_id: None,
        }
    }

    #[test]
    fn credits() {
        let e = Enrichment {
            crew: vec![
                crew("Christopher Nolan", "Director"),
                crew("Christopher Nolan", "Screenplay"),
            ],
            ..Default::default()
        };
        assert_eq!(credits_line(&e), "Directed by Christopher Nolan");
        let e = Enrichment {
            crew: vec![crew("Vince Gilligan", "Creator")],
            ..Default::default()
        };
        assert_eq!(credits_line(&e), "Created by Vince Gilligan");
    }

    #[test]
    fn initials_of_names() {
        assert_eq!(initials("Leonardo DiCaprio"), "LD");
        assert_eq!(initials("Zendaya"), "Z");
    }

    #[test]
    fn similar_item_keeps_ids() {
        let t = mp_meta::SimilarTitle {
            tmdb_id: 157336,
            kind: mp_meta::MediaKind::Movie,
            name: "Interstellar".into(),
            year: Some("2014".into()),
            poster: Some("https://p".into()),
            backdrop: None,
        };
        let it = similar_item(&t, "tt0816692".into());
        assert_eq!(it.year, 2014);
        assert_eq!(it.source, Some(("movie".into(), "tt0816692".into())));
    }
}
