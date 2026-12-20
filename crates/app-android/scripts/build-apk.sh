#!/usr/bin/env bash
# Build an APK of the Android TV app, without Gradle.
#
#   crates/app-android/scripts/build-apk.sh [--release] [--experimental] [abi...]
#
# abi: arm64-v8a (default), armeabi-v7a, x86_64. --experimental turns on
# the features hidden in releases (device pairing). Needs:
#   ANDROID_HOME      SDK with build-tools and platforms/android-35
#   ANDROID_NDK_HOME  NDK r27 (see README: newer NDKs break armv7 bindgen)
#   MPV_ANDROID_DIR   libmpv for Android (scripts/fetch-libmpv.sh)
#   NITEBOX_MEDIA3_DIR  Media3 jars (optional: scripts/fetch-media3.sh runs)
#   cargo-ndk         cargo install cargo-ndk
# Output: target/apk/nitebox-<profile>[-experimental][-<abi>].apk (the ABI
# is in the name when only one is built). Signed with the release key when
# RELEASE_KEYSTORE (a PKCS12 file) and RELEASE_KEYSTORE_PASS are set (CI,
# from GitHub secrets), otherwise with the repo's debug key.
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
# Media3 ExoPlayer jars, dexed into the Java helper (NiteboxExo.java).
if [ -z "${NITEBOX_MEDIA3_DIR:-}" ]; then
  NITEBOX_MEDIA3_DIR="$("$crate/scripts/fetch-media3.sh" | tail -1)" || { echo "fetch-media3.sh failed" >&2; exit 1; }
fi
export NITEBOX_MEDIA3_DIR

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
  strip_mode=--strip-debug
  [ "$profile" = release ] && strip_mode=--strip-unneeded
  "$strip" "$strip_mode" -o "$stage/lib/$abi/libmediaplayer.so" \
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

# 3b. classes.dex: PlaybackService (phones: playing on in the background).
# The system starts services by name, so this one class lives in the APK's
# own dex; everything else is in the dex the native library loads.
javac_bin="${JAVA_HOME:+$JAVA_HOME/bin/}javac"
mkdir -p "$stage/classes" "$stage/dex"
"$javac_bin" -source 8 -target 8 -encoding UTF-8 -nowarn -cp "$ANDROID_JAR" -d "$stage/classes" \
  $(find android/java -name '*.java')
"$build_tools/d8" --min-api 26 --lib "$ANDROID_JAR" --output "$stage/dex" \
  $(find "$stage/classes" -name '*.class')
(cd "$stage/dex" && zip -q -0 ../base.apk classes.dex)

# 4. Align (16 KiB pages for .so) and sign with a debug key.
"$build_tools/zipalign" -f -P 16 4 "$stage/base.apk" "$stage/aligned.apk"
# The repo's debug key (not a secret: debug builds only), so every build,
# local or CI, can install over the previous one.
abi_suffix=""
[ ${#abis[@]} -eq 1 ] && abi_suffix="-${abis[0]}"
apk="$out/nitebox-$profile$suffix$abi_suffix.apk"
if [ -n "${RELEASE_KEYSTORE:-}" ]; then
  # Passwords through the environment, never on the command line.
  "$build_tools/apksigner" sign --ks "$RELEASE_KEYSTORE" --ks-type PKCS12 \
    --ks-pass env:RELEASE_KEYSTORE_PASS --key-pass env:RELEASE_KEYSTORE_PASS \
    --out "$apk" "$stage/aligned.apk"
else
  ks="${DEBUG_KEYSTORE:-$crate/android/debug.keystore}"
  "$build_tools/apksigner" sign --ks "$ks" --ks-pass pass:android --key-pass pass:android \
    --out "$apk" "$stage/aligned.apk"
fi
"$build_tools/apksigner" verify "$apk"
echo "built $apk ($(du -h "$apk" | cut -f1))"
