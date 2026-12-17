#!/usr/bin/env bash
# Build a debug APK of the Android TV app, without Gradle.
#
#   crates/app-android/scripts/build-apk.sh [--release] [abi...]
#
# abi: arm64-v8a (default), armeabi-v7a, x86_64. --experimental turns on
# the features hidden in releases (device pairing). Needs:
#   ANDROID_HOME      SDK with build-tools and platforms/android-35
#   ANDROID_NDK_HOME  NDK r27 (see README: newer NDKs break armv7 bindgen)
#   MPV_ANDROID_DIR   libmpv for Android (scripts/fetch-libmpv.sh)
#   cargo-ndk         cargo install cargo-ndk
# Output: target/apk/nitebox-<profile>.apk, signed with a debug key.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
crate="$here/.."
cd "$crate"

profile=debug
features=()
suffix=""
abis=()
for a in "$@"; do
  case "$a" in
    --release) profile=release ;;
    # Experimental features on from the start (device pairing and sync).
    --experimental) features=(--features experimental); suffix="-experimental" ;;
    *) abis+=("$a") ;;
  esac
done
[ ${#abis[@]} -eq 0 ] && abis=(arm64-v8a)

: "${ANDROID_HOME:?set ANDROID_HOME}"
: "${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME}"
: "${MPV_ANDROID_DIR:?set MPV_ANDROID_DIR (scripts/fetch-libmpv.sh)}"
# Newest released platform: skip previews and extensions (android-37 "DEV",
# android-36-ext...), which would stamp a preview compile SDK on the APK.
platform="${ANDROID_PLATFORM_DIR:-$(ls -d "$ANDROID_HOME"/platforms/android-* | grep -E '/android-[0-9]+$' | sort -V | tail -1)}"
build_tools="${ANDROID_BUILD_TOOLS:-$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)}"
export ANDROID_JAR="$platform/android.jar"   # Slint's Java helper builds against it

out="$crate/target/apk"
stage="$out/stage-$profile"
rm -rf "$stage"
mkdir -p "$stage"

# 1. Rust: libmediaplayer.so per ABI, plus libmpv/FFmpeg next to it.
cargo_flags=()
[ "$profile" = release ] && cargo_flags+=(--release)
strip="$(ls -d "$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*/bin | head -1)/llvm-strip"
export ANDROID_NDK="$ANDROID_NDK_HOME"   # skia-bindings reads this name
for abi in "${abis[@]}"; do
  case "$abi" in
    arm64-v8a) triple=aarch64-linux-android ;;
    armeabi-v7a) triple=armv7-linux-androideabi ;;
    x86_64) triple=x86_64-linux-android ;;
    *) echo "unknown abi $abi" >&2; exit 1 ;;
  esac
  cargo ndk -t "$abi" -P 26 build "${cargo_flags[@]}" "${features[@]}"
  mkdir -p "$stage/lib/$abi"
  # Debug info stays in target/; the APK gets a stripped copy. Only our
  # library: cargo also leaves dependency cdylibs in target/.
  "$strip" --strip-debug -o "$stage/lib/$abi/libmediaplayer.so" \
    "target/$triple/$profile/libmediaplayer.so"
  # libmpv needs mpv-android's libc++_shared.so; our library links its
  # C++ (Skia) statically, so there is one shared C++ runtime in the APK.
  cp "$MPV_ANDROID_DIR/$abi"/*.so "$stage/lib/$abi/"
done

# 2. Resources and manifest.
aapt2="$build_tools/aapt2"
"$aapt2" compile --dir android/res -o "$stage/res.zip"
"$aapt2" link -o "$stage/base.apk" -I "$ANDROID_JAR" \
  --manifest android/AndroidManifest.xml "$stage/res.zip" --auto-add-overlay

# 3. Native libraries: stored uncompressed (extractNativeLibs=false).
(cd "$stage" && zip -q -0 -r base.apk lib)

# 4. Align (16 KiB pages for .so) and sign with a debug key.
"$build_tools/zipalign" -f -P 16 4 "$stage/base.apk" "$stage/aligned.apk"
ks="${DEBUG_KEYSTORE:-$HOME/.android/debug.keystore}"
if [ ! -f "$ks" ]; then
  mkdir -p "$(dirname "$ks")"
  keytool -genkeypair -keystore "$ks" -storepass android -keypass android \
    -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 \
    -dname "CN=Android Debug,O=Android,C=US" >/dev/null
fi
apk="$out/nitebox-$profile$suffix.apk"
"$build_tools/apksigner" sign --ks "$ks" --ks-pass pass:android --key-pass pass:android \
  --out "$apk" "$stage/aligned.apk"
"$build_tools/apksigner" verify "$apk"
echo "built $apk ($(du -h "$apk" | cut -f1))"
