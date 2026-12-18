#!/usr/bin/env bash
# Builds the Linux release: dist/nitebox_<version>_amd64.deb and
# dist/Nitebox-<version>-x86_64.AppImage.
#
# Made for Ubuntu 24.04 (what CI uses). The .deb runs on Ubuntu 24.04+,
# Debian 13+ and Mint 22+; the AppImage carries libmpv and runs on most
# distros from 2024 on. Older systems: use the Flatpak.
#
# Needs: cargo, libmpv-dev, libfontconfig1-dev, libxkbcommon-dev,
# libudev-dev, pkg-config, dpkg-dev, file, curl.
#   packaging/linux/build-linux.sh [--skip-build]
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
here="packaging/linux"
id="app.nitebox.Nitebox"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
out="$root/dist"
work="$root/target/linux-pkg"

if [[ "${1:-}" != "--skip-build" ]]; then
  cargo build --release -p app-desktop --locked
fi
bin="target/release/nitebox"
[[ -x "$bin" ]] || { echo "missing $bin" >&2; exit 1; }

rm -rf "$work"
mkdir -p "$work" "$out"

# The installed file tree, shared by the .deb and the AppImage.
stage() {
  local d="$1"
  install -Dm755 "$bin" "$d/usr/bin/nitebox"
  install -Dm644 "$here/$id.desktop" "$d/usr/share/applications/$id.desktop"
  install -Dm644 "$here/$id.metainfo.xml" "$d/usr/share/metainfo/$id.metainfo.xml"
  install -Dm644 crates/app-desktop/assets/nitebox-256.png \
    "$d/usr/share/icons/hicolor/256x256/apps/$id.png"
  install -Dm644 crates/app-desktop/assets/nitebox.svg \
    "$d/usr/share/icons/hicolor/scalable/apps/$id.svg"
  install -Dm644 LICENSE "$d/usr/share/doc/nitebox/copyright"
}

# ---- .deb ----
deb="$work/deb"
stage "$deb"
strip --strip-unneeded "$deb/usr/bin/nitebox" || true
mkdir -p "$deb/DEBIAN" "$work/shlibs/debian"
# Shared libraries the binary links against (libmpv2, libc6, ...).
touch "$work/shlibs/debian/control"
shlibs="$(cd "$work/shlibs" && dpkg-shlibdeps -O "$deb/usr/bin/nitebox" 2>/dev/null \
  | sed -n 's/^shlibs:Depends=//p')"
# Loaded at run time by the window system code, so not seen above.
extra="libxkbcommon-x11-0, libwayland-client0, libwayland-egl1, libegl1, libgl1, libxcursor1, libxi6, libxrandr2"
size="$(du -sk --exclude=DEBIAN "$deb" | cut -f1)"
cat > "$deb/DEBIAN/control" <<EOF
Package: nitebox
Version: $version
Architecture: amd64
Maintainer: Nitebox <privacy@nitebox.app>
Installed-Size: $size
Depends: ${shlibs:+$shlibs, }$extra
Recommends: gnome-keyring | kwalletmanager
Section: video
Priority: optional
Homepage: https://nitebox.app
Description: Media center with a fast built-in player
 Browse add-on catalogs, pick a stream and watch it in a TV-style
 interface that also works with a mouse and keyboard.
EOF
dpkg-deb --root-owner-group --build "$deb" "$out/nitebox_${version}_amd64.deb"

# ---- AppImage ----
appdir="$work/AppDir"
stage "$appdir"
tools="$root/target/linuxdeploy"
mkdir -p "$tools"
ld="$tools/linuxdeploy-x86_64.AppImage"
if [[ ! -x "$ld" ]]; then
  curl -fsSL -o "$ld" \
    https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-x86_64.AppImage
  chmod +x "$ld"
fi
# CI runners have no FUSE: run the tool from its extracted copy.
export APPIMAGE_EXTRACT_AND_RUN=1
export LINUXDEPLOY_OUTPUT_VERSION="$version"
export LDAI_OUTPUT="$out/Nitebox-${version}-x86_64.AppImage"
export OUTPUT="$LDAI_OUTPUT"
"$ld" --appdir "$appdir" \
  --executable "$appdir/usr/bin/nitebox" \
  --desktop-file "$appdir/usr/share/applications/$id.desktop" \
  --icon-file "$appdir/usr/share/icons/hicolor/256x256/apps/$id.png" \
  --output appimage

ls -l "$out"
if [[ -n "${GITHUB_OUTPUT:-}" ]]; then
  echo "deb=dist/nitebox_${version}_amd64.deb" >> "$GITHUB_OUTPUT"
  echo "appimage=dist/Nitebox-${version}-x86_64.AppImage" >> "$GITHUB_OUTPUT"
fi
