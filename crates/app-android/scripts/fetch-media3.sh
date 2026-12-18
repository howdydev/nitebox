#!/usr/bin/env bash
# Download Media3 ExoPlayer and its runtime dependencies as plain jars
# (classes.jar from each AAR) into $1 (default target/media3), for the
# Slint helper build (NITEBOX_MEDIA3_DIR). Versions are pinned.
set -euo pipefail
out="${1:-$(cd "$(dirname "$0")/.." && pwd)/target/media3}"
mkdir -p "$out"
G=https://dl.google.com/android/maven2
C=https://repo1.maven.org/maven2
M3=1.5.1
aars=(
  "androidx/media3/media3-common/$M3/media3-common-$M3.aar"
  "androidx/media3/media3-container/$M3/media3-container-$M3.aar"
  "androidx/media3/media3-database/$M3/media3-database-$M3.aar"
  "androidx/media3/media3-datasource/$M3/media3-datasource-$M3.aar"
  "androidx/media3/media3-decoder/$M3/media3-decoder-$M3.aar"
  "androidx/media3/media3-extractor/$M3/media3-extractor-$M3.aar"
  "androidx/media3/media3-exoplayer/$M3/media3-exoplayer-$M3.aar"
  "androidx/media3/media3-exoplayer-hls/$M3/media3-exoplayer-hls-$M3.aar"
  "androidx/media3/media3-exoplayer-dash/$M3/media3-exoplayer-dash-$M3.aar"
  "androidx/core/core/1.8.0/core-1.8.0.aar"
  "androidx/exifinterface/exifinterface/1.3.6/exifinterface-1.3.6.aar"
  "androidx/annotation/annotation-experimental/1.3.1/annotation-experimental-1.3.1.aar"
)
jars=(
  "$G androidx/annotation/annotation/1.6.0/annotation-1.6.0.jar"
  "$G androidx/collection/collection/1.2.0/collection-1.2.0.jar"
  "$C com/google/guava/guava/33.3.1-android/guava-33.3.1-android.jar"
  "$C com/google/guava/failureaccess/1.0.2/failureaccess-1.0.2.jar"
)
# Google Maven answers 429 when busy: retry with a pause.
dl() { curl -fsSL --retry 6 --retry-all-errors --retry-delay 10 "$1" -o "$2"; }
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
for a in "${aars[@]}"; do
  name="$(basename "$a" .aar)"
  [ -s "$out/$name.jar" ] && continue
  dl "$G/$a" "$tmp/$name.aar"
  unzip -p "$tmp/$name.aar" classes.jar > "$out/$name.jar"
done
for j in "${jars[@]}"; do
  set -- $j
  name="$(basename "$2")"
  [ -s "$out/$name" ] && continue
  dl "$1/$2" "$out/$name"
done
echo "$out"
