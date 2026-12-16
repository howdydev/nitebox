#!/usr/bin/env bash
# Fetch libmpv + FFmpeg for Android, prebuilt, from an mpv-android release
# (github.com/mpv-android/mpv-android, MIT app; libmpv LGPL/GPL, FFmpeg
# LGPL). They are the same libraries mpv-android ships: MediaCodec hwdec,
# AudioTrack/OpenSL ES audio, mbedTLS for https.
#
#   scripts/fetch-libmpv.sh [dest]   (default: ../../third_party/mpv-android)
#
# Leaves dest/<abi>/lib*.so for arm64-v8a, armeabi-v7a and x86_64. Point
# MPV_ANDROID_DIR at dest when building.
set -euo pipefail
TAG="${MPV_ANDROID_TAG:-2026-09-17}"
here="$(cd "$(dirname "$0")" && pwd)"
dest="${1:-$here/../../../third_party/mpv-android}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
apk="$tmp/mpv.apk"
url="https://github.com/mpv-android/mpv-android/releases/download/$TAG/app-default-universal-release.apk"
echo "fetching $url"
curl -fL --retry 3 -o "$apk" "$url"
mkdir -p "$dest"
for abi in arm64-v8a armeabi-v7a x86_64; do
  rm -rf "${dest:?}/$abi"
  mkdir -p "$dest/$abi"
  unzip -q -j -o "$apk" "lib/$abi/*.so" -x "lib/$abi/libplayer.so" -d "$dest/$abi"
done
echo "$TAG" > "$dest/VERSION"
echo "libmpv for Android ($TAG) in $dest"
