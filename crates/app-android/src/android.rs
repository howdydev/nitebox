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

    if let Err(e) = slint::android::init(app) {
        eprintln!("slint android init: {e}");
        return;
    }
    if let Err(e) = crate::main() {
        eprintln!("app exited with error: {e}");
    }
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
