//! Audio fingerprints in the style of Haitsma & Kalker (and Chromaprint):
//! one 32-bit word per frame, each bit saying whether the energy
//! difference between two neighbouring frequency bands grew or shrank
//! since the previous frame. The same audio gives (nearly) the same words
//! even after re-encoding, while different audio gives about half the bits
//! different, so shared stretches between two episodes stand out.

use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use serde::{Deserialize, Serialize};

use crate::audio::Pcm;

/// Rate audio is analysed at.
pub const SAMPLE_RATE: u32 = 11_025;
const FRAME: usize = 2048;
const HOP: usize = 512;
const BANDS: usize = 33;
const F_LOW: f32 = 300.0;
const F_HIGH: f32 = 3000.0;

/// Seconds per fingerprint word.
pub const FRAME_SECS: f64 = HOP as f64 / SAMPLE_RATE as f64;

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

struct Analyzer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    /// FFT bin edges of the bands (BANDS + 1 edges).
    edges: Vec<usize>,
}

impl Analyzer {
    fn new() -> Self {
        let fft = FftPlanner::new().plan_fft_forward(FRAME);
        let window = (0..FRAME)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (FRAME - 1) as f32).cos())
            .collect();
        // Log-spaced band edges between F_LOW and F_HIGH.
        let bin_hz = SAMPLE_RATE as f32 / FRAME as f32;
        let edges = (0..=BANDS)
            .map(|b| {
                let f = F_LOW * (F_HIGH / F_LOW).powf(b as f32 / BANDS as f32);
                (f / bin_hz).round() as usize
            })
            .collect();
        Self { fft, window, edges }
    }

    fn band_energies(&self, frame: &[f32], buf: &mut [Complex<f32>]) -> [f32; BANDS] {
        for (i, c) in buf.iter_mut().enumerate() {
            *c = Complex::new(frame[i] * self.window[i], 0.0);
        }
        self.fft.process(buf);
        let mut e = [0f32; BANDS];
        for (b, energy) in e.iter_mut().enumerate() {
            let (lo, hi) = (self.edges[b], self.edges[b + 1].max(self.edges[b] + 1));
            *energy = buf[lo..hi].iter().map(|c| c.norm_sqr()).sum();
        }
        e
    }
}

/// Fingerprint audio that starts `start` seconds into the video.
pub fn fingerprint(pcm: &Pcm, start: f64) -> Fingerprint {
    let pcm = if pcm.sample_rate == SAMPLE_RATE {
        pcm.clone()
    } else {
        pcm.resample(SAMPLE_RATE)
    };
    let a = Analyzer::new();
    let mut buf = vec![Complex::new(0.0, 0.0); FRAME];
    let mut words = Vec::new();
    let mut prev: Option<[f32; BANDS]> = None;
    let mut i = 0;
    while i + FRAME <= pcm.samples.len() {
        let e = a.band_energies(&pcm.samples[i..i + FRAME], &mut buf);
        if let Some(p) = prev {
            let mut w = 0u32;
            for m in 0..BANDS - 1 {
                let d = (e[m] - e[m + 1]) - (p[m] - p[m + 1]);
                if d > 0.0 {
                    w |= 1 << m;
                }
            }
            words.push(w);
        }
        prev = Some(e);
        i += HOP;
    }
    Fingerprint { start, words }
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
    /// Words this close (differing bits) count as the same audio.
    pub max_bit_errors: u32,
    /// Gaps of non-matching words this long are bridged.
    pub max_gap_secs: f64,
    /// Shorter shared stretches are ignored.
    pub min_secs: f64,
    /// Share of words in each second of a match that must match.
    pub min_density: f64,
}

impl Default for MatchOptions {
    fn default() -> Self {
        Self {
            max_bit_errors: 10,
            max_gap_secs: 2.0,
            min_secs: 10.0,
            min_density: 0.3,
        }
    }
}

const COARSE_STEP: usize = 4;
const CANDIDATES: usize = 5;
const MIN_PIECE_SECS: f64 = 1.5;

/// The longest stretch of audio shared by `a` and `b`, at any alignment.
pub fn longest_match(a: &Fingerprint, b: &Fingerprint, opts: &MatchOptions) -> Option<Match> {
    let (na, nb) = (a.words.len() as isize, b.words.len() as isize);
    if na == 0 || nb == 0 {
        return None;
    }
    let close = |x: u32, y: u32| (x ^ y).count_ones() <= opts.max_bit_errors;

    // Coarse pass: score every offset (b index - a index) on a subsample.
    let mut scores: Vec<(usize, isize)> = Vec::new();
    for d in -(na - 1)..nb {
        let lo = 0.max(-d);
        let hi = na.min(nb - d);
        let mut s = 0;
        let mut i = lo;
        while i < hi {
            if close(a.words[i as usize], b.words[(i + d) as usize]) {
                s += 1;
            }
            i += COARSE_STEP as isize;
        }
        if s > 0 {
            scores.push((s, d));
        }
    }
    scores.sort_unstable_by_key(|s| std::cmp::Reverse(s.0));
    // Keep the best few offsets that are not neighbours of each other.
    let mut picked: Vec<isize> = Vec::new();
    for (_, d) in scores {
        if picked.iter().all(|p| (p - d).abs() > 3) {
            picked.push(d);
            if picked.len() == CANDIDATES {
                break;
            }
        }
    }

    // Fine pass around each candidate. Random audio still matches the odd
    // word (about 1 in 40 at 10 bit errors), so a frame counts only where
    // most words in the second around it match; then the longest run of
    // such frames, with short gaps bridged, trimmed to its first and last
    // matching word.
    let max_gap = (opts.max_gap_secs / FRAME_SECS) as isize;
    let window = (1.0 / FRAME_SECS).round() as isize;
    let need = (window as f64 * opts.min_density).ceil() as isize;
    let mut best: Option<(isize, isize, isize)> = None; // (len, a_start, d)
    for p in picked {
        for d in p - 2..=p + 2 {
            let lo = 0.max(-d);
            let hi = na.min(nb - d);
            if hi <= lo {
                continue;
            }
            let hit: Vec<bool> = (lo..hi)
                .map(|i| close(a.words[i as usize], b.words[(i + d) as usize]))
                .collect();
            let mut prefix = vec![0isize; hit.len() + 1];
            for (k, h) in hit.iter().enumerate() {
                prefix[k + 1] = prefix[k] + *h as isize;
            }
            let n = hit.len() as isize;
            let dense = |k: isize| {
                let (s, e) = ((k - window / 2).max(0), (k + window / 2 + 1).min(n));
                prefix[e as usize] - prefix[s as usize] >= need.min(e - s)
            };
            let mut consider = |s: isize, e: isize| {
                // Trim to actual matching words.
                let s = (s..=e).find(|&k| hit[k as usize]).unwrap_or(s);
                let e = (s..=e).rev().find(|&k| hit[k as usize]).unwrap_or(e);
                let len = e - s + 1;
                if best.is_none_or(|b| len > b.0) {
                    best = Some((len, s + lo, d));
                }
            };
            // Stretches of dense frames. Ones shorter than MIN_PIECE_SECS are
            // chance (a note both happen to play), not shared audio.
            let min_piece = (MIN_PIECE_SECS / FRAME_SECS) as isize;
            let mut pieces: Vec<(isize, isize)> = Vec::new();
            let mut k = 0;
            while k < n {
                if dense(k) {
                    let s = k;
                    while k < n && dense(k) {
                        k += 1;
                    }
                    if k - s >= min_piece {
                        pieces.push((s, k - 1));
                    }
                }
                k += 1;
            }
            // Join pieces across short gaps (brief dropouts within a match).
            let mut run: Option<(isize, isize)> = None;
            for (s, e) in pieces {
                run = match run {
                    Some((rs, re)) if s - re <= max_gap => Some((rs, e)),
                    Some((rs, re)) => {
                        consider(rs, re);
                        Some((s, e))
                    }
                    None => Some((s, e)),
                };
            }
            if let Some((rs, re)) = run {
                consider(rs, re);
            }
        }
    }
    let (len, s, d) = best?;
    let secs = len as f64 * FRAME_SECS;
    if secs < opts.min_secs {
        return None;
    }
    let e = s + len; // exclusive
    Some(Match {
        a_start: a.time_of(s as usize),
        a_end: a.time_of(e as usize),
        b_start: b.time_of((s + d) as usize),
        b_end: b.time_of((e + d) as usize),
    })
}
