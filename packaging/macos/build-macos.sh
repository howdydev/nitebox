#!/usr/bin/env bash
# Builds an unsigned macOS test build: dist/Nitebox-<version>-macOS-<arch>.dmg
# for the Mac it runs on (Apple Silicon or Intel).
#
# libmpv and everything it needs come from Homebrew and are copied into
# Nitebox.app/Contents/Frameworks (dylibbundler), so the app runs without
# Homebrew. Homebrew's libraries are built for the macOS version they were
# installed on, so that is also the oldest macOS the app runs on.
#
# Not signed by Apple (only ad-hoc signed, which Apple Silicon requires):
# on first launch macOS blocks it until System Settings > Privacy & Security
# > Open Anyway.
#
# Needs: Homebrew with mpv, dylibbundler and librsvg installed; cargo.
#   packaging/macos/build-macos.sh [--skip-build]
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
here="packaging/macos"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
arch="$(uname -m)" # arm64 or x86_64
brew_prefix="$(brew --prefix)"
minos="$(sw_vers -productVersion | cut -d. -f1).0"
out="$root/dist"
work="$root/target/macos-pkg"

if [[ "${1:-}" != "--skip-build" ]]; then
  MPV_DIR="$brew_prefix/lib" cargo build --release -p app-desktop --locked
fi
bin="target/release/nitebox"
[[ -x "$bin" ]] || { echo "missing $bin" >&2; exit 1; }

rm -rf "$work"
mkdir -p "$work" "$out"
app="$work/Nitebox.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$app/Contents/Frameworks"
cp "$bin" "$app/Contents/MacOS/nitebox"
strip -x "$app/Contents/MacOS/nitebox" || true
sed -e "s/@VERSION@/$version/g" -e "s/@MINOS@/$minos/g" "$here/Info.plist" \
  > "$app/Contents/Info.plist"
cp LICENSE "$app/Contents/Resources/LICENSE"

# App icon from the SVG.
iconset="$work/Nitebox.iconset"
mkdir -p "$iconset"
svg="crates/app-desktop/assets/nitebox.svg"
for s in 16 32 128 256 512; do
  rsvg-convert -w "$s" -h "$s" "$svg" -o "$iconset/icon_${s}x${s}.png"
  rsvg-convert -w $((s * 2)) -h $((s * 2)) "$svg" -o "$iconset/icon_${s}x${s}@2x.png"
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Nitebox.icns"

# libmpv and its dependencies into the bundle, with load paths rewritten.
dylibbundler -of -b \
  -x "$app/Contents/MacOS/nitebox" \
  -d "$app/Contents/Frameworks" \
  -p @executable_path/../Frameworks/ \
  -s "$brew_prefix/lib"

# Nothing may still point into Homebrew.
if otool -L "$app/Contents/MacOS/nitebox" "$app"/Contents/Frameworks/*.dylib \
  | grep -E "^[[:space:]]+($brew_prefix|/usr/local/(Cellar|opt|lib))"; then
  echo "bundle still links Homebrew libraries (above)" >&2
  exit 1
fi

# Ad-hoc signature (Apple Silicon refuses to run unsigned code; rewriting
# the load paths broke the libraries' own signatures).
codesign --force --sign - "$app"/Contents/Frameworks/*.dylib
codesign --force --sign - "$app"

# Disk image with a shortcut to Applications.
dmgdir="$work/dmg"
mkdir -p "$dmgdir"
cp -R "$app" "$dmgdir/"
ln -s /Applications "$dmgdir/Applications"
dmg="$out/Nitebox-$version-macOS-$arch.dmg"
rm -f "$dmg"
hdiutil create -volname "Nitebox" -srcfolder "$dmgdir" -ov -format UDZO "$dmg"
echo "built $dmg (macOS $minos or newer)"
