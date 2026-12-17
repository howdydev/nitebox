# app-android: the Android TV app

The same app as `app-desktop`, packaged for Android TV (and phones). There is
no second UI and no second app logic:

- The crate root is `crates/app-desktop/src/main.rs`; on Android it includes
  `src/android.rs`, which holds `android_main` (the NativeActivity entry).
- `build.rs` compiles `crates/app-desktop/ui/app.slint`.
- Slint runs on its Android backend with **Skia on OpenGL ES**, so libmpv's
  OpenGL render API draws the video under the UI exactly as on Windows
  (femtovg there).
- libmpv and FFmpeg come prebuilt from an mpv-android release (MediaCodec
  hardware decoding, AudioTrack audio). `android_main` hands FFmpeg the Java
  VM so both work.
- Account tokens: `mp-settings` uses `android-native-keyring-store`
  (SharedPreferences encrypted with an Android Keystore key).
- The TV remote's D-pad arrives as arrow keys, OK as Enter and Back as
  `Key.Back`, all already mapped in `app.slint`.

It is a **separate Cargo workspace** (excluded from the root one), so desktop
`cargo build/clippy/test --workspace` never compiles it and needs no Android
tooling. Its `Cargo.lock` was copied from the root one; keep shared
dependency versions in step.

## Build an APK

Needs the Android SDK (build-tools, `platforms/android-35`), NDK r27 (newer
NDKs break the armv7 libmpv bindings: bindgen passes an unversioned clang
target, which their headers reject), Rust
targets and `cargo-ndk`:

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi
cargo install cargo-ndk
export ANDROID_HOME=~/Android/Sdk
export ANDROID_NDK_HOME=$ANDROID_HOME/ndk/27.3.13750724
crates/app-android/scripts/fetch-libmpv.sh          # -> third_party/mpv-android
export MPV_ANDROID_DIR=$PWD/third_party/mpv-android
crates/app-android/scripts/build-apk.sh arm64-v8a armeabi-v7a
adb install -r crates/app-android/target/apk/nitebox-debug.apk
adb logcat -s mediaplayer
```

No Gradle: `build-apk.sh` runs `cargo ndk`, then `aapt2`, `zipalign` and
`apksigner` (debug key committed at `android/debug.keystore`, password
`android`, so every build installs over the last. Anyone with the repo can sign
with it, so public releases need their own key, kept as a CI secret). Add `--release` for
an optimised build.

The APK shows on the Android TV home screen (leanback launcher, 320x180
banner in `android/res/drawable-xhdpi/banner.png`) and in a phone's app
drawer. Package id: `io.github.howdydev.nitebox`.

## Status and known gaps

Built and packaged (arm64-v8a locally, both ABIs in CI); **not yet run on a device or
emulator** (the build machine has no KVM). To check on a device:

1. It launches to the home screen, and the D-pad moves focus.
2. The player opens, the test video plays with sound, and
   `hwdec-current` (stats overlay, `i` on a keyboard) says `mediacodec`.
3. Back closes the player.

Known gaps:

- Slint's Android backend drops media keys (play/pause, rewind, fast
  forward) and gamepad buttons (A/B/X/Y): it maps them to nothing. D-pad,
  OK, Enter and Back work. Fixing it needs either a small upstream Slint
  change or forwarding those key events ourselves.
- The video goes through MediaCodec with a copy back (`mediacodec-copy`) or
  the AImageReader interop, as mpv picks under `hwdec=auto-safe`. 4K HDR
  passthrough would need mpv's direct `mediacodec` surface output, which
  doesn't fit the "video under the Slint UI" design. To revisit after
  on-device tests.
- The torrent engine and the HTTP server bind to localhost as on desktop;
  untested on Android.
- No Android TV home-screen channels, voice search or Play Store build yet.
