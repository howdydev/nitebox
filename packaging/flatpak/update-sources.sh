#!/usr/bin/env bash
# Writes packaging/flatpak/cargo-sources.json (the crates the Flatpak build
# downloads before it goes offline). Run again after Cargo.lock changes.
# Needs python3 with aiohttp and tomlkit (pip install aiohttp tomlkit).
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL -o "$tmp/flatpak-cargo-generator.py" \
  https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/master/cargo/flatpak-cargo-generator.py
python3 "$tmp/flatpak-cargo-generator.py" "$root/Cargo.lock" \
  -o "$root/packaging/flatpak/cargo-sources.json"
