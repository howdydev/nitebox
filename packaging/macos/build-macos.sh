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
# Intel Macs: Homebrew no longer ships ready-built mpv for Intel, so set
# MPV_LIB_DIR to a folder of prebuilt libmpv dylibs instead (CI uses
# media-kit/libmpv-darwin-build) and MIN_MACOS to the oldest macOS to run on.
#
# Needs: Homebrew with dylibbundler (and mpv unless MPV_LIB_DIR is set); cargo.
#   packaging/macos/build-macos.sh [--skip-build]
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
here="packaging/macos"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
arch="$(uname -m)" # arm64 or x86_64
brew_prefix="$(brew --prefix)"
mpv_lib="${MPV_LIB_DIR:-$brew_prefix/lib}"
minos="${MIN_MACOS:-$(sw_vers -productVersion | cut -d. -f1).0}"
export MACOSX_DEPLOYMENT_TARGET="$minos"
out="$root/dist"
work="$root/target/macos-pkg"

if [[ "${1:-}" != "--skip-build" ]]; then
  MPV_DIR="$mpv_lib" cargo build --release -p app-desktop --locked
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

# App icon (rendered from crates/app-desktop/assets/nitebox.svg).
cp "$here/Nitebox.icns" "$app/Contents/Resources/Nitebox.icns"

# libmpv and its dependencies into the bundle, with load paths rewritten.
dylibbundler -of -b \
  -x "$app/Contents/MacOS/nitebox" \
  -d "$app/Contents/Frameworks" \
  -p @executable_path/../Frameworks/ \
  -s "$mpv_lib" \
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
