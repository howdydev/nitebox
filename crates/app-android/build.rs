//! Compiles the shared Slint UI and points the linker at libmpv for Android.

fn main() {
    println!("cargo:rerun-if-env-changed=MPV_ANDROID_DIR");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("android") {
        return;
    }
    // The UI is the desktop app's: one Slint tree for every platform.
    slint_build::compile("../app-desktop/ui/app.slint").expect("compile slint UI");
    println!("cargo:rerun-if-changed=../app-desktop/ui");

    // libmpv and FFmpeg for Android: MPV_ANDROID_DIR holds one folder per ABI
    // (arm64-v8a, armeabi-v7a, x86_64) with libmpv.so, libav*.so and friends.
    // scripts/android/fetch-libmpv.sh fills it.
    let abi = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64-v8a",
        Ok("arm") => "armeabi-v7a",
        Ok("x86_64") => "x86_64",
        Ok("x86") => "x86",
        other => panic!("unsupported Android arch {other:?}"),
    };
    let root = std::env::var("MPV_ANDROID_DIR").expect(
        "set MPV_ANDROID_DIR to the libmpv-for-Android folder (scripts/android/fetch-libmpv.sh)",
    );
    println!("cargo:rustc-link-search=native={root}/{abi}");
}
