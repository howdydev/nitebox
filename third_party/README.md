# Third-party binaries

Binaries are **not** committed. Put them outside the repo and point the build
at them with the `MPV_DIR` environment variable (default:
`../media-player-deps/mpv`, next to this repository).

## libmpv (Windows x86_64)

- Source: official releases of shinchiro/mpv-winbuild-cmake,
  https://github.com/shinchiro/mpv-winbuild-cmake/releases
- Release tag: `20261210`
- Archive: `mpv-dev-x86_64-20261210-git-afd386480c.7z`
- SHA-256: `9f7cb0c52e4e1297aa5ab2e33fe59273b81646a8d93b9361042d8d4c875d3af5`
- License: libmpv in these builds is GPL-2.0-or-later (compatible with this
  project's GPL-3.0-or-later).

### Setup

Shortcut: from a "Developer PowerShell for VS" (needs 7-Zip on PATH), run
`.github/scripts/fetch-libmpv.ps1 -Dest <folder>`. It does steps 1 and 2
below, including the hash check. CI uses the same script.

Manual steps:


1. Download the archive above into a new, empty folder, e.g.
   `F:\Dev\Rust\media-player-deps\mpv\`, check the hash, extract it there
   (Windows 11 `tar -xf <archive>.7z` works; 7-Zip also does).
2. The archive ships a MinGW import library (`libmpv.dll.a`). MSVC needs
   `mpv.lib`; generate it from a VS Developer prompt in that folder:

   ```
   dumpbin /exports libmpv-2.dll > exports.txt
   (echo LIBRARY libmpv-2.dll& echo EXPORTS& for /f "skip=19 tokens=4" %A in (exports.txt) do @echo %A) > mpv.def
   lib /def:mpv.def /machine:x64 /out:mpv.lib
   ```

   Check that `mpv.def` lists the `mpv_*` functions and has no stray lines.
3. Optionally `set MPV_DIR=<that folder>`. The `mp-player` build script links
   against `mpv.lib` there and copies `libmpv-2.dll` next to the built
   binaries.
