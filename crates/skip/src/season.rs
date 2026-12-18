//! Local intro/credits detection across a season, and its cache.
//!
//! Fingerprint the first [`INTRO_WINDOW`] seconds and the last
//! [`CREDITS_WINDOW`] seconds of each episode ([`EpisodeAudio`]), then
//! [`analyze_season`] compares each episode with the next two: audio they
//! share near the start is the intro, near the end the credits. Results and
//! fingerprints go in a [`SkipCache`] file per show and season, so a newly
//! released episode only needs its own audio analysed.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::audio::Pcm;
use crate::fingerprint::{Fingerprint, MatchOptions, SAMPLE_RATE, fingerprint, longest_match};
use crate::{Segment, SegmentKind, SkipSegments, SkipSource};

/// Seconds from the start searched for the intro.
pub const INTRO_WINDOW: f64 = 360.0;
/// Seconds before the end searched for the credits.
pub const CREDITS_WINDOW: f64 = 240.0;

/// The analysed audio of one episode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EpisodeAudio {
    /// Video id, e.g. `tt0903747:1:2`.
    pub key: String,
    pub duration: f64,
    /// Fingerprint of `[0, INTRO_WINDOW)`.
    pub intro: Option<Fingerprint>,
    /// Fingerprint of `[duration - CREDITS_WINDOW, duration)`.
    pub credits: Option<Fingerprint>,
}

impl EpisodeAudio {
    /// Fingerprint an episode from its decoded start (`head`, from 0 s) and
    /// end (`tail`, from `tail_start`), e.g. as extracted with
    /// [`crate::audio::mpv_extract_args`]. Any sample rate; resampled here.
    pub fn from_pcm(
        key: impl Into<String>,
        duration: f64,
        head: Option<&Pcm>,
        tail: Option<(&Pcm, f64)>,
    ) -> Self {
        let fp = |pcm: &Pcm, start: f64| fingerprint(&pcm.resample(SAMPLE_RATE), start);
        Self {
            key: key.into(),
            duration,
            intro: head.map(|h| fp(h, 0.0)),
            credits: tail.map(|(t, start)| fp(t, start)),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SeasonOptions {
    pub intro_min: f64,
    pub intro_max: f64,
    pub credits_min: f64,
    pub matching: MatchOptions,
    /// How many following episodes each episode is compared with.
    pub neighbours: usize,
}

impl Default for SeasonOptions {
    fn default() -> Self {
        Self {
            intro_min: 10.0,
            intro_max: 180.0,
            credits_min: 15.0,
            matching: MatchOptions::default(),
            neighbours: 2,
        }
    }
}

/// Detected segments per episode key. Episodes without a confident match
/// get an empty list.
pub fn analyze_season(
    episodes: &[EpisodeAudio],
    opts: &SeasonOptions,
) -> BTreeMap<String, Vec<Segment>> {
    let n = episodes.len();
    let mut intro: Vec<Option<(f64, f64)>> = vec![None; n];
    let mut credits: Vec<Option<(f64, f64)>> = vec![None; n];
    let keep_longest = |slot: &mut Option<(f64, f64)>, s: f64, e: f64| {
        if slot.is_none_or(|(a, b)| e - s > b - a) {
            *slot = Some((s, e));
        }
    };

    for i in 0..n {
        for j in i + 1..n.min(i + 1 + opts.neighbours) {
            let (a, b) = (&episodes[i], &episodes[j]);
            if let (Some(fa), Some(fb)) = (&a.intro, &b.intro)
                && let Some(m) = longest_match(fa, fb, &opts.matching)
                && (opts.intro_min..=opts.intro_max).contains(&m.duration())
            {
                keep_longest(&mut intro[i], m.a_start, m.a_end);
                keep_longest(&mut intro[j], m.b_start, m.b_end);
            }
            if let (Some(fa), Some(fb)) = (&a.credits, &b.credits)
                && let Some(m) = longest_match(fa, fb, &opts.matching)
                && m.duration() >= opts.credits_min
            {
                keep_longest(&mut credits[i], m.a_start, m.a_end);
                keep_longest(&mut credits[j], m.b_start, m.b_end);
            }
        }
    }

    episodes
        .iter()
        .enumerate()
        .map(|(i, ep)| {
            let mut segs = Vec::new();
            if let Some((s, e)) = intro[i] {
                segs.push(Segment::new(
                    SegmentKind::Intro,
                    s,
                    e,
                    SkipSource::Fingerprint,
                ));
            }
            if let Some((s, e)) = credits[i] {
                // Credits that run to within a few seconds of the end end there.
                let e = if ep.duration - e < 5.0 {
                    ep.duration
                } else {
                    e
                };
                segs.push(Segment::new(
                    SegmentKind::Credits,
                    s,
                    e,
                    SkipSource::Fingerprint,
                ));
            }
            (ep.key.clone(), segs)
        })
        .collect()
}

/// Bump when detection changes enough that old results should be redone.
pub const CACHE_VERSION: u32 = 2;

/// What is cached for one season.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SeasonCache {
    pub version: u32,
    pub segments: BTreeMap<String, SkipSegments>,
    /// Kept so new episodes can be compared without re-reading old ones.
    pub audio: Vec<EpisodeAudio>,
}

impl SeasonCache {
    /// Add or replace an episode's audio and redo the analysis.
    pub fn add_episode(&mut self, ep: EpisodeAudio, opts: &SeasonOptions) {
        self.audio.retain(|a| a.key != ep.key);
        self.audio.push(ep);
        self.audio.sort_by_key(|a| natural_key(&a.key));
        self.segments = analyze_season(&self.audio, opts)
            .into_iter()
            .map(|(k, v)| (k, SkipSegments::new(v)))
            .collect();
        self.version = CACHE_VERSION;
    }
}

/// Sort `tt1:1:10` after `tt1:1:9`.
fn natural_key(key: &str) -> Vec<(u64, String)> {
    key.split(':')
        .map(|p| (p.parse().unwrap_or(u64::MAX), p.to_owned()))
        .collect()
}

/// One JSON file per show and season under `dir`.
pub struct SkipCache {
    dir: PathBuf,
}

impl SkipCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn path(&self, show: &str, season: u32) -> PathBuf {
        let safe: String = show
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.dir.join(safe).join(format!("season-{season}.json"))
    }

    /// The season's cache; empty (or outdated, so emptied) if none.
    pub fn load(&self, show: &str, season: u32) -> io::Result<SeasonCache> {
        match std::fs::read(self.path(show, season)) {
            Ok(bytes) => {
                let c: SeasonCache = serde_json::from_slice(&bytes).unwrap_or_default();
                Ok(if c.version == CACHE_VERSION {
                    c
                } else {
                    SeasonCache::default()
                })
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(SeasonCache::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, show: &str, season: u32, cache: &SeasonCache) -> io::Result<()> {
        let path = self.path(show, season);
        std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
        // Write then rename, so a crash never leaves half a file.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(cache).map_err(io::Error::other)?)?;
        std::fs::rename(tmp, path)
    }

    /// Segments for one episode, if analysed.
    pub fn segments(&self, show: &str, season: u32, key: &str) -> io::Result<Option<SkipSegments>> {
        Ok(self.load(show, season)?.segments.remove(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut keys = vec!["tt1:1:10", "tt1:1:2", "tt1:1:1"];
        keys.sort_by_key(|k| natural_key(k));
        assert_eq!(keys, ["tt1:1:1", "tt1:1:2", "tt1:1:10"]);
    }
}
