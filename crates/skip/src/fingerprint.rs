//! Audio fingerprints with Chromaprint (the fingerprinting behind
//! AcoustID), through the pure-Rust `rusty-chromaprint` port, so it builds
//! the same on Windows and Android with no C library.
//!
//! A fingerprint is one 32-bit word per ~0.124 s of audio. The same audio
//! gives (nearly) the same words even after re-encoding, so stretches two
//! episodes share stand out when their fingerprints are aligned.

use rusty_chromaprint::{Configuration, Fingerprinter};
use serde::{Deserialize, Serialize};

use crate::audio::Pcm;

/// Rate audio is analysed at (Chromaprint's own rate, so no resampling
/// happens inside it).
pub const SAMPLE_RATE: u32 = 11_025;

/// Samples per fingerprint word: Chromaprint's 4096-sample frames with
/// two-thirds overlap.
const HOP: usize = 4096 / 3;

/// Seconds per fingerprint word.
pub const FRAME_SECS: f64 = HOP as f64 / SAMPLE_RATE as f64;

fn config() -> Configuration {
    Configuration::preset_test2()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fingerprint {
    /// Where in the video the analysed audio starts, seconds.
    pub start: f64,
    pub words: Vec<u32>,
}

impl Fingerprint {
    pub fn duration(&self) -> f64 {
        self.words.len() as f64 * FRAME_SECS
    }

    pub fn time_of(&self, frame: usize) -> f64 {
        self.start + frame as f64 * FRAME_SECS
    }
}

/// Fingerprint audio that starts `start` seconds into the video.
pub fn fingerprint(pcm: &Pcm, start: f64) -> Fingerprint {
    let pcm = if pcm.sample_rate == SAMPLE_RATE {
        pcm.clone()
    } else {
        pcm.resample(SAMPLE_RATE)
    };
    let samples: Vec<i16> = pcm
        .samples
        .iter()
        .map(|s| (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
        .collect();
    let mut printer = Fingerprinter::new(&config());
    if printer.start(SAMPLE_RATE, 1).is_err() {
        return Fingerprint {
            start,
            words: Vec::new(),
        };
    }
    printer.consume(&samples);
    printer.finish();
    Fingerprint {
        start,
        words: printer.fingerprint().to_vec(),
    }
}

/// A stretch of audio two fingerprints share.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Match {
    /// In video time of the first fingerprint.
    pub a_start: f64,
    pub a_end: f64,
    /// In video time of the second fingerprint.
    pub b_start: f64,
    pub b_end: f64,
}

impl Match {
    pub fn duration(&self) -> f64 {
        self.a_end - self.a_start
    }
}

/// Matching thresholds.
#[derive(Debug, Clone, Copy)]
pub struct MatchOptions {
    /// Stretches where aligned words differ by at most this many bits (of
    /// 32) on average count as the same audio. Unrelated audio averages
    /// about 15; the same audio re-encoded, or under dialogue, 4 to 11.
    pub max_bit_errors: f64,
    /// Seconds the bit errors are averaged over.
    pub smooth_secs: f64,
    /// Gaps of non-matching audio this long are bridged.
    pub max_gap_secs: f64,
    /// Shorter shared stretches are ignored.
    pub min_secs: f64,
}

impl Default for MatchOptions {
    fn default() -> Self {
        Self {
            max_bit_errors: 12.0,
            smooth_secs: 2.0,
            max_gap_secs: 2.0,
            min_secs: 10.0,
        }
    }
}

/// Alignments tried in full, best first.
const CANDIDATES: usize = 5;
/// Bit errors at which a word pair counts neither for nor against an
/// alignment when ranking them.
const NEUTRAL_BITS: i32 = 13;

/// The longest stretch of audio shared by `a` and `b`, at any alignment.
///
/// Chromaprint's own matcher only looks at its single best alignment and
/// cuts it into segments by score, which loses intros that have dialogue
/// over them (or picks a shorter, cleaner recap instead). Here every
/// alignment is ranked by its best `min_secs` window, the best few are
/// examined in full, and the longest shared stretch wins.
pub fn longest_match(a: &Fingerprint, b: &Fingerprint, opts: &MatchOptions) -> Option<Match> {
    let (na, nb) = (a.words.len() as isize, b.words.len() as isize);
    let min_len = (opts.min_secs / FRAME_SECS).ceil() as isize;
    if na < min_len || nb < min_len {
        return None;
    }
    let bits = |i: isize, d: isize| (a.words[i as usize] ^ b.words[(i + d) as usize]).count_ones();

    // Rank alignments (d = b index - a index) by their best window.
    let mut ranked: Vec<(i32, isize)> = Vec::new();
    let mut run = Vec::new();
    for d in -(na - min_len)..=(nb - min_len) {
        let (lo, hi) = (0.max(-d), na.min(nb - d));
        run.clear();
        run.extend((lo..hi).map(|i| NEUTRAL_BITS - bits(i, d) as i32));
        let mut sum: i32 = run[..min_len as usize].iter().sum();
        let mut best = sum;
        for k in min_len as usize..run.len() {
            sum += run[k] - run[k - min_len as usize];
            best = best.max(sum);
        }
        if best > 0 {
            ranked.push((best, d));
        }
    }
    ranked.sort_unstable_by_key(|r| std::cmp::Reverse(r.0));
    let mut picked: Vec<isize> = Vec::new();
    for (_, d) in ranked {
        if picked.iter().all(|p| (p - d).abs() > 3) {
            picked.push(d);
            if picked.len() == CANDIDATES {
                break;
            }
        }
    }

    // At each candidate (and its neighbours, as audio rarely lines up on
    // the word grid), average the bit errors over `smooth_secs` and find
    // the longest stretch under the limit, bridging short gaps.
    let half = ((opts.smooth_secs / FRAME_SECS) / 2.0).round() as isize;
    let max_gap = (opts.max_gap_secs / FRAME_SECS).round() as isize;
    let mut best: Option<(isize, isize, isize)> = None; // (len, a_start, d)
    for p in picked {
        for d in p - 1..=p + 1 {
            let (lo, hi) = (0.max(-d), na.min(nb - d));
            let n = hi - lo;
            if n < min_len {
                continue;
            }
            let mut prefix = vec![0u32; n as usize + 1];
            for k in 0..n {
                prefix[k as usize + 1] = prefix[k as usize] + bits(lo + k, d);
            }
            let good = |k: isize| {
                let (s, e) = ((k - half).max(0), (k + half + 1).min(n));
                let avg = (prefix[e as usize] - prefix[s as usize]) as f64 / (e - s) as f64;
                avg <= opts.max_bit_errors
            };
            let mut consider = |s: isize, e: isize| {
                let len = e - s;
                if best.is_none_or(|b| len > b.0) {
                    best = Some((len, lo + s, d));
                }
            };
            let mut current: Option<(isize, isize)> = None; // [s, e)
            for k in 0..n {
                if !good(k) {
                    continue;
                }
                current = match current {
                    Some((s, e)) if k - e <= max_gap => Some((s, k + 1)),
                    Some((s, e)) => {
                        consider(s, e);
                        Some((k, k + 1))
                    }
                    None => Some((k, k + 1)),
                };
            }
            if let Some((s, e)) = current {
                consider(s, e);
            }
        }
    }
    let (len, s, d) = best?;

    // Each word sums up the audio of the next few seconds (frame plus
    // Chromaprint's filters), so words just before the shared audio
    // already partly match: a stretch starts early by about that span and
    // ends on time. Measured on re-encoded episodes.
    let lead = |start: isize| ((LEAD_SECS / FRAME_SECS).round() as isize).min(start.max(0));
    let shift = lead(s).min(lead(s + d));
    let (s, len) = (s + shift, len - shift);
    if (len as f64) * FRAME_SECS < opts.min_secs {
        return None;
    }
    let e = s + len;
    Some(Match {
        a_start: a.time_of(s as usize),
        a_end: a.time_of(e as usize),
        b_start: b.time_of((s + d) as usize),
        b_end: b.time_of((e + d) as usize),
    })
}

/// How early a matched stretch starts (see the end of [`longest_match`]).
const LEAD_SECS: f64 = 1.3;
