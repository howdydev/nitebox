//! Stream attribute parsing and ranking.
//!
//! Everything here is pure: no I/O, no clock. Attributes are parsed from the
//! free-text fields add-ons use (`name`, `title`, `description`,
//! `behaviorHints.filename`) and from `behaviorHints.videoSize`.
//!
//! Ranking order:
//! 1. known cached on the user's debrid service (an input set of info hashes),
//! 2. resolution, highest first,
//! 3. size, largest first,
//! 4. codec, by configurable preference,
//! 5. original position (stable tie-break).

use crate::models::{Stream, StreamSource};
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum Resolution {
    P240,
    P360,
    P480,
    P576,
    P720,
    P1080,
    P1440,
    P2160,
    P4320,
}

impl Resolution {
    pub fn label(self) -> &'static str {
        match self {
            Resolution::P240 => "240p",
            Resolution::P360 => "360p",
            Resolution::P480 => "480p",
            Resolution::P576 => "576p",
            Resolution::P720 => "720p",
            Resolution::P1080 => "1080p",
            Resolution::P1440 => "1440p",
            Resolution::P2160 => "4K",
            Resolution::P4320 => "8K",
        }
    }

    fn from_height(h: u32) -> Option<Self> {
        Some(match h {
            240 => Resolution::P240,
            360 => Resolution::P360,
            480 => Resolution::P480,
            576 => Resolution::P576,
            720 => Resolution::P720,
            1080 => Resolution::P1080,
            1440 => Resolution::P1440,
            2160 => Resolution::P2160,
            4320 => Resolution::P4320,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum VideoCodec {
    Av1,
    Hevc,
    H264,
    Vp9,
    Mpeg4,
    Mpeg2,
}

impl VideoCodec {
    pub fn label(self) -> &'static str {
        match self {
            VideoCodec::Av1 => "AV1",
            VideoCodec::Hevc => "HEVC",
            VideoCodec::H264 => "H.264",
            VideoCodec::Vp9 => "VP9",
            VideoCodec::Mpeg4 => "MPEG-4",
            VideoCodec::Mpeg2 => "MPEG-2",
        }
    }

    /// Parse a user-facing name such as `hevc`, `x265`, `h264`, `av1`.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        CODEC_TOKENS
            .iter()
            .find(|(_, toks)| toks.contains(&s.as_str()))
            .map(|(c, _)| *c)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum HdrFormat {
    DolbyVision,
    Hdr10Plus,
    Hdr10,
    Hlg,
    /// HDR of an unspecified flavour.
    Hdr,
}

impl HdrFormat {
    pub fn label(self) -> &'static str {
        match self {
            HdrFormat::DolbyVision => "DV",
            HdrFormat::Hdr10Plus => "HDR10+",
            HdrFormat::Hdr10 => "HDR10",
            HdrFormat::Hlg => "HLG",
            HdrFormat::Hdr => "HDR",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum AudioFormat {
    Atmos,
    TrueHd,
    DtsX,
    DtsHdMa,
    Dts,
    Eac3,
    Ac3,
    Aac,
    Flac,
    Opus,
}

impl AudioFormat {
    pub fn label(self) -> &'static str {
        match self {
            AudioFormat::Atmos => "Atmos",
            AudioFormat::TrueHd => "TrueHD",
            AudioFormat::DtsX => "DTS:X",
            AudioFormat::DtsHdMa => "DTS-HD MA",
            AudioFormat::Dts => "DTS",
            AudioFormat::Eac3 => "DD+",
            AudioFormat::Ac3 => "DD",
            AudioFormat::Aac => "AAC",
            AudioFormat::Flac => "FLAC",
            AudioFormat::Opus => "Opus",
        }
    }
}

/// Everything the UI may want to show as badges for one stream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct StreamAttributes {
    /// Info hash is in the caller's set of debrid-cached hashes.
    pub cached: bool,
    pub resolution: Option<Resolution>,
    pub hdr: Vec<HdrFormat>,
    pub codec: Option<VideoCodec>,
    /// From `behaviorHints.videoSize`, else parsed from text like "12.3 GB".
    pub size_bytes: Option<u64>,
    pub audio: Vec<AudioFormat>,
    /// Channel layout such as "5.1" or "7.1".
    pub channels: Option<String>,
}

impl StreamAttributes {
    /// Short labels in display order, e.g. `["Cached", "4K", "DV", "HEVC", "12.3 GB", "Atmos", "7.1"]`.
    pub fn badges(&self) -> Vec<String> {
        let mut b = Vec::new();
        if self.cached {
            b.push("Cached".to_owned());
        }
        if let Some(r) = self.resolution {
            b.push(r.label().to_owned());
        }
        b.extend(self.hdr.iter().map(|h| h.label().to_owned()));
        if let Some(c) = self.codec {
            b.push(c.label().to_owned());
        }
        if let Some(s) = self.size_bytes {
            b.push(format_size(s));
        }
        b.extend(self.audio.iter().map(|a| a.label().to_owned()));
        if let Some(ch) = &self.channels {
            b.push(ch.clone());
        }
        b
    }
}

/// Human-readable size with binary units, e.g. `12.3 GB`.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankingConfig {
    /// Preferred codecs, best first. Codecs not listed (and unknown codecs)
    /// rank after all listed ones.
    pub codec_preference: Vec<VideoCodec>,
}

impl Default for RankingConfig {
    fn default() -> Self {
        Self {
            codec_preference: vec![VideoCodec::Hevc, VideoCodec::Av1, VideoCodec::H264],
        }
    }
}

impl RankingConfig {
    fn codec_rank(&self, c: Option<VideoCodec>) -> usize {
        c.and_then(|c| self.codec_preference.iter().position(|p| *p == c))
            .unwrap_or(self.codec_preference.len())
    }
}

/// A ranked item with its parsed attributes.
#[derive(Debug, Clone, PartialEq)]
pub struct Ranked<T> {
    pub item: T,
    pub attrs: StreamAttributes,
    /// Position in the input, used as the final tie-break.
    pub original_index: usize,
}

/// Info hash of a torrent stream, lower-cased.
pub fn info_hash(stream: &Stream) -> Option<String> {
    match &stream.source {
        StreamSource::Torrent { info_hash, .. } => Some(info_hash.to_ascii_lowercase()),
        _ => None,
    }
}

/// Parse attributes of one stream. `cached_hashes` should be lower-case.
pub fn parse_attributes(stream: &Stream, cached_hashes: &HashSet<String>) -> StreamAttributes {
    let text = [
        &stream.name,
        &stream.title,
        &stream.description,
        &stream.behavior_hints.filename,
    ]
    .into_iter()
    .flatten()
    .map(|s| s.to_lowercase())
    .collect::<Vec<_>>()
    .join("\n");
    StreamAttributes {
        cached: info_hash(stream).is_some_and(|h| cached_hashes.contains(&h)),
        resolution: parse_resolution(&text),
        hdr: parse_hdr(&text),
        codec: parse_codec(&text),
        size_bytes: stream
            .behavior_hints
            .video_size
            .filter(|s| *s > 0)
            .or_else(|| parse_size(&text)),
        audio: parse_audio(&text),
        channels: parse_channels(&text),
    }
}

/// Order two parsed streams. `Less` means `a` ranks before (better than) `b`.
pub fn compare(a: &StreamAttributes, b: &StreamAttributes, config: &RankingConfig) -> Ordering {
    b.cached
        .cmp(&a.cached)
        .then_with(|| b.resolution.cmp(&a.resolution))
        .then_with(|| b.size_bytes.cmp(&a.size_bytes))
        .then_with(|| config.codec_rank(a.codec).cmp(&config.codec_rank(b.codec)))
}

/// Rank arbitrary items that contain a stream (e.g. streams tagged with the
/// add-on that returned them). Ties keep input order.
pub fn rank_by<T>(
    items: Vec<T>,
    stream_of: impl Fn(&T) -> &Stream,
    cached_hashes: &HashSet<String>,
    config: &RankingConfig,
) -> Vec<Ranked<T>> {
    let cached: HashSet<String> = cached_hashes
        .iter()
        .map(|h| h.to_ascii_lowercase())
        .collect();
    let mut ranked: Vec<Ranked<T>> = items
        .into_iter()
        .enumerate()
        .map(|(i, item)| {
            let attrs = parse_attributes(stream_of(&item), &cached);
            Ranked {
                item,
                attrs,
                original_index: i,
            }
        })
        .collect();
    ranked.sort_by(|a, b| {
        compare(&a.attrs, &b.attrs, config).then(a.original_index.cmp(&b.original_index))
    });
    ranked
}

/// Rank plain streams.
pub fn rank_streams(
    streams: Vec<Stream>,
    cached_hashes: &HashSet<String>,
    config: &RankingConfig,
) -> Vec<Ranked<Stream>> {
    rank_by(streams, |s| s, cached_hashes, config)
}

// ---------------------------------------------------------------------------
// Text parsing helpers. `text` is always lower-case.

/// Whether `needle` occurs in `hay` as a token: not preceded by a letter or
/// digit, and not followed by a letter or `+` (digits may follow, so `ddp`
/// matches `ddp5.1`). Needles that start/end with punctuation skip the
/// corresponding check.
fn has_token(hay: &str, needle: &str) -> bool {
    let bytes = hay.as_bytes();
    let check_lead = needle
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric);
    let check_trail = needle
        .as_bytes()
        .last()
        .is_some_and(u8::is_ascii_alphanumeric);
    hay.match_indices(needle).any(|(i, _)| {
        let end = i + needle.len();
        let lead_ok = !check_lead || i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        let trail_ok = !check_trail
            || end >= bytes.len()
            || !(bytes[end].is_ascii_alphabetic() || bytes[end] == b'+');
        lead_ok && trail_ok
    })
}

fn any_token(hay: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| has_token(hay, n))
}

fn parse_resolution(text: &str) -> Option<Resolution> {
    let bytes = text.as_bytes();
    let mut best: Option<Resolution> = None;
    let mut i = 0;
    // `<digits>p` / `<digits>i`, e.g. 1080p, 2160p, 1080i.
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let after = bytes.get(i).copied();
            let after2 = bytes.get(i + 1).copied();
            if matches!(after, Some(b'p' | b'i'))
                && !after2.is_some_and(|c| c.is_ascii_alphabetic())
                && let Some(r) = text[start..i]
                    .parse()
                    .ok()
                    .and_then(Resolution::from_height)
            {
                best = best.max(Some(r));
            }
        } else {
            i += 1;
        }
    }
    let words = [
        (Resolution::P4320, &["8k", "4320p"][..]),
        (Resolution::P2160, &["4k", "uhd"][..]),
        (Resolution::P1440, &["qhd"][..]),
        (Resolution::P1080, &["fhd"][..]),
    ];
    for (r, toks) in words {
        if any_token(text, toks) {
            best = best.max(Some(r));
        }
    }
    best
}

const CODEC_TOKENS: [(VideoCodec, &[&str]); 6] = [
    (VideoCodec::Av1, &["av1"]),
    (
        VideoCodec::Hevc,
        &["hevc", "x265", "h265", "h.265", "h 265"],
    ),
    (VideoCodec::H264, &["x264", "h264", "h.264", "h 264", "avc"]),
    (VideoCodec::Vp9, &["vp9"]),
    (VideoCodec::Mpeg4, &["xvid", "divx"]),
    (VideoCodec::Mpeg2, &["mpeg2", "mpeg-2"]),
];

fn parse_codec(text: &str) -> Option<VideoCodec> {
    CODEC_TOKENS
        .iter()
        .find(|(_, toks)| any_token(text, toks))
        .map(|(c, _)| *c)
}

fn parse_hdr(text: &str) -> Vec<HdrFormat> {
    let mut out = Vec::new();
    if any_token(
        text,
        &[
            "dv",
            "dovi",
            "dolby vision",
            "dolby.vision",
            "dolbyvision",
            "dolby-vision",
        ],
    ) {
        out.push(HdrFormat::DolbyVision);
    }
    if any_token(text, &["hdr10+", "hdr10plus", "hdr10 plus"]) {
        out.push(HdrFormat::Hdr10Plus);
    }
    if has_token(text, "hdr10") {
        out.push(HdrFormat::Hdr10);
    }
    if has_token(text, "hlg") {
        out.push(HdrFormat::Hlg);
    }
    if !out
        .iter()
        .any(|h| matches!(h, HdrFormat::Hdr10 | HdrFormat::Hdr10Plus))
        && has_token(text, "hdr")
    {
        // Plain "HDR" (also matches inside "hdr10", which is handled above).
        out.push(HdrFormat::Hdr);
    }
    out
}

fn parse_audio(text: &str) -> Vec<AudioFormat> {
    let mut out = Vec::new();
    let mut push = |cond: bool, f| {
        if cond {
            out.push(f)
        }
    };
    push(has_token(text, "atmos"), AudioFormat::Atmos);
    push(any_token(text, &["truehd", "true-hd"]), AudioFormat::TrueHd);
    let dts_x = any_token(text, &["dts-x", "dtsx", "dts:x"]);
    let dts_hd = any_token(text, &["dts-hd", "dtshd", "dts-hdma", "dts-ma"]);
    push(dts_x, AudioFormat::DtsX);
    push(dts_hd, AudioFormat::DtsHdMa);
    push(
        !dts_x && !dts_hd && has_token(text, "dts"),
        AudioFormat::Dts,
    );
    let eac3 = any_token(
        text,
        &[
            "ddp",
            "dd+",
            "eac3",
            "e-ac-3",
            "e-ac3",
            "dolby digital plus",
        ],
    );
    push(eac3, AudioFormat::Eac3);
    push(
        !eac3 && any_token(text, &["dd", "ac3", "ac-3", "dolby digital"]),
        AudioFormat::Ac3,
    );
    push(has_token(text, "aac"), AudioFormat::Aac);
    push(has_token(text, "flac"), AudioFormat::Flac);
    push(has_token(text, "opus"), AudioFormat::Opus);
    out
}

fn parse_channels(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for ch in ["7.1", "5.1", "2.0"] {
        for (i, _) in text.match_indices(ch) {
            let end = i + ch.len();
            let lead_ok = i == 0 || !(bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'.');
            let trail_ok =
                end >= bytes.len() || !(bytes[end].is_ascii_digit() || bytes[end] == b'.');
            if lead_ok && trail_ok {
                return Some(ch.to_owned());
            }
        }
    }
    None
}

/// First `<number> <unit>` occurrence, e.g. `12.3 GB`, `850MB`, `1,4 GiB`.
fn parse_size(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit()
            || (i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'.'))
        {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.' || bytes[i] == b',')
        {
            i += 1;
        }
        let number = text[start..i].replace(',', ".");
        let mut j = i;
        while j < bytes.len() && bytes[j] == b' ' {
            j += 1;
        }
        let unit_start = j;
        while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
            j += 1;
        }
        let mult: Option<u64> = match &text[unit_start..j] {
            "kb" | "kib" => Some(1 << 10),
            "mb" | "mib" => Some(1 << 20),
            "gb" | "gib" => Some(1 << 30),
            "tb" | "tib" => Some(1 << 40),
            _ => None,
        };
        if let (Some(mult), Ok(n)) = (mult, number.parse::<f64>())
            && n > 0.0
        {
            return Some((n * mult as f64).round() as u64);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::StreamBehaviorHints;

    fn stream(name: &str, title: &str) -> Stream {
        Stream {
            source: StreamSource::Url {
                url: "https://media.example/v.mkv".into(),
            },
            name: Some(name.into()),
            title: Some(title.into()),
            description: None,
            subtitles: vec![],
            behavior_hints: StreamBehaviorHints::default(),
        }
    }

    fn torrent(hash: &str, title: &str) -> Stream {
        Stream {
            source: StreamSource::Torrent {
                info_hash: hash.into(),
                file_idx: None,
                sources: vec![],
            },
            ..stream("", title)
        }
    }

    fn attrs(title: &str) -> StreamAttributes {
        parse_attributes(&stream("", title), &HashSet::new())
    }

    #[test]
    fn resolutions() {
        assert_eq!(
            attrs("Movie.2019.2160p.WEB-DL").resolution,
            Some(Resolution::P2160)
        );
        assert_eq!(
            attrs("Some Film 4K HDR").resolution,
            Some(Resolution::P2160)
        );
        assert_eq!(attrs("UHD BluRay").resolution, Some(Resolution::P2160));
        assert_eq!(attrs("film_1080p_x264").resolution, Some(Resolution::P1080));
        assert_eq!(attrs("film [1080i]").resolution, Some(Resolution::P1080));
        assert_eq!(attrs("film 720p").resolution, Some(Resolution::P720));
        assert_eq!(attrs("film 480p").resolution, Some(Resolution::P480));
        assert_eq!(attrs("film 8K").resolution, Some(Resolution::P4320));
        assert_eq!(attrs("no resolution here 1080").resolution, None);
        assert_eq!(attrs("x1080p").resolution, None, "glued to a letter");
        assert_eq!(attrs("a4k").resolution, None);
        assert_eq!(
            attrs("1080p (from 2160p source)").resolution,
            Some(Resolution::P2160)
        );
    }

    #[test]
    fn codecs() {
        assert_eq!(attrs("Film.1080p.x265-GRP").codec, Some(VideoCodec::Hevc));
        assert_eq!(attrs("Film 1080p HEVC").codec, Some(VideoCodec::Hevc));
        assert_eq!(attrs("Film.H.264").codec, Some(VideoCodec::H264));
        assert_eq!(attrs("Film AVC").codec, Some(VideoCodec::H264));
        assert_eq!(attrs("Film AV1 Opus").codec, Some(VideoCodec::Av1));
        assert_eq!(attrs("Film XviD").codec, Some(VideoCodec::Mpeg4));
        assert_eq!(attrs("Film avcodec").codec, None);
        assert_eq!(VideoCodec::parse("x265"), Some(VideoCodec::Hevc));
        assert_eq!(VideoCodec::parse("AV1"), Some(VideoCodec::Av1));
        assert_eq!(VideoCodec::parse("nope"), None);
    }

    #[test]
    fn hdr_and_audio() {
        let a = attrs("Film 2160p DV HDR10+ TrueHD Atmos 7.1");
        assert_eq!(a.hdr, vec![HdrFormat::DolbyVision, HdrFormat::Hdr10Plus]);
        assert_eq!(a.audio, vec![AudioFormat::Atmos, AudioFormat::TrueHd]);
        assert_eq!(a.channels.as_deref(), Some("7.1"));

        let b = attrs("Film.2160p.HDR10.DDP5.1");
        assert_eq!(b.hdr, vec![HdrFormat::Hdr10]);
        assert_eq!(b.audio, vec![AudioFormat::Eac3]);
        assert_eq!(b.channels.as_deref(), Some("5.1"));

        let c = attrs("Film HDR DTS-HD MA 5.1 DVDRip");
        assert_eq!(c.hdr, vec![HdrFormat::Hdr]);
        assert_eq!(c.audio, vec![AudioFormat::DtsHdMa]);

        let d = attrs("Film DD+ 2.0 AAC");
        assert_eq!(d.audio, vec![AudioFormat::Eac3, AudioFormat::Aac]);
        assert_eq!(attrs("Film.AC3.5.1").audio, vec![AudioFormat::Ac3]);
        assert_eq!(attrs("Film H.264").channels, None);
    }

    #[test]
    fn sizes() {
        assert_eq!(
            attrs("Film 12.3 GB").size_bytes,
            Some((12.3 * (1u64 << 30) as f64).round() as u64)
        );
        assert_eq!(attrs("Film 850MB").size_bytes, Some(850 << 20));
        assert_eq!(attrs("Film 1,5 GiB").size_bytes, Some(3 << 29));
        assert_eq!(attrs("Film 💾 2 GB 👤 5").size_bytes, Some(2 << 30));
        assert_eq!(attrs("Film 2 goats").size_bytes, None);
        assert_eq!(attrs("Film H.264 1080p").size_bytes, None);

        let mut s = stream("", "Film 1 GB");
        s.behavior_hints.video_size = Some(42);
        assert_eq!(
            parse_attributes(&s, &HashSet::new()).size_bytes,
            Some(42),
            "videoSize wins"
        );
        assert_eq!(format_size(42), "42 B");
        assert_eq!(format_size(13_207_024_435), "12.3 GB");
    }

    #[test]
    fn filename_and_description_are_parsed() {
        let mut s = stream("Add-on", "");
        s.behavior_hints.filename = Some("Film.2019.720p.x264.mkv".into());
        s.description = Some("HDR10".into());
        let a = parse_attributes(&s, &HashSet::new());
        assert_eq!(a.resolution, Some(Resolution::P720));
        assert_eq!(a.codec, Some(VideoCodec::H264));
        assert_eq!(a.hdr, vec![HdrFormat::Hdr10]);
    }

    #[test]
    fn badges() {
        let hash = "ABCDEF0123456789ABCDEF0123456789ABCDEF01";
        let cached: HashSet<String> = [hash.to_owned()].into();
        let ranked = rank_streams(
            vec![torrent(hash, "Film 2160p DV x265 12.3 GB Atmos 7.1")],
            &cached,
            &RankingConfig::default(),
        );
        assert_eq!(
            ranked[0].attrs.badges(),
            ["Cached", "4K", "DV", "HEVC", "12.3 GB", "Atmos", "7.1"]
        );
    }

    fn order(titles: &[&str], cached: &[&str], config: &RankingConfig) -> Vec<usize> {
        let streams = titles
            .iter()
            .enumerate()
            .map(|(i, t)| torrent(&format!("{i:040}"), t))
            .collect();
        let cached = cached.iter().map(|s| (*s).to_owned()).collect();
        rank_streams(streams, &cached, config)
            .iter()
            .map(|r| r.original_index)
            .collect()
    }

    #[test]
    fn ranks_by_cached_resolution_size_codec_then_input_order() {
        let cfg = RankingConfig::default();
        // Resolution beats size.
        assert_eq!(
            order(
                &["720p 30 GB", "2160p 5 GB", "1080p 10 GB", "unknown 50 GB"],
                &[],
                &cfg
            ),
            [1, 2, 0, 3]
        );
        // Cached beats resolution.
        let h1 = format!("{:040}", 1);
        assert_eq!(order(&["2160p", "720p"], &[&h1], &cfg), [1, 0]);
        // Size within a resolution; unknown size last.
        assert_eq!(
            order(&["1080p", "1080p 2 GB", "1080p 8 GB"], &[], &cfg),
            [2, 1, 0]
        );
        // Codec preference within same resolution and size.
        assert_eq!(
            order(
                &["1080p x264", "1080p AV1", "1080p HEVC", "1080p"],
                &[],
                &cfg
            ),
            [2, 1, 0, 3]
        );
        let h264_first = RankingConfig {
            codec_preference: vec![VideoCodec::H264, VideoCodec::Hevc],
        };
        assert_eq!(
            order(&["1080p AV1", "1080p HEVC", "1080p x264"], &[], &h264_first),
            [2, 1, 0]
        );
        // Stable tie-break.
        assert_eq!(
            order(&["1080p a", "1080p b", "1080p c"], &[], &cfg),
            [0, 1, 2]
        );
    }

    #[test]
    fn cached_hashes_are_case_insensitive_and_only_for_torrents() {
        let upper = "ABCDEF0123456789ABCDEF0123456789ABCDEF01";
        let cached: HashSet<String> = [upper.to_ascii_lowercase()].into();
        assert!(parse_attributes(&torrent(upper, ""), &cached).cached);
        let ranked = rank_streams(
            vec![torrent(&upper.to_ascii_lowercase(), "")],
            &[upper.to_owned()].into(),
            &RankingConfig::default(),
        );
        assert!(ranked[0].attrs.cached);
        assert!(!parse_attributes(&stream("", upper), &cached).cached);
    }
}
