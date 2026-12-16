//! Two-way sync between Trakt and the local library.
//!
//! One [`TraktSync::run`]:
//! 1. **push**: plays recorded on this device since the last sync go to Trakt's
//!    history (resume points go live through scrobbling instead);
//! 2. **pull**: if `/sync/last_activities` changed since last time, watched
//!    movies and episodes and paused items are merged into the library.
//!    Merging never lowers play counts or dates, so running it twice is safe.
//!
//! Library calls are quick local SQLite work and run inline.

use mp_library::{ItemMeta, Library, VideoRef};

use super::{LastActivities, Movie, Show, TraktClient, TraktError, parse_time};

const KV_PUSH_CURSOR: &str = "trakt.push_cursor";
const KV_ACTIVITIES: &str = "trakt.last_activities";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub pushed_movies: u32,
    pub pushed_episodes: u32,
    pub pulled_watched: u32,
    pub pulled_progress: u32,
    /// Nothing changed on Trakt since the last sync.
    pub remote_unchanged: bool,
}

pub struct TraktSync;

fn movie_meta(m: &Movie) -> Option<ItemMeta> {
    let imdb = m.ids.imdb.clone()?;
    let mut meta = ItemMeta::new(imdb, "movie", m.title.clone().unwrap_or_default());
    meta.year = m.year.map(|y| y.to_string());
    Some(meta)
}

fn show_meta(s: &Show) -> Option<ItemMeta> {
    let imdb = s.ids.imdb.clone()?;
    let mut meta = ItemMeta::new(imdb, "series", s.title.clone().unwrap_or_default());
    meta.year = s.year.map(|y| y.to_string());
    Some(meta)
}

impl TraktSync {
    /// Forget sync state, e.g. after signing out or switching accounts.
    pub fn reset(lib: &Library) -> Result<(), TraktError> {
        lib.kv_delete(KV_PUSH_CURSOR)?;
        lib.kv_delete(KV_ACTIVITIES)?;
        Ok(())
    }

    pub async fn run(
        lib: &Library,
        trakt: &TraktClient,
        now_ms: i64,
    ) -> Result<SyncReport, TraktError> {
        let mut report = SyncReport::default();

        // ---- push ----
        let cursor: i64 = lib
            .kv_get(KV_PUSH_CURSOR)?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut plays = Vec::new();
        // Only plays recorded on this device: plays that came from another
        // device are pushed by that device, so none reaches Trakt twice.
        for w in lib.watched_here_since(cursor)? {
            if w.watched_at > now_ms {
                continue; // recorded during this sync; next time
            }
            if let Some(item) = lib.item(&w.item_id)? {
                plays.push((item.meta, w));
            }
        }
        if !plays.is_empty() {
            let res = trakt.add_history(&plays).await?;
            report.pushed_movies = res.added.movies;
            report.pushed_episodes = res.added.episodes;
        }
        // Plays pulled below are older than `now_ms`, so they are not sent
        // back next time.
        lib.kv_set(KV_PUSH_CURSOR, &now_ms.max(cursor).to_string())?;

        // ---- pull ----
        let remote = trakt.last_activities().await?;
        let previous: Option<LastActivities> = lib
            .kv_get(KV_ACTIVITIES)?
            .and_then(|s| serde_json::from_str(&s).ok());
        let changed = |f: fn(&LastActivities) -> &Option<String>| {
            previous.as_ref().is_none_or(|p| f(p) != f(&remote))
        };
        let movies_changed = changed(|a| &a.movies.watched_at);
        let episodes_changed = changed(|a| &a.episodes.watched_at);
        let paused_changed = changed(|a| &a.movies.paused_at) || changed(|a| &a.episodes.paused_at);
        report.remote_unchanged = !(movies_changed || episodes_changed || paused_changed);

        if movies_changed {
            for wm in trakt.watched_movies().await? {
                let (Some(meta), Some(at)) =
                    (movie_meta(&wm.movie), parse_time(&wm.last_watched_at))
                else {
                    continue;
                };
                let video = VideoRef::movie(meta.id.clone());
                lib.merge_watched(&meta, &video, at, wm.plays)?;
                report.pulled_watched += 1;
            }
        }
        if episodes_changed {
            for ws in trakt.watched_shows().await? {
                let Some(meta) = show_meta(&ws.show) else {
                    continue;
                };
                for season in &ws.seasons {
                    for ep in &season.episodes {
                        let Some(at) = parse_time(&ep.last_watched_at) else {
                            continue;
                        };
                        let video = VideoRef::episode(&meta.id, season.number, ep.number);
                        lib.merge_watched(&meta, &video, at, ep.plays)?;
                        report.pulled_watched += 1;
                    }
                }
            }
        }
        if paused_changed {
            for p in trakt.playback().await? {
                let Some(at) = parse_time(&p.paused_at) else {
                    continue;
                };
                let target = match (p.kind.as_str(), &p.movie, &p.show, &p.episode) {
                    ("movie", Some(m), _, _) => movie_meta(m).map(|meta| {
                        let v = VideoRef::movie(meta.id.clone());
                        (meta, v)
                    }),
                    ("episode", _, Some(s), Some(e)) => show_meta(s).map(|meta| {
                        let v = VideoRef::episode(&meta.id, e.season, e.number);
                        (meta, v)
                    }),
                    _ => None,
                };
                if let Some((meta, video)) = target {
                    lib.merge_progress(&meta, &video, p.progress / 100.0, at)?;
                    report.pulled_progress += 1;
                }
            }
        }
        lib.kv_set(
            KV_ACTIVITIES,
            &serde_json::to_string(&remote).unwrap_or_default(),
        )?;
        tracing::info!(?report, "Trakt sync finished");
        Ok(report)
    }
}
