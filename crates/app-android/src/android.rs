//! Android TV entry point.
//!
//! The app itself is the desktop one: the crate root is
//! `app-desktop/src/main.rs`, which includes this file on Android, and the
//! UI is `app-desktop/ui` (compiled by app-android's build.rs). This module
//! only adds what Android needs around them:
//!
//! - `android_main`, the entry point Android's NativeActivity calls;
//! - Slint's Android platform (Skia on OpenGL ES, so the libmpv video
//!   underlay works exactly like on Windows);
//! - stdout/stderr to logcat, app-private data folders, and the Java VM
//!   handed to FFmpeg so libmpv can use MediaCodec and AudioTrack.

#[path = "logcat.rs"]
mod logcat;

use std::ffi::{c_int, c_void};

#[link(name = "avcodec")]
unsafe extern "C" {
    /// FFmpeg's MediaCodec decoders and mpv's AudioTrack output find Java
    /// through this.
    fn av_jni_set_java_vm(vm: *mut c_void, log_ctx: *mut c_void) -> c_int;
}

#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    logcat::redirect_stdio("mediaplayer");

    // Keep settings, library and caches in the app's private storage; the
    // desktop defaults (dirs::*) are unset on Android.
    if let Some(dir) = app.internal_data_path() {
        // SAFETY: still single-threaded, nothing else reads the environment yet.
        unsafe {
            std::env::set_var("MP_HOME", &dir);
            std::env::set_var("MP_DATA_DIR", dir.join("data"));
            // Fontconfig (mpv's subtitle/OSD fonts) rescans every font on
            // each launch without a writable cache folder, which held up
            // the first video for seconds.
            std::env::set_var("HOME", &dir);
            std::env::set_var("XDG_CACHE_HOME", dir.join("cache"));
        }
    }

    let vm = ndk_context::android_context().vm();
    // SAFETY: `vm` is the process's JavaVM, valid for its lifetime.
    if unsafe { av_jni_set_java_vm(vm, std::ptr::null_mut()) } < 0 {
        eprintln!("av_jni_set_java_vm failed: no hardware decoding or audio");
    }

    video_layer::init();
    if let Err(e) = slint::android::init(app) {
        eprintln!("slint android init: {e}");
        std::process::exit(1);
    }
    if let Err(e) = crate::main() {
        eprintln!("app exited with error: {e}");
    }
    // The activity is gone. Android may keep this process and call
    // android_main again for the next launch, but the UI backend, logging
    // and worker threads are set up once per process: end it so the next
    // launch starts clean.
    std::process::exit(0);
}

/// The Mozilla root certificates as a PEM file in the data folder, for
/// FFmpeg's TLS (it can't read Android's store).
pub fn ca_file() -> Option<std::path::PathBuf> {
    use base64::Engine as _;
    let path = crate::sources::data_dir().join("cacert.pem");
    let mut pem = String::new();
    for c in webpki_root_certs::TLS_SERVER_ROOT_CERTS {
        let b64 = base64::engine::general_purpose::STANDARD.encode(c.as_ref());
        pem.push_str("-----BEGIN CERTIFICATE-----\n");
        for chunk in b64.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(chunk).unwrap_or_default());
            pem.push('\n');
        }
        pem.push_str("-----END CERTIFICATE-----\n");
    }
    if std::fs::read_to_string(&path).ok().as_deref() != Some(pem.as_str()) {
        let _ = std::fs::create_dir_all(path.parent()?);
        if let Err(e) = std::fs::write(&path, &pem) {
            eprintln!("cacert.pem: {e}");
            return None;
        }
    }
    Some(path)
}

/// A phone or tablet (touch screen, not a TV): the app uses its touch
/// layout. TVs report the television UI mode or the leanback feature.
pub fn is_phone() -> bool {
    use jni::objects::{JObject, JValue};
    let ctx = ndk_context::android_context();
    // SAFETY: the VM and context pointers come from the NativeActivity glue
    // and stay valid for the life of the process.
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }) else {
        return false;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return false;
    };
    // SAFETY: the activity's global reference, valid while the app runs; it
    // is forgotten below, never freed here.
    let context = unsafe { JObject::from_raw(ctx.context().cast()) };
    let r = (|| -> jni::errors::Result<bool> {
        let name = env.new_string("uimode")?;
        let ui = env
            .call_method(
                &context,
                "getSystemService",
                "(Ljava/lang/String;)Ljava/lang/Object;",
                &[JValue::Object(&name)],
            )?
            .l()?;
        if !ui.is_null() {
            let mode = env
                .call_method(&ui, "getCurrentModeType", "()I", &[])?
                .i()?;
            // Configuration.UI_MODE_TYPE_TELEVISION
            if mode == 4 {
                return Ok(false);
            }
        }
        let pm = env
            .call_method(
                &context,
                "getPackageManager",
                "()Landroid/content/pm/PackageManager;",
                &[],
            )?
            .l()?;
        let has = |env: &mut jni::JNIEnv, f: &str| -> jni::errors::Result<bool> {
            let f = env.new_string(f)?;
            env.call_method(
                &pm,
                "hasSystemFeature",
                "(Ljava/lang/String;)Z",
                &[JValue::Object(&f)],
            )?
            .z()
        };
        if has(&mut env, "android.software.leanback")? {
            return Ok(false);
        }
        has(&mut env, "android.hardware.touchscreen")
    })();
    std::mem::forget(context);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    r.unwrap_or(false)
}

/// How long the "Press Back again to exit" prompt stays armed
/// (Toast.LENGTH_SHORT is about 2 s).
const EXIT_WINDOW: std::time::Duration = std::time::Duration::from_millis(2000);
static EXIT_ARMED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Back on the home screen with nowhere further to go: the first press shows
/// "Press Back again to exit", a second press within ~2 s leaves at once.
pub fn back_on_home() {
    let mut armed = EXIT_ARMED.lock().unwrap_or_else(|e| e.into_inner());
    if armed.is_some_and(|t| t.elapsed() < EXIT_WINDOW) {
        *armed = None;
        drop(armed);
        leave();
    } else {
        *armed = Some(std::time::Instant::now());
        exo::show_exit_toast();
    }
}

/// Any other key: the exit prompt no longer applies.
pub fn cancel_exit_prompt() {
    let mut armed = EXIT_ARMED.lock().unwrap_or_else(|e| e.into_inner());
    if armed.take().is_some() {
        exo::hide_exit_toast();
    }
}

/// Back on the home screen: close the app for real. Leaving it running in
/// the background (as the Home button does) kept its memory, threads and
/// timers alive and slowed down low-memory TVs (Fire TV) long after.
pub fn leave() {
    exo::finish_app();
}

/// How long the app has been in the background (Home button, another app
/// in front), or None while it is on screen.
pub fn background_for() -> Option<std::time::Duration> {
    i_slint_backend_android_activity::background_since().map(|t| t.elapsed())
}

/// Close the app after this long in the background, so it gives its memory
/// back to the TV. Progress is saved; opening it again starts fresh.
pub const BACKGROUND_EXIT_AFTER: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// The native video layer: a SurfaceView behind the UI window (added by the
/// Slint Java helper). While it exists, mpv draws straight into it (vo=gpu,
/// MediaCodec frames with no copy), the UI window stays transparent over the
/// video, and the UI only redraws when the UI changes. Without it, video goes
/// through the GL render API under the UI as on the desktop.
mod video_layer {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct State {
        surface: Option<i64>,
        player: Option<mp_core::player::Player>,
        /// mpv owns the layer (false while ExoPlayer uses it).
        mpv: bool,
    }

    static STATE: Mutex<State> = Mutex::new(State {
        surface: None,
        player: None,
        mpv: false,
    });
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    /// ExoPlayer is the engine: its video is on the layer too.
    static EXO: AtomicBool = AtomicBool::new(false);

    fn attach(p: &mp_core::player::Player, wid: i64) {
        // As mpv-android's BaseMPVView.surfaceCreated: wid, then
        // force-window=yes (draw into the surface even with no video frame
        // yet). mpv-android's vo is already gpu at that point; ours is
        // libmpv until now, so switch it before force-window, which would
        // otherwise try to open a libmpv window.
        let r = p
            .set_string("wid", &wid.to_string())
            .and_then(|_| p.set_string("vo", "gpu"))
            .and_then(|_| p.set_string("force-window", "yes"));
        match r {
            Ok(()) => ACTIVE.store(true, Ordering::Release),
            Err(e) => {
                eprintln!("video layer: {e}; using the GL render path");
                let _ = p.set_string("vo", "libmpv");
            }
        }
    }

    fn detach(p: &mp_core::player::Player) {
        ACTIVE.store(false, Ordering::Release);
        // Synchronous: mpv must stop using the surface before Android frees it.
        // As mpv-android's surfaceDestroyed: vo=null, force-window=no, wid=0.
        if let Err(e) = p.set_string("vo", "null") {
            eprintln!("video layer detach: {e}");
        }
        let _ = p.set_string("force-window", "no");
        let _ = p.set_string("wid", "0");
    }

    /// Called on Android's UI thread when the surface appears or goes away.
    fn on_surface(surface: Option<i64>) {
        let mut s = STATE.lock().unwrap();
        match (surface, s.player.as_ref()) {
            (Some(wid), Some(p)) if s.mpv => attach(p, wid),
            (None, Some(p)) if s.mpv => detach(p),
            _ => {}
        }
        s.surface = surface;
    }

    /// surfaceChanged: mpv sizes its output from this (android-surface-size,
    /// as mpv-android does).
    fn on_size(width: i32, height: i32) {
        let s = STATE.lock().unwrap();
        if let Some(p) = s.player.as_ref()
            && let Err(e) = p.set_string("android-surface-size", &format!("{width}x{height}"))
        {
            eprintln!("android-surface-size: {e}");
        }
    }

    pub fn init() {
        i_slint_backend_android_activity::set_video_surface_hook(Box::new(on_surface));
        i_slint_backend_android_activity::set_video_surface_size_hook(Box::new(on_size));
    }

    /// Hand the player over once it exists.
    pub fn set_player(p: &mp_core::player::Player) {
        let mut s = STATE.lock().unwrap();
        s.player = Some(p.clone());
    }

    /// Give the layer to mpv (true) or to ExoPlayer (false).
    pub fn use_mpv(on: bool) {
        let mut s = STATE.lock().unwrap();
        EXO.store(!on, Ordering::Release);
        if s.mpv == on {
            return;
        }
        s.mpv = on;
        if let (Some(p), Some(wid)) = (s.player.as_ref(), s.surface) {
            if on {
                attach(p, wid);
            } else {
                detach(p);
            }
        }
    }

    /// True while mpv draws into the video layer.
    pub fn active() -> bool {
        ACTIVE.load(Ordering::Acquire) || EXO.load(Ordering::Acquire)
    }
}
pub use video_layer::{
    active as video_layer_active, set_player as set_video_player, use_mpv as video_layer_use_mpv,
};

/// Native crashes (a segfault in libmpv, a driver...) end the process
/// before Rust can write a report, but Android logs them to the system
/// log's crash buffer, which this app can read for its own processes. On
/// start, save anything new there as a crash report, with the end of the
/// app's own log for context.
pub fn collect_native_crash(dir: &std::path::Path) {
    let run = |args: &[&str]| {
        std::process::Command::new("logcat")
            .args(args)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    let crash = run(&["-d", "-b", "crash", "-v", "epoch"]);
    let ours: Vec<&str> = crash
        .lines()
        .filter(|l| !l.starts_with("---------"))
        .collect();
    let Some(last) = ours.last() else { return };
    // Lines start with "<epoch seconds>.<ms>": remember the newest one seen.
    let stamp = last
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned();
    let seen_file = dir.join("native-seen");
    if std::fs::read_to_string(&seen_file).ok().as_deref() == Some(stamp.as_str()) {
        return;
    }
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(&seen_file, &stamp);
    let log = run(&["-d", "-v", "epoch", "-t", "300"]);
    let body = format!(
        "Native crash (from Android's crash log):\n{}\n\nApp log before it:\n{}",
        ours.join("\n"),
        log
    );
    crate::crash::save("native", &body);
}

/// Media3 ExoPlayer (dev.slint.android.NiteboxExo in the helper's dex),
/// Android's default playback engine. Thin JNI calls; the Java side runs
/// them on the main thread and keeps a state snapshot this polls.
pub mod exo {
    use jni::JNIEnv;
    use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
    use std::sync::OnceLock;

    static CLASS: OnceLock<GlobalRef> = OnceLock::new();

    fn with_class<R>(f: impl FnOnce(&mut JNIEnv, &JClass) -> jni::errors::Result<R>) -> Option<R> {
        let ctx = ndk_context::android_context();
        // SAFETY: the process's JavaVM, valid for its lifetime.
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
        let mut env = vm.attach_current_thread_permanently().ok()?;
        let class = match CLASS.get() {
            Some(c) => c,
            None => {
                let loader = i_slint_backend_android_activity::helper_class_loader()?;
                // SAFETY: a global reference the Slint backend keeps forever.
                let loader = unsafe { JObject::from_raw(loader as jni::sys::jobject) };
                let r = (|| {
                    let name = env.new_string("dev.slint.android.NiteboxExo")?;
                    let class = env
                        .call_method(
                            &loader,
                            "loadClass",
                            "(Ljava/lang/String;)Ljava/lang/Class;",
                            &[JValue::Object(&name)],
                        )?
                        .l()?;
                    env.new_global_ref(class)
                })();
                std::mem::forget(loader);
                match r {
                    Ok(g) => CLASS.get_or_init(|| g),
                    Err(e) => {
                        let _ = env.exception_clear();
                        eprintln!("NiteboxExo: {e}");
                        return None;
                    }
                }
            }
        };
        // SAFETY: the global reference is a java.lang.Class.
        let class = unsafe { JClass::from_raw(class.as_obj().as_raw()) };
        let r = env.with_local_frame(16, |env| f(env, &class));
        std::mem::forget(class);
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                let _ = env.exception_clear();
                eprintln!("NiteboxExo call: {e}");
                None
            }
        }
    }

    fn call(name: &str, sig: &str, args: &[JValue]) {
        with_class(|env, c| env.call_static_method(c, name, sig, args).map(|_| ()));
    }

    fn get_string(name: &str) -> String {
        with_class(|env, c| {
            let o = env
                .call_static_method(c, name, "()Ljava/lang/String;", &[])?
                .l()?;
            let s: String = env.get_string(&JString::from(o))?.into();
            Ok(s)
        })
        .unwrap_or_default()
    }

    pub fn load(url: &str, headers: &str, start: f64, subtitles_on: bool) {
        with_class(|env, c| {
            let u = env.new_string(url)?;
            let h = env.new_string(headers)?;
            env.call_static_method(
                c,
                "load",
                "(Ljava/lang/String;Ljava/lang/String;DZ)V",
                &[
                    JValue::Object(&u),
                    JValue::Object(&h),
                    JValue::Double(start),
                    JValue::Bool(subtitles_on as u8),
                ],
            )
            .map(|_| ())
        });
    }

    pub fn add_subtitle(url: &str, title: &str, lang: &str) {
        with_class(|env, c| {
            let u = env.new_string(url)?;
            let t = env.new_string(title)?;
            let l = env.new_string(lang)?;
            env.call_static_method(
                c,
                "addSubtitle",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&u), JValue::Object(&t), JValue::Object(&l)],
            )
            .map(|_| ())
        });
    }

    pub fn set_languages(audio: &str, text: &str) {
        with_class(|env, c| {
            let a = env.new_string(audio)?;
            let t = env.new_string(text)?;
            env.call_static_method(
                c,
                "setLanguages",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&a), JValue::Object(&t)],
            )
            .map(|_| ())
        });
    }

    pub fn stop() {
        call("stop", "()V", &[]);
    }
    pub fn release() {
        call("release", "()V", &[]);
    }
    pub fn set_paused(paused: bool) {
        call("setPaused", "(Z)V", &[JValue::Bool(paused as u8)]);
    }
    pub fn seek_to(secs: f64) {
        call("seekTo", "(D)V", &[JValue::Double(secs)]);
    }
    pub fn set_volume(v: f32) {
        call("setVolume", "(F)V", &[JValue::Float(v)]);
    }
    pub fn set_speed(v: f32) {
        call("setSpeed", "(F)V", &[JValue::Float(v)]);
    }
    /// id 0: none (subtitles only).
    pub fn select_track(audio: bool, id: i32) {
        call(
            "selectTrack",
            "(ZI)V",
            &[JValue::Bool(audio as u8), JValue::Int(id)],
        );
    }

    /// Tab-separated snapshot: position ms, duration ms (-1 unknown),
    /// buffered ms, paused, ended, buffering, idle, width, height, fps,
    /// dropped frames, codec.
    pub fn state() -> String {
        get_string("state")
    }
    /// One line per track: kind, id, label, language, codec, channels,
    /// selected, external, default, forced (tab separated).
    pub fn tracks() -> String {
        get_string("tracks")
    }
    /// The subtitle text on screen now.
    pub fn cues() -> String {
        get_string("cues")
    }
    /// Cue changes since the last call: "presentation µs\ttext" lines,
    /// with newlines in the text as \u{1}.
    pub fn cue_log() -> String {
        get_string("cueLog")
    }
    /// Keep the screen on (no dimming or screensaver) while playing,
    /// with either player.
    pub fn keep_screen_on(on: bool) {
        call("setKeepScreenOn", "(Z)V", &[JValue::Bool(on as u8)]);
    }
    pub fn finish_app() {
        call("finishApp", "()V", &[]);
    }
    /// Hide the on-screen keyboard (a text field went away).
    pub fn hide_keyboard() {
        call("hideKeyboard", "()V", &[]);
    }
    pub fn show_exit_toast() {
        call("showExitToast", "()V", &[]);
    }
    pub fn hide_exit_toast() {
        call("hideExitToast", "()V", &[]);
    }

    /// Android 8-9 update install (no MediaStore Downloads): "" or an error.
    pub fn install_legacy(path: &str) -> String {
        with_class(|env, c| {
            let p = env.new_string(path)?;
            let o = env
                .call_static_method(
                    c,
                    "installLegacy",
                    "(Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&p)],
                )?
                .l()?;
            let s: String = env.get_string(&JString::from(o))?.into();
            Ok(s)
        })
        .unwrap_or_else(|| "the installer couldn't start".into())
    }

    /// Night mode: a compressor on ExoPlayer's audio session.
    /// Night mode (compressor) and dialogue boost (speech EQ).
    pub fn set_audio_fx(night: bool, dialogue: bool) {
        call(
            "setAudioFx",
            "(ZZ)V",
            &[JValue::Bool(night as u8), JValue::Bool(dialogue as u8)],
        );
    }
    /// Size the video layer to the picture: `aspect` 0 = the video's own
    /// (pixel aspect included), else forced; fill crops to the screen,
    /// stretch ignores aspect, `scale` zooms in.
    pub fn set_picture(aspect: f32, fill: bool, stretch: bool, scale: f32) {
        call(
            "setPicture",
            "(FZZF)V",
            &[
                JValue::Float(aspect),
                JValue::Bool(fill as u8),
                JValue::Bool(stretch as u8),
                JValue::Float(scale),
            ],
        );
    }
    pub fn error() -> String {
        get_string("error")
    }
    pub fn decoder() -> String {
        get_string("decoder")
    }

    fn get_bool(name: &str) -> Option<bool> {
        with_class(|env, c| env.call_static_method(c, name, "()Z", &[])?.z())
    }
    fn get_float(name: &str) -> Option<f32> {
        with_class(|env, c| env.call_static_method(c, name, "()F", &[])?.f())
    }
    fn get_int(name: &str) -> Option<i32> {
        with_class(|env, c| env.call_static_method(c, name, "()I", &[])?.i())
    }

    // ---- phones and tablets ----------------------------------------------

    /// ActivityInfo.SCREEN_ORIENTATION_*.
    pub fn set_orientation(o: i32) {
        call("setOrientation", "(I)V", &[JValue::Int(o)]);
    }
    /// Smallest screen width in dp; 0 before the activity is known.
    pub fn smallest_width_dp() -> i32 {
        get_int("smallestWidthDp").unwrap_or(0)
    }
    /// This window's brightness (the system's when unset), 0..1.
    pub fn brightness() -> f32 {
        get_float("brightness").unwrap_or(0.5)
    }
    /// 0..1 for this window; below 0 hands brightness back to the system.
    pub fn set_brightness(b: f32) {
        call("setBrightness", "(F)V", &[JValue::Float(b)]);
    }
    /// The phone's media volume, 0..1.
    pub fn media_volume() -> f32 {
        get_float("mediaVolume").unwrap_or(0.5)
    }
    pub fn set_media_volume(v: f32) {
        call("setMediaVolume", "(F)V", &[JValue::Float(v)]);
    }
    pub fn pip_supported() -> bool {
        get_bool("pipSupported").unwrap_or(false)
    }
    pub fn enter_pip(aspect: f32) {
        call("enterPip", "(F)V", &[JValue::Float(aspect)]);
    }
    /// Android 12+: leaving the app mid-video shrinks it to a floating window.
    pub fn set_auto_pip(on: bool, aspect: f32) {
        call(
            "setAutoPip",
            "(ZF)V",
            &[JValue::Bool(on as u8), JValue::Float(aspect)],
        );
    }
    pub fn in_pip() -> bool {
        get_bool("inPip").unwrap_or(false)
    }
    /// Show / update the playback notification (foreground service).
    pub fn start_playback(title: &str, paused: bool) {
        with_class(|env, c| {
            let t = env.new_string(title)?;
            env.call_static_method(
                c,
                "startPlayback",
                "(Ljava/lang/String;Z)V",
                &[JValue::Object(&t), JValue::Bool(paused as u8)],
            )
            .map(|_| ())
        });
    }
    pub fn stop_playback() {
        call("stopPlayback", "()V", &[]);
    }
    /// The notification's Play / Pause was pressed since the last call.
    pub fn take_toggle() -> bool {
        get_bool("takeToggle").unwrap_or(false)
    }
}
