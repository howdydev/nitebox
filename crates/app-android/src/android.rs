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

/// Back on the home screen: leave the app like the Home button does
/// (Activity.moveTaskToBack), so it opens again where it was.
pub fn leave() {
    if let Err(e) = move_task_to_back() {
        eprintln!("moveTaskToBack: {e}");
    }
}

fn move_task_to_back() -> jni::errors::Result<()> {
    use jni::objects::{JObject, JValue};
    let ctx = ndk_context::android_context();
    // SAFETY: the VM and activity pointers come from the NativeActivity glue
    // and stay valid for the life of the process.
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast())? };
    let mut env = vm.attach_current_thread()?;
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    env.call_method(&activity, "moveTaskToBack", "(Z)Z", &[JValue::Bool(1)])?;
    Ok(())
}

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
    }

    static STATE: Mutex<State> = Mutex::new(State {
        surface: None,
        player: None,
    });
    static ACTIVE: AtomicBool = AtomicBool::new(false);

    fn attach(p: &mp_core::player::Player, wid: i64) {
        // Same steps as mpv-android's BaseMPVView.surfaceCreated: wid,
        // force-window=yes (draw into the surface even with no video
        // frame yet), then the vo.
        let r = p
            .set_string("wid", &wid.to_string())
            .and_then(|_| p.set_string("force-window", "yes"))
            .and_then(|_| p.set_string("vo", "gpu"));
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
            (Some(wid), Some(p)) => attach(p, wid),
            (None, Some(p)) => detach(p),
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
        if let Some(wid) = s.surface {
            attach(p, wid);
        }
        s.player = Some(p.clone());
    }

    /// True while mpv draws into the video layer.
    pub fn active() -> bool {
        ACTIVE.load(Ordering::Acquire)
    }
}
pub use video_layer::{active as video_layer_active, set_player as set_video_player};
