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
//! Windows plays them with `PlaySound`, Android through a `SoundPool`;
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
                while let Ok((s, v)) = rx.recv() {
                    out.play(s, v);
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

/// State-variable filter (band-pass output).
struct Svf {
    low: f32,
    band: f32,
}

impl Svf {
    fn band(&mut self, input: f32, freq: f32, q: f32) -> f32 {
        let f = 2.0 * (std::f32::consts::PI * freq / RATE as f32).sin();
        let high = input - self.low - self.band / q;
        self.band += f * high;
        self.low += f * self.band;
        self.band
    }
}

fn buf(secs: f32) -> Vec<f32> {
    vec![0.0; (secs * RATE as f32) as usize]
}

/// A sine "ping" with an exponential decay, starting at `at` seconds.
fn ping(out: &mut [f32], at: f32, freq: f32, decay: f32, gain: f32) {
    let start = (at * RATE as f32) as usize;
    for (i, s) in out.iter_mut().enumerate().skip(start) {
        let t = (i - start) as f32 / RATE as f32;
        // 2 ms fade-in: no click at the start.
        let attack = (t / 0.002).min(1.0);
        *s += gain * attack * (-t / decay).exp() * (TAU * freq * t).sin();
    }
}

/// The samples of one sound, -1..1, at full loudness.
fn synth(sound: Sound) -> Vec<f32> {
    match sound {
        Sound::Move => {
            // Soft, short and high: a felt "tick" more than a beep.
            let mut v = buf(0.05);
            ping(&mut v, 0.0, 2350.0, 0.009, 0.32);
            ping(&mut v, 0.0, 1180.0, 0.012, 0.18);
            v
        }
        Sound::Select => {
            // Two notes a fifth apart: a light, confident click.
            let mut v = buf(0.16);
            ping(&mut v, 0.0, 1320.0, 0.022, 0.34);
            ping(&mut v, 0.028, 1980.0, 0.035, 0.26);
            ping(&mut v, 0.0, 660.0, 0.018, 0.2);
            v
        }
        Sound::Back => {
            // A short downward glide.
            let mut v = buf(0.09);
            let mut phase = 0.0f32;
            for (i, s) in v.iter_mut().enumerate() {
                let t = i as f32 / RATE as f32;
                let freq = 980.0 - 3800.0 * t;
                phase += TAU * freq / RATE as f32;
                let env = (t / 0.003).min(1.0) * (-t / 0.022).exp();
                *s = 0.32 * env * phase.sin();
            }
            v
        }
        Sound::Ratchet => {
            // A woody tooth: filtered noise burst plus a hard little ping.
            let mut v = buf(0.03);
            let mut n = Noise(0x1234_5678);
            let mut f = Svf {
                low: 0.0,
                band: 0.0,
            };
            for (i, s) in v.iter_mut().enumerate() {
                let t = i as f32 / RATE as f32;
                let env = (-t / 0.0035).exp();
                *s = 0.9 * env * f.band(n.next(), 3200.0, 3.0);
            }
            ping(&mut v, 0.0, 1750.0, 0.006, 0.28);
            v
        }
        Sound::Land => land(),
    }
}

/// Whoosh into a soft low hit and a rising shimmer.
fn land() -> Vec<f32> {
    let mut v = buf(1.9);
    let mut n = Noise(0x0bad_cafe);
    let mut f = Svf {
        low: 0.0,
        band: 0.0,
    };
    // Whoosh: band-passed noise sweeping up then fading, ~0.45 s.
    let whoosh = (0.45 * RATE as f32) as usize;
    for (i, s) in v.iter_mut().enumerate().take(whoosh) {
        let p = i as f32 / whoosh as f32;
        let freq = 500.0 + 3500.0 * p * p;
        let env = (p / 0.35).min(1.0) * (1.0 - p).powf(1.6);
        *s += 0.55 * env * f.band(n.next(), freq, 1.4);
    }
    // The hit: a deep sine thump.
    let hit = 0.16;
    let start = (hit * RATE as f32) as usize;
    for (i, s) in v.iter_mut().enumerate().skip(start) {
        let t = (i - start) as f32 / RATE as f32;
        let freq = 95.0 - 40.0 * (t / 0.25).min(1.0);
        let env = (t / 0.004).min(1.0) * (-t / 0.16).exp();
        *s += 0.42 * env * (TAU * freq * t).sin();
    }
    // Shimmer: a quick major arpeggio, each note with a gentle beating
    // partner for sparkle.
    for (k, freq) in [1046.5f32, 1318.5, 1568.0, 2093.0, 2637.0]
        .into_iter()
        .enumerate()
    {
        let at = hit + 0.045 * k as f32;
        let gain = 0.11 - 0.012 * k as f32;
        ping(&mut v, at, freq, 0.42, gain);
        ping(&mut v, at, freq * 1.004, 0.42, gain * 0.6);
        ping(&mut v, at, freq * 2.0, 0.18, gain * 0.25);
    }
    // Fade the tail out cleanly.
    let n = v.len();
    let tail = (0.3 * RATE as f32) as usize;
    for (i, s) in v.iter_mut().enumerate().skip(n - tail) {
        *s *= (n - i) as f32 / tail as f32;
    }
    v
}

/// 16-bit mono WAV, scaled by `gain` (0..1).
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

/// Volume percent to a gain that sounds even across the range.
fn gain_of(volume: u8) -> f32 {
    let v = f32::from(volume.min(100)) / 100.0;
    v * v
}

// ---- output ----------------------------------------------------------------

#[cfg(windows)]
mod backend {
    use super::{Sound, gain_of, synth, wav};
    use std::collections::HashMap;
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

    /// `PlaySound` with `SND_MEMORY | SND_ASYNC` reads the buffer while it
    /// plays, so buffers live for the whole run: one per sound and volume
    /// step (at most a few dozen small ones).
    pub struct Out {
        cache: HashMap<(usize, u8), &'static [u8]>,
    }

    impl Out {
        pub fn new() -> Self {
            Self {
                cache: HashMap::new(),
            }
        }

        pub fn play(&mut self, sound: Sound, volume: u8) {
            let step = volume.min(100) / 5 * 5;
            let bytes = *self
                .cache
                .entry((sound.index(), step))
                .or_insert_with(|| Box::leak(wav(&synth(sound), gain_of(step)).into_boxed_slice()));
            // SAFETY: `bytes` is a complete WAV image that is never freed.
            unsafe {
                PlaySoundW(
                    bytes.as_ptr().cast(),
                    std::ptr::null_mut(),
                    SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
                );
            }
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

        pub fn play(&mut self, _sound: Sound, _volume: u8) {
            // Still build every sound, so tests cover the synthesis.
            let _ = (super::synth, super::wav, super::gain_of, Sound::index);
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
            assert!(!v.is_empty() && v.len() < 2 * RATE as usize, "{s:?}");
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
