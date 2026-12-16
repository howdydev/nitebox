//! Getting audio to fingerprint.
//!
//! Decoding is left to mpv, which the app already ships: it can write a
//! stretch of a video's audio as a mono WAV file at the fingerprint sample
//! rate (see [`mpv_extract_args`]). [`read_wav`] then loads it.

use std::io::{self, Read};
use std::path::Path;

use crate::fingerprint::SAMPLE_RATE;

/// Command-line arguments for `mpv` to write `[start, start+length)`
/// seconds of `input`'s audio to `out_wav` as mono at [`SAMPLE_RATE`], as
/// fast as possible and without video.
pub fn mpv_extract_args(input: &str, out_wav: &Path, start: f64, length: f64) -> Vec<String> {
    vec![
        "--no-config".into(),
        "--really-quiet".into(),
        "--vid=no".into(),
        "--sid=no".into(),
        "--untimed".into(),
        "--ao=pcm".into(),
        format!("--ao-pcm-file={}", out_wav.display()),
        "--ao-pcm-waveheader=yes".into(),
        "--audio-format=s16".into(),
        format!("--audio-samplerate={SAMPLE_RATE}"),
        "--audio-channels=mono".into(),
        format!("--start={start:.3}"),
        format!("--length={length:.3}"),
        input.into(),
    ]
}

/// Decoded audio: mono samples in -1..1.
#[derive(Debug, Clone, PartialEq)]
pub struct Pcm {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

impl Pcm {
    pub fn duration(&self) -> f64 {
        self.samples.len() as f64 / self.sample_rate as f64
    }

    /// Linear-interpolation resample; enough for fingerprinting.
    pub fn resample(&self, rate: u32) -> Pcm {
        if rate == self.sample_rate || self.samples.is_empty() {
            return Pcm {
                sample_rate: rate,
                samples: self.samples.clone(),
            };
        }
        let ratio = self.sample_rate as f64 / rate as f64;
        let n = (self.samples.len() as f64 / ratio) as usize;
        let samples = (0..n)
            .map(|i| {
                let x = i as f64 * ratio;
                let j = x as usize;
                let f = (x - j as f64) as f32;
                let a = self.samples[j];
                let b = *self.samples.get(j + 1).unwrap_or(&a);
                a + (b - a) * f
            })
            .collect();
        Pcm {
            sample_rate: rate,
            samples,
        }
    }
}

/// Read a PCM WAV file (8/16/24/32-bit integer or 32-bit float, any
/// channel count; channels are averaged to mono).
pub fn read_wav(path: &Path) -> io::Result<Pcm> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.read_to_end(&mut bytes)?;
    parse_wav(&bytes)
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_owned())
}

/// Format chunk fields: format tag, channels, sample rate, bits per sample.
type FmtChunk = (u16, u16, u32, u16);

pub fn parse_wav(b: &[u8]) -> io::Result<Pcm> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err(bad("not a WAV file"));
    }
    let (mut fmt, mut data): (Option<FmtChunk>, Option<&[u8]>) = (None, None);
    let mut pos = 12;
    while pos + 8 <= b.len() {
        let id = &b[pos..pos + 4];
        let size = u32::from_le_bytes(b[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body_start = pos + 8;
        // mpv streaming output may leave the data size as 0 or too large.
        let body_end = if id == b"data" && (size == 0 || body_start + size > b.len()) {
            b.len()
        } else {
            (body_start + size).min(b.len())
        };
        let body = &b[body_start..body_end];
        match id {
            b"fmt " if body.len() >= 16 => {
                let format = u16::from_le_bytes([body[0], body[1]]);
                let channels = u16::from_le_bytes([body[2], body[3]]);
                let rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
                let bits = u16::from_le_bytes([body[14], body[15]]);
                // WAVE_FORMAT_EXTENSIBLE: the real format is in the sub-format GUID.
                let format = if format == 0xFFFE && body.len() >= 26 {
                    u16::from_le_bytes([body[24], body[25]])
                } else {
                    format
                };
                fmt = Some((format, channels, rate, bits));
            }
            b"data" => data = Some(body),
            _ => {}
        }
        pos = body_end + (body_end - body_start) % 2;
    }
    let (format, channels, rate, bits) = fmt.ok_or_else(|| bad("no fmt chunk"))?;
    let data = data.ok_or_else(|| bad("no data chunk"))?;
    if channels == 0 {
        return Err(bad("zero channels"));
    }
    let width = (bits / 8) as usize;
    let sample = |s: &[u8]| -> Option<f32> {
        Some(match (format, bits) {
            (1, 8) => (s[0] as f32 - 128.0) / 128.0,
            (1, 16) => i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0,
            (1, 24) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
            (1, 32) => i32::from_le_bytes(s.try_into().ok()?) as f32 / 2_147_483_648.0,
            (3, 32) => f32::from_le_bytes(s.try_into().ok()?),
            _ => return None,
        })
    };
    let frame = width * channels as usize;
    let mut samples = Vec::with_capacity(data.len() / frame.max(1));
    for f in data.chunks_exact(frame) {
        let mut sum = 0.0;
        for c in f.chunks_exact(width) {
            sum += sample(c).ok_or_else(|| bad("unsupported sample format"))?;
        }
        samples.push(sum / channels as f32);
    }
    Ok(Pcm {
        sample_rate: rate,
        samples,
    })
}

/// Write mono 16-bit WAV (used by tests and tools).
pub fn write_wav(path: &Path, pcm: &Pcm) -> io::Result<()> {
    let data_len = (pcm.samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&pcm.sample_rate.to_le_bytes());
    out.extend_from_slice(&(pcm.sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in &pcm.samples {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    std::fs::write(path, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_roundtrip_and_resample() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let pcm = Pcm {
            sample_rate: 22_050,
            samples: (0..22_050)
                .map(|i| ((i % 100) as f32 / 100.0) - 0.5)
                .collect(),
        };
        write_wav(&p, &pcm).unwrap();
        let back = read_wav(&p).unwrap();
        assert_eq!(back.sample_rate, 22_050);
        assert_eq!(back.samples.len(), 22_050);
        assert!((back.samples[37] - pcm.samples[37]).abs() < 1e-3);
        let half = back.resample(11_025);
        assert_eq!(half.samples.len(), 11_025);
        assert!((half.duration() - 1.0).abs() < 1e-3);
    }

    #[test]
    fn stereo_float_is_downmixed() {
        // Build a stereo float WAV by hand: L=0.5, R=-0.25.
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF\0\0\0\0WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&3u16.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&8000u32.to_le_bytes());
        b.extend_from_slice(&64000u32.to_le_bytes());
        b.extend_from_slice(&8u16.to_le_bytes());
        b.extend_from_slice(&32u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&0u32.to_le_bytes()); // unknown size, as when streamed
        for _ in 0..4 {
            b.extend_from_slice(&0.5f32.to_le_bytes());
            b.extend_from_slice(&(-0.25f32).to_le_bytes());
        }
        let pcm = parse_wav(&b).unwrap();
        assert_eq!(pcm.samples, vec![0.125; 4]);
    }

    #[test]
    fn mpv_args() {
        let a = mpv_extract_args("http://127.0.0.1/x.mkv", Path::new("out.wav"), 0.0, 360.0);
        assert!(a.contains(&"--ao=pcm".to_string()));
        assert!(a.contains(&"--audio-samplerate=11025".to_string()));
        assert_eq!(a.last().unwrap(), "http://127.0.0.1/x.mkv");
    }
}
