//! Interface sounds: a soft tick when focus moves, a click on select, a
//! lower blip on Back, and the Surprise me reel (a ratchet that slows with
//! the posters, then a whoosh and shimmer when it lands).
//!
//! An experiment that may be dropped again, so it all lives here: remove
//! this file, its calls (`crate::sounds::`), the Settings rows
//! (`RowId::UiSounds`/`UiSoundVolume`), `Settings::interface` and the
//! Android `NiteboxSounds.java` to take it out.
//!
//! Every sound is synthesised here at start-up (no sample files, so no
//! licences). Sounds never play while a video (or trailer) is showing.
//! Windows mixes them onto a `waveOut` stream, Android plays them through a `SoundPool`;
//! other systems stay silent for now.

use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// On by default on TV (where they help most), off on PC.
pub const DEFAULT_ON: bool = cfg!(target_os = "android");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    /// Focus moved.
    Move,
    /// A button or card was chosen.
    Select,
    /// Back / close.
    Back,
    /// One poster passing on the Surprise me reel.
    Ratchet,
    /// The reel landed on the pick.
    Land,
}

impl Sound {
    const ALL: [Self; 5] = [
        Self::Move,
        Self::Select,
        Self::Back,
        Self::Ratchet,
        Self::Land,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

static ON: AtomicBool = AtomicBool::new(DEFAULT_ON);
static VOLUME: AtomicU8 = AtomicU8::new(60);
/// A video is showing.
static QUIET: AtomicBool = AtomicBool::new(false);
/// Bumped to cancel a running reel.
static SPIN_GEN: AtomicU64 = AtomicU64::new(0);

/// Whether sounds are on in these settings.
pub fn enabled(s: &mp_core::settings::Settings) -> bool {
    s.interface.sounds.unwrap_or(DEFAULT_ON)
}

/// Apply the settings (called whenever they change).
pub fn configure(s: &mp_core::settings::Settings) {
    static FIRST: AtomicBool = AtomicBool::new(true);
    let (on, vol) = (enabled(s), s.interface.sound_volume.min(100));
    let was = (
        ON.swap(on, Ordering::Relaxed),
        VOLUME.swap(vol, Ordering::Relaxed),
    );
    // Turned on or louder/quieter in Settings: let it be heard.
    if !FIRST.swap(false, Ordering::Relaxed) && was != (on, vol) && on {
        play(Sound::Select);
    }
}

/// Silence everything while a video plays (and stop a running reel).
pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, Ordering::Relaxed);
    if quiet {
        stop_spin();
    }
}

fn audible() -> bool {
    ON.load(Ordering::Relaxed)
        && !QUIET.load(Ordering::Relaxed)
        && VOLUME.load(Ordering::Relaxed) > 0
}

pub fn play(sound: Sound) {
    if !audible() {
        return;
    }
    static TX: OnceLock<Mutex<Sender<(Sound, u8)>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = channel::<(Sound, u8)>();
        // Its own thread: opening the audio device can take a moment.
        let _ = std::thread::Builder::new()
            .name("ui-sounds".into())
            .spawn(move || {
                let mut out = backend::Out::new();
                let mut busy = false;
                loop {
                    let msg = if busy {
                        match rx.recv_timeout(Duration::from_millis(3)) {
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                            r => r.ok(),
                        }
                    } else {
                        match rx.recv() {
                            Ok(m) => Some(m),
                            Err(_) => return,
                        }
                    };
                    if let Some((s, v)) = msg {
                        out.play(s, v);
                    }
                    busy = out.pump();
                }
            });
        Mutex::new(tx)
    });
    let vol = VOLUME.load(Ordering::Relaxed);
    if let Ok(tx) = tx.lock() {
        let _ = tx.send((sound, vol));
    }
}

/// The sound for a key, remote or gamepad command outside the player:
/// a tick when focus moved, a click on select, a blip on Back.
pub fn after_command(cmd: crate::input::Command, focus_moved: bool, handled: bool) {
    use crate::input::Command as C;
    match cmd {
        C::Up | C::Down | C::Left | C::Right | C::Next | C::Prev if focus_moved => {
            play(Sound::Move)
        }
        C::Activate if handled => play(Sound::Select),
        C::Back if handled => play(Sound::Back),
        _ => {}
    }
}

/// The reel starts: tick once per poster passing the centre, following the
/// reel's easing (`SurpriseScreen`'s `animate pos`), then land.
pub fn spin(duration: Duration, cells: usize) {
    let gen_ = SPIN_GEN.fetch_add(1, Ordering::Relaxed) + 1;
    if !audible() || cells == 0 {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("ui-sounds-reel".into())
        .spawn(move || {
            let start = Instant::now();
            let total = duration.as_secs_f32().max(0.1);
            let mut passed = 0usize;
            let mut last_tick: Option<Instant> = None;
            loop {
                if SPIN_GEN.load(Ordering::Relaxed) != gen_ || !audible() {
                    return;
                }
                let t = start.elapsed().as_secs_f32() / total;
                if t >= 1.0 {
                    break;
                }
                // Posters whose centre has crossed the middle of the window.
                let pos = reel_ease(t) * cells as f32;
                let now_passed = ((pos + 0.5).floor() as usize).min(cells);
                if now_passed > passed {
                    passed = now_passed;
                    // A real ratchet can't click faster than its teeth.
                    if last_tick.is_none_or(|l| l.elapsed() >= Duration::from_millis(34)) {
                        last_tick = Some(Instant::now());
                        play(Sound::Ratchet);
                    }
                }
                std::thread::sleep(Duration::from_millis(6));
            }
            play(Sound::Land);
        });
}

/// Stop the reel's sounds (overlay closed).
pub fn stop_spin() {
    SPIN_GEN.fetch_add(1, Ordering::Relaxed);
}

/// `cubic-bezier(0.1, 0.72, 0.1, 1)` at time `t` (0..1): keep in step with
/// the reel's animation in `ui/screens/surprise.slint`.
fn reel_ease(t: f32) -> f32 {
    cubic_bezier(0.1, 0.72, 0.1, 1.0, t)
}

fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let b = |a: f32, c: f32, s: f32| {
        let m = 1.0 - s;
        3.0 * m * m * s * a + 3.0 * m * s * s * c + s * s * s
    };
    // Find s where bx(s) == x (bisection: monotonic for 0 <= x1, x2 <= 1).
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..30 {
        let mid = 0.5 * (lo + hi);
        if b(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    b(y1, y2, 0.5 * (lo + hi))
}

// ---- synthesis -------------------------------------------------------------
//
// The aim is the feel of a TV console's interface: soft, warm, short taps
// (a resonant filtered-noise click with a little low body), a touch of room
// reverb on the bigger sounds, and nothing that reads as a "beep".

const RATE: u32 = 44_100;

/// Tiny deterministic noise source.
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// State-variable filter.
#[derive(Default)]
struct Svf {
    low: f32,
    band: f32,
}

impl Svf {
    /// One step; returns (low-pass, band-pass).
    fn step(&mut self, input: f32, freq: f32, q: f32) -> (f32, f32) {
        let f = 2.0 * (std::f32::consts::PI * freq.min(RATE as f32 / 6.0) / RATE as f32).sin();
        let high = input - self.low - self.band / q;
        self.band += f * high;
        self.low += f * self.band;
        (self.low, self.band)
    }
}

fn buf(secs: f32) -> Vec<f32> {
    vec![0.0; (secs * RATE as f32) as usize]
}

fn at_sample(at: f32) -> usize {
    (at * RATE as f32) as usize
}

/// A soft tap: a very short noise burst ringing through a resonant
/// band-pass at `freq`, like a fingertip on wood (low Q) or glass (high Q).
fn tap(out: &mut [f32], at: f32, freq: f32, q: f32, decay: f32, gain: f32, seed: u32) {
    let mut n = Noise(seed | 1);
    let mut f = Svf::default();
    let start = at_sample(at);
    // Band-pass gain grows with Q; level it out.
    let norm = 2.0 / q.sqrt();
    for (i, s) in out.iter_mut().enumerate().skip(start) {
        let t = (i - start) as f32 / RATE as f32;
        let burst = if t < 0.0015 {
            n.next() * (1.0 - t / 0.0015)
        } else {
            0.0
        };
        let env = (-t / decay).exp();
        if env < 1e-4 && t > 0.002 {
            break;
        }
        *s += gain * norm * env * f.step(burst, freq, q).1;
    }
}

/// A low sine "body" gliding from `f0` to `f1`, with a soft attack.
fn body(out: &mut [f32], at: f32, f0: f32, f1: f32, decay: f32, gain: f32) {
    let start = at_sample(at);
    let mut phase = 0.0f32;
    for (i, s) in out.iter_mut().enumerate().skip(start) {
        let t = (i - start) as f32 / RATE as f32;
        let glide = (t / (decay * 2.0)).min(1.0);
        let freq = f0 + (f1 - f0) * glide;
        phase += TAU * freq / RATE as f32;
        let env = (t / 0.0025).min(1.0) * (-t / decay).exp();
        if env < 1e-4 && t > 0.01 {
            break;
        }
        *s += gain * env * phase.sin();
    }
}

/// A warm pad note: slow attack, long decay, two slightly detuned voices
/// and a quiet octave.
fn bloom(out: &mut [f32], at: f32, freq: f32, attack: f32, decay: f32, gain: f32) {
    let start = at_sample(at);
    for (i, s) in out.iter_mut().enumerate().skip(start) {
        let t = (i - start) as f32 / RATE as f32;
        let env = (t / attack).min(1.0).powf(1.5) * (-t / decay).exp();
        let v = (TAU * freq * t).sin()
            + 0.7 * (TAU * freq * 1.003 * t).sin()
            + 0.18 * (TAU * freq * 2.0 * t).sin();
        *s += gain * env * v / 1.88;
    }
}

/// Gentle one-pole low-pass over the whole sound: takes the edge off.
fn soften(v: &mut [f32], cutoff: f32) {
    let a = 1.0 - (-TAU * cutoff / RATE as f32).exp();
    let mut y = 0.0f32;
    for s in v.iter_mut() {
        y += a * (*s - y);
        *s = y;
    }
}

/// A small, dark room (Schroeder: four combs, two all-passes), mixed in
/// at `wet`. Grows the sound by `tail` seconds.
fn room(v: &mut Vec<f32>, wet: f32, tail: f32) {
    v.extend(std::iter::repeat_n(0.0, at_sample(tail)));
    let dry = v.clone();
    let mut combs: Vec<(Vec<f32>, usize, f32)> = [1116usize, 1188, 1277, 1356]
        .iter()
        .map(|&d| (vec![0.0; d], 0, 0.0))
        .collect();
    let mut passes: Vec<(Vec<f32>, usize)> =
        [556usize, 441].iter().map(|&d| (vec![0.0; d], 0)).collect();
    for (i, x) in dry.iter().enumerate() {
        let mut sum = 0.0;
        for (line, pos, damp) in combs.iter_mut() {
            let out = line[*pos];
            *damp = out * 0.55 + *damp * 0.45;
            line[*pos] = x + *damp * 0.8;
            *pos = (*pos + 1) % line.len();
            sum += out;
        }
        let mut y = sum * 0.25;
        for (line, pos) in passes.iter_mut() {
            let b = line[*pos];
            line[*pos] = y + b * 0.5;
            y = b - y * 0.5;
            *pos = (*pos + 1) % line.len();
        }
        v[i] = x + wet * y;
    }
    // Fade the last of the tail out.
    let n = v.len();
    let fade = at_sample(tail * 0.5).min(n);
    for (k, s) in v.iter_mut().skip(n - fade).enumerate() {
        *s *= 1.0 - k as f32 / fade as f32;
    }
}

/// The samples of one sound, -1..1, at full loudness.
fn synth(sound: Sound) -> Vec<f32> {
    match sound {
        Sound::Move => {
            // Barely there: a soft, dry "tk".
            let mut v = buf(0.04);
            tap(&mut v, 0.0, 1450.0, 7.0, 0.006, 0.42, 11);
            body(&mut v, 0.0, 640.0, 590.0, 0.008, 0.10);
            soften(&mut v, 5200.0);
            v
        }
        Sound::Select => {
            // A rounder "tock" with a little room around it.
            let mut v = buf(0.12);
            tap(&mut v, 0.0, 880.0, 9.0, 0.018, 0.45, 23);
            tap(&mut v, 0.0, 2300.0, 5.0, 0.004, 0.12, 29);
            body(&mut v, 0.0, 470.0, 420.0, 0.03, 0.26);
            soften(&mut v, 4200.0);
            room(&mut v, 0.16, 0.35);
            v
        }
        Sound::Back => {
            // Like Select but lower and shorter: a step back.
            let mut v = buf(0.1);
            tap(&mut v, 0.0, 620.0, 8.0, 0.014, 0.4, 37);
            body(&mut v, 0.0, 380.0, 320.0, 0.026, 0.24);
            soften(&mut v, 3600.0);
            room(&mut v, 0.12, 0.3);
            v
        }
        Sound::Ratchet => {
            // A small dry wooden tooth.
            let mut v = buf(0.025);
            tap(&mut v, 0.0, 2100.0, 5.0, 0.0035, 0.42, 41);
            tap(&mut v, 0.0, 1050.0, 6.0, 0.005, 0.2, 43);
            soften(&mut v, 6000.0);
            v
        }
        Sound::Land => land(),
    }
}

/// The reel lands: a soft air movement, a deep warm hit, then a chord that
/// blooms in a room, with one quiet glassy tap on top.
fn land() -> Vec<f32> {
    let mut v = buf(1.6);
    // Air: noise through a low-pass that opens and closes, ~0.4 s.
    let mut n = Noise(0x0bad_cafe);
    let mut f = Svf::default();
    let air = at_sample(0.4);
    for (i, s) in v.iter_mut().enumerate().take(air) {
        let p = i as f32 / air as f32;
        let cutoff = 300.0 + 2200.0 * (std::f32::consts::PI * p).sin();
        let env = (p / 0.45).min(1.0).powf(2.0) * (1.0 - p).powf(1.2);
        *s += 0.3 * env * f.step(n.next(), cutoff, 0.8).0;
    }
    let hit = 0.17;
    body(&mut v, hit, 110.0, 58.0, 0.14, 0.5);
    tap(&mut v, hit, 420.0, 4.0, 0.03, 0.25, 53);
    // A major chord (A), low and warm.
    for (freq, gain) in [
        (220.0, 0.16),
        (277.18, 0.12),
        (329.63, 0.12),
        (440.0, 0.09),
        (659.25, 0.05),
    ] {
        bloom(&mut v, hit, freq, 0.03, 0.55, gain);
    }
    tap(&mut v, hit + 0.02, 1760.0, 40.0, 0.25, 0.06, 59);
    soften(&mut v, 3800.0);
    room(&mut v, 0.32, 0.6);
    v
}

/// Volume percent to a gain that sounds even across the range.
fn gain_of(volume: u8) -> f32 {
    let v = f32::from(volume.min(100)) / 100.0;
    v * v
}

/// 16-bit mono WAV, scaled by `gain` (0..1).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn wav(samples: &[f32], gain: f32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s * gain).clamp(-1.0, 1.0);
        out.extend_from_slice(&((v * i16::MAX as f32) as i16).to_le_bytes());
    }
    out
}

// ---- output ----------------------------------------------------------------

/// Windows: our own little mixer on a `waveOut` stream, so sounds overlap
/// instead of cutting each other off. The device opens on the first sound
/// and closes again after a few quiet seconds.
#[cfg(windows)]
mod backend {
    use super::{RATE, Sound, gain_of, synth};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Media::Audio::{
        CALLBACK_NULL, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE,
        waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader,
        waveOutWrite,
    };

    /// 4 x 10 ms buffers: ~40 ms from a key press to the speaker.
    const BUFFERS: usize = 4;
    const FRAMES: usize = (RATE / 100) as usize;
    const IDLE_CLOSE: Duration = Duration::from_secs(3);
    const HDR: u32 = std::mem::size_of::<WAVEHDR>() as u32;

    struct Device {
        handle: HWAVEOUT,
        // Boxed so the driver's pointers stay valid.
        headers: Vec<Box<WAVEHDR>>,
        data: Vec<Box<[i16; FRAMES]>>,
        submitted: [bool; BUFFERS],
    }

    pub struct Out {
        sounds: Vec<Vec<f32>>,
        /// Playing: (sound, position, gain).
        voices: Vec<(usize, usize, f32)>,
        device: Option<Device>,
        quiet_since: Instant,
    }

    impl Out {
        pub fn new() -> Self {
            Self {
                sounds: Sound::ALL.iter().map(|s| synth(*s)).collect(),
                voices: Vec::new(),
                device: None,
                quiet_since: Instant::now(),
            }
        }

        pub fn play(&mut self, sound: Sound, volume: u8) {
            if self.device.is_none() {
                self.device = open();
            }
            // The same sound again (ratchet teeth): let the old one fade
            // under it rather than pile up.
            self.voices.retain(|v| v.0 != sound.index() || v.1 > 400);
            self.voices.push((sound.index(), 0, gain_of(volume)));
            self.pump();
        }

        /// Keep the stream fed. True while it needs feeding.
        pub fn pump(&mut self) -> bool {
            let Some(mut dev) = self.device.take() else {
                return false;
            };
            for b in 0..BUFFERS {
                // WAVEHDR is packed, so read the flags through a raw pointer.
                // The driver sets WHDR_DONE from its own thread.
                let p = &raw const dev.headers[b].dwFlags;
                std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
                // SAFETY: points into a live header.
                let flags = unsafe { p.read_unaligned() };
                if dev.submitted[b] && flags & WHDR_DONE == 0 {
                    continue;
                }
                self.mix(&mut dev.data[b]);
                // SAFETY: a prepared header over a buffer that outlives it.
                unsafe { waveOutWrite(dev.handle, &mut *dev.headers[b], HDR) };
                dev.submitted[b] = true;
            }
            if !self.voices.is_empty() {
                self.quiet_since = Instant::now();
            }
            if self.quiet_since.elapsed() >= IDLE_CLOSE {
                close(dev);
                return false;
            }
            self.device = Some(dev);
            true
        }

        fn mix(&mut self, out: &mut [i16; FRAMES]) {
            let mut acc = [0.0f32; FRAMES];
            for (idx, pos, gain) in self.voices.iter_mut() {
                let src = &self.sounds[*idx];
                let n = FRAMES.min(src.len().saturating_sub(*pos));
                for (a, s) in acc.iter_mut().zip(&src[*pos..*pos + n]) {
                    *a += s * *gain;
                }
                *pos += FRAMES;
            }
            let sounds = &self.sounds;
            self.voices.retain(|v| v.1 < sounds[v.0].len());
            for (o, a) in out.iter_mut().zip(acc) {
                // Soft limit, so overlaps never crackle.
                let v = a / (1.0 + a.abs() * 0.3);
                *o = (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            }
        }
    }

    impl Drop for Out {
        fn drop(&mut self) {
            if let Some(dev) = self.device.take() {
                close(dev);
            }
        }
    }

    fn open() -> Option<Device> {
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut handle: HWAVEOUT = std::ptr::null_mut();
        // SAFETY: plain FFI with valid pointers.
        let r = unsafe { waveOutOpen(&mut handle, WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL) };
        if r != 0 {
            tracing::warn!("ui sounds: waveOutOpen failed ({r})");
            return None;
        }
        let mut data: Vec<Box<[i16; FRAMES]>> =
            (0..BUFFERS).map(|_| Box::new([0i16; FRAMES])).collect();
        let mut headers = Vec::with_capacity(BUFFERS);
        for d in data.iter_mut() {
            let mut h = Box::new(WAVEHDR {
                lpData: d.as_mut_ptr().cast(),
                dwBufferLength: (FRAMES * 2) as u32,
                ..Default::default()
            });
            // SAFETY: header and buffer live until `close`.
            unsafe { waveOutPrepareHeader(handle, &mut *h, HDR) };
            headers.push(h);
        }
        Some(Device {
            handle,
            headers,
            data,
            submitted: [false; BUFFERS],
        })
    }

    fn close(mut dev: Device) {
        // SAFETY: reset returns every buffer before they are unprepared.
        unsafe {
            waveOutReset(dev.handle);
            for h in dev.headers.iter_mut() {
                waveOutUnprepareHeader(dev.handle, &mut **h, HDR);
            }
            waveOutClose(dev.handle);
        }
    }
}

#[cfg(target_os = "android")]
mod backend {
    use super::{Sound, gain_of, synth, wav};
    use jni::JNIEnv;
    use jni::objects::{GlobalRef, JClass, JObject, JValue};

    /// The sounds as WAV files in the data folder, played by
    /// `dev.slint.android.NiteboxSounds` (a SoundPool).
    pub struct Out {
        class: Option<GlobalRef>,
        tried: bool,
    }

    impl Out {
        pub fn new() -> Self {
            Self {
                class: None,
                tried: false,
            }
        }

        fn with_env<R>(f: impl FnOnce(&mut JNIEnv) -> jni::errors::Result<R>) -> Option<R> {
            let ctx = ndk_context::android_context();
            // SAFETY: the process's JavaVM, valid for its lifetime.
            let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
            let mut env = vm.attach_current_thread_permanently().ok()?;
            let r = env.with_local_frame(16, |env| f(env));
            match r {
                Ok(v) => Some(v),
                Err(e) => {
                    let _ = env.exception_clear();
                    eprintln!("NiteboxSounds: {e}");
                    None
                }
            }
        }

        fn init(&mut self) {
            self.tried = true;
            let dir = crate::sources::data_dir().join("sounds");
            let _ = std::fs::create_dir_all(&dir);
            let mut paths = Vec::new();
            for (i, s) in Sound::ALL.iter().enumerate() {
                let path = dir.join(format!("ui-{i}.wav"));
                let bytes = wav(&synth(*s), 1.0);
                if std::fs::read(&path).ok().as_deref() != Some(bytes.as_slice())
                    && std::fs::write(&path, &bytes).is_err()
                {
                    return;
                }
                paths.push(path.to_string_lossy().into_owned());
            }
            let Some(loader) = i_slint_backend_android_activity::helper_class_loader() else {
                return;
            };
            self.class = Self::with_env(|env| {
                // SAFETY: a global reference the Slint backend keeps forever.
                let loader = unsafe { JObject::from_raw(loader as jni::sys::jobject) };
                let r = (|| {
                    let name = env.new_string("dev.slint.android.NiteboxSounds")?;
                    let class = env
                        .call_method(
                            &loader,
                            "loadClass",
                            "(Ljava/lang/String;)Ljava/lang/Class;",
                            &[JValue::Object(&name)],
                        )?
                        .l()?;
                    let string_class = env.find_class("java/lang/String")?;
                    let arr =
                        env.new_object_array(paths.len() as i32, string_class, JObject::null())?;
                    for (i, p) in paths.iter().enumerate() {
                        let s = env.new_string(p)?;
                        env.set_object_array_element(&arr, i as i32, s)?;
                    }
                    let class = JClass::from(class);
                    env.call_static_method(
                        &class,
                        "init",
                        "([Ljava/lang/String;)V",
                        &[JValue::Object(&arr)],
                    )?;
                    env.new_global_ref(class)
                })();
                std::mem::forget(loader);
                r
            });
        }

        pub fn pump(&mut self) -> bool {
            false
        }

        pub fn play(&mut self, sound: Sound, volume: u8) {
            if !self.tried {
                self.init();
            }
            let Some(class) = self.class.as_ref() else {
                return;
            };
            let gain = gain_of(volume);
            Self::with_env(|env| {
                // SAFETY: the global reference is a java.lang.Class.
                let c = unsafe { JClass::from_raw(class.as_obj().as_raw()) };
                let r = env
                    .call_static_method(
                        &c,
                        "play",
                        "(IF)V",
                        &[JValue::Int(sound.index() as i32), JValue::Float(gain)],
                    )
                    .map(|_| ());
                std::mem::forget(c);
                r
            });
        }
    }
}

#[cfg(not(any(windows, target_os = "android")))]
mod backend {
    use super::Sound;

    /// No output on this system yet.
    pub struct Out;

    impl Out {
        pub fn new() -> Self {
            Self
        }

        pub fn pump(&mut self) -> bool {
            false
        }

        pub fn play(&mut self, _sound: Sound, _volume: u8) {
            // Keeps the synthesis compiled (and tested) here too.
            let _ = (super::synth, super::gain_of, Sound::index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_are_short_and_well_formed() {
        for s in Sound::ALL {
            let v = synth(s);
            assert!(!v.is_empty() && v.len() < 3 * RATE as usize, "{s:?}");
            assert!(v.iter().all(|x| x.is_finite()), "{s:?}");
        }
        let w = wav(&synth(Sound::Move), 0.5);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(w.len(), 44 + synth(Sound::Move).len() * 2);
    }

    #[test]
    fn reel_ease_runs_from_start_to_stop() {
        assert!(reel_ease(0.0).abs() < 1e-3);
        assert!((reel_ease(1.0) - 1.0).abs() < 1e-3);
        assert!(reel_ease(0.2) > 0.5, "fast start");
        assert!(reel_ease(0.3) < reel_ease(0.6));
    }
}
