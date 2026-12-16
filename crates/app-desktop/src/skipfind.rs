//! Finding intro / recap / credits times beyond chapter titles:
//! AniSkip for anime (by MyAnimeList id), and comparing the audio of
//! episodes of the same season (results cached per season on disk).

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use mp_core::skip::aniskip::AniSkip;
use mp_core::skip::audio::{mpv_extract_args, read_wav};
use mp_core::skip::season::{CREDITS_WINDOW, EpisodeAudio, INTRO_WINDOW, SeasonOptions, SkipCache};
use mp_core::skip::{Segment, SkipSegments};

/// Shortest video worth fingerprinting (shorter ones rarely have intros
/// and the windows would overlap).
const MIN_ANALYSE_SECS: f64 = 10.0 * 60.0;

/// The MyAnimeList id for an add-on item id: `mal:123` directly, `kitsu:123`
/// through Kitsu's id mappings.
pub async fn mal_id(http: &reqwest::Client, item_id: &str) -> Option<u64> {
    let (prefix, id) = item_id.split_once(':')?;
    let id = id.split(':').next()?;
    match prefix {
        "mal" => id.parse().ok(),
        "kitsu" => {
            let id: u64 = id.parse().ok()?;
            let url = format!(
                "https://kitsu.io/api/edge/anime/{id}/mappings?filter[externalSite]=myanimelist/anime"
            );
            let body: serde_json::Value = http
                .get(url)
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .ok()?
                .json()
                .await
                .ok()?;
            body["data"]
                .as_array()?
                .iter()
                .find_map(|m| m["attributes"]["externalId"].as_str()?.parse().ok())
        }
        _ => None,
    }
}

/// AniSkip times for an anime episode; empty for anything else.
pub async fn aniskip(item_id: &str, episode: Option<u32>, duration: f64) -> Vec<Segment> {
    let http = reqwest::Client::new();
    let Some(mal) = mal_id(&http, item_id).await else {
        return Vec::new();
    };
    // Kitsu / MAL ids are per season, so the episode number is enough.
    let episode = episode.unwrap_or(1);
    match AniSkip::new().skip_times(mal, episode, duration).await {
        Ok(list) => list,
        Err(e) => {
            tracing::debug!("AniSkip {mal}/{episode}: {e}");
            Vec::new()
        }
    }
}

pub fn cache(data_dir: &Path) -> SkipCache {
    SkipCache::new(data_dir.join("skip"))
}

/// Segments found earlier by comparing this season's episodes.
pub fn cached(data_dir: &Path, show: &str, season: u32, key: &str) -> Vec<Segment> {
    cache(data_dir)
        .segments(show, season, key)
        .ok()
        .flatten()
        .map(|s: SkipSegments| s.segments)
        .unwrap_or_default()
}

/// Whether this episode's audio is already in the season cache.
pub fn analysed(data_dir: &Path, show: &str, season: u32, key: &str) -> bool {
    cache(data_dir)
        .load(show, season)
        .is_ok_and(|c| c.audio.iter().any(|a| a.key == key))
}

/// Decode the start and end of an episode's audio, add it to the season
/// cache and return what the comparison found for it. Blocking: decodes
/// with a headless libmpv as fast as the stream allows.
pub struct Analysis<'a> {
    pub data_dir: &'a Path,
    pub tmp_dir: &'a Path,
    pub show: &'a str,
    pub season: u32,
    pub key: &'a str,
    pub url: &'a str,
    /// mpv `http-header-fields` value.
    pub headers: &'a str,
    pub duration: f64,
    pub cancel: &'a AtomicBool,
}

impl Analysis<'_> {
    pub fn run(&self) -> std::io::Result<Vec<Segment>> {
        if self.duration < MIN_ANALYSE_SECS {
            return Ok(Vec::new());
        }
        std::fs::create_dir_all(self.tmp_dir)?;
        let head_len = INTRO_WINDOW.min(self.duration / 3.0);
        let tail_start = (self.duration - CREDITS_WINDOW).max(head_len);
        let head = self.extract("head", 0.0, head_len)?;
        let tail = self.extract("tail", tail_start, self.duration - tail_start)?;
        let ep = EpisodeAudio::from_pcm(
            self.key,
            self.duration,
            Some(&head),
            Some((&tail, tail_start)),
        );
        let store = cache(self.data_dir);
        let mut season = store.load(self.show, self.season)?;
        season.add_episode(ep, &SeasonOptions::default());
        store.save(self.show, self.season, &season)?;
        Ok(season
            .segments
            .remove(self.key)
            .map(|s| s.segments)
            .unwrap_or_default())
    }

    fn extract(
        &self,
        part: &str,
        start: f64,
        length: f64,
    ) -> std::io::Result<mp_core::skip::audio::Pcm> {
        let wav: PathBuf = self.tmp_dir.join(format!("skip-{part}.wav"));
        let args = mpv_extract_args(self.url, &wav, start, length);
        let result = mp_core::player::run_headless(&args, self.headers, self.cancel)
            .map_err(std::io::Error::other)
            .and_then(|()| read_wav(&wav));
        let _ = std::fs::remove_file(&wav);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mal_ids() {
        let http = reqwest::Client::new();
        assert_eq!(mal_id(&http, "mal:5114").await, Some(5114));
        assert_eq!(mal_id(&http, "mal:5114:3").await, Some(5114));
        assert_eq!(mal_id(&http, "tt0903747").await, None);
    }
}
