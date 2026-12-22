# Nitebox

Nitebox is a fast, open-source media center for Windows, Linux and Android
(phones, tablets and TVs), written in Rust, with its own player. It has a
TV-style interface that works just as well with a mouse and keyboard, a
remote or a gamepad, and a touch layout on phones.

**Website: [nitebox.app](https://nitebox.app)**

![Nitebox home screen](docs/screenshots/home.png)

![Nitebox title page with episodes](docs/screenshots/detail.png)

<sub>Screenshots use the built-in demo catalog (`--mock`).</sub>

## Features

- Works with **Stremio-compatible add-ons** (the public add-on protocol).
- Debrid support: TorBox, Real-Debrid, AllDebrid and Premiumize.
- Built-in player (libmpv/FFmpeg) with hardware decoding, audio and
  subtitle tracks, skip intro and continue watching.
- Optional Trakt sync, OpenSubtitles, and TMDB / OMDb / MDBList / Fanart.tv
  metadata with your own free keys.
- Community reviews on title pages, from Trakt and TMDB. Nitebox uses Trakt
  but is not endorsed or certified by Trakt.
- Optional free account to sync between devices, end-to-end encrypted, on
  our server or [your own](docs/self-hosting.md). Guest mode needs none.
- In-app updates from GitHub Releases. No telemetry.

## How it's made

Nitebox is built with heavy help from Claude (AI). Every release is tested
by hand on Windows and Android before it ships.

## Disclaimer

**Nitebox ships no content and no content sources.** No add-ons, catalogs,
torrents or links are bundled or recommended. You choose which add-ons and
services to install and use, and you are solely responsible for them and
for complying with the laws and the terms of service that apply to you.
The built-in torrent engine can be turned off in Settings.

Nitebox is **not affiliated with, endorsed by, or connected to Stremio** or
any add-on, debrid or metadata service.

## Install

### Windows

Download `Nitebox-Setup-<version>.exe` from the
[latest release](../../releases/latest) and run it. Windows 10 or 11, x64.
The installer is not code-signed yet, so Windows SmartScreen may show
"Windows protected your PC": click *More info*, then *Run anyway*.
A portable zip is attached to each release too.

### Android (phones, tablets and TVs)

Download `Nitebox-Android-64bit.apk` from the
[latest release](../../releases/latest) and open it to install. Fire TV
Sticks and older TVs need `Nitebox-Android-32bit.apk`. On a TV, type
`nitebox.app/tv` (or `nitebox.app/tv32`) into an app like Downloader.
Phones and tablets get a touch layout; TVs get the remote-friendly one.
Nitebox updates itself from Settings > About.

### Linux (x86-64)

Both files are on the [latest release](../../releases/latest).

- **Ubuntu 24.04+, Debian 13+, Linux Mint 22+**: download
  `nitebox_<version>_amd64.deb`, then run
  `sudo apt install ./nitebox_<version>_amd64.deb`.
- **Fedora, Arch, openSUSE and others**: download
  `Nitebox-<version>-x86_64.AppImage`, then run
  `chmod +x Nitebox-*.AppImage && ./Nitebox-*.AppImage`.
  If it won't start, install FUSE 2 (`libfuse2` on Debian/Ubuntu,
  `fuse-libs` on Fedora, `fuse2` on Arch).

Sign-ins are kept in your desktop's keyring (GNOME Keyring or KWallet).

## Add-ons

Nitebox starts with no add-ons. Add-ons are small web services described by
a *manifest URL* (ending in `manifest.json`) that give Nitebox catalogs,
metadata, subtitles or streams. To install one, open **Settings > Add-ons >
Install an add-on** and paste its manifest URL or a `stremio://` link. Any
Stremio-compatible add-on works; which ones you install is up to you.

Some popular catalog and metadata add-ons to start with (third-party, not
affiliated with Nitebox; some need a quick setup on their *configure* page,
which then gives you the manifest URL):

| add-on | adds | install |
|---|---|---|
| Cinemeta | popular movies and series, basic metadata | `https://v3-cinemeta.strem.io/manifest.json` |
| TMDB | TMDB catalogs and metadata, many languages | [configure](https://94c8cb9f702d-tmdb-addon.baby-beamup.club/configure) |
| Streaming Catalogs | what's on Netflix, Disney+, Prime Video and others | [configure](https://7a82163c306e-stremio-netflix-catalog-addon.baby-beamup.club/configure) |
| MDBList | your MDBList lists as catalogs | [configure](https://1fe84bc728af-stremio-mdblist.baby-beamup.club/configure) |
| Trakt | your Trakt lists, watchlist and recommendations | [configure](https://2ecbbd610840-trakt.baby-beamup.club/configure) |
| Anime Kitsu | anime catalogs and metadata | `https://anime-kitsu.strem.fun/manifest.json` |

These add catalogs and information, not video sources.

To try playback without any add-on, see [docs/try-playback.md](docs/try-playback.md).

## Crates

| crate | purpose |
|---|---|
| `crates/app-desktop` | the Slint desktop app (`nitebox.exe`) |
| `crates/core` | async API facade for the front-ends |
| `crates/addons` | Stremio-compatible protocol models + HTTP client |
| `crates/debrid` | debrid providers |
| `crates/player` | libmpv player: control handle + OpenGL renderer |
| `crates/torrent` | built-in torrent streaming (can be compiled out) |
| `crates/meta` | optional TMDB / OMDb / MDBList / Fanart.tv enrichment |
| `crates/search`, `subtitles`, `skip`, `library`, `settings`, `streams`, `thumbs`, `net`, `sync`, `pairing` | supporting crates |
| `crates/devtool` | developer CLI |

## Build from source

```
cargo build --workspace
cargo test --workspace
cargo run -p devtool -- manifest <manifest-url>
cargo run -p devtool -- catalog <manifest-url> <type> <catalog-id>
cargo run -p app-desktop        # builds target/<profile>/nitebox(.exe)
```

The devtool also manages an add-on list (empty until you install something)
in your local app data folder, or in `--data-dir <dir>`:

```
cargo run -p devtool -- addon install <manifest-url>
cargo run -p devtool -- addon list | enable <id> | disable <id> | remove <id> | move <id> <pos>
cargo run -p devtool -- catalog <type> [<catalog-id>] [--search <text>]
cargo run -p devtool -- meta <type> <id>
cargo run -p devtool -- streams <type> <id> [--cached <hash,..>] [--codecs hevc,av1,h264]
```

Aggregated commands query every enabled add-on that supports the request in
parallel (5 s timeout each), cache responses on disk according to their
`cacheMaxAge`, and report per-add-on errors without failing the whole
request. `streams` prints streams ranked by debrid-cached, resolution, size
and codec, with badges.

Settings live in `%APPDATA%\Nitebox` and the library, add-ons and caches in
`%LOCALAPPDATA%\Nitebox`. On first start Nitebox moves data over from the older
`Ardeo`, `MediaPlayer` and `media-player` folders and Credential Manager
entries.

Requires Rust (edition 2024), the MSVC build tools, and libmpv: see
[third_party/README.md](third_party/README.md).

### Windows installer

```
powershell -ExecutionPolicy Bypass -File scripts\make-installer.ps1
```

builds a release `nitebox.exe` and produces `dist\Nitebox-Setup-<version>.exe`
(Inno Setup: installs to Program Files with a Start menu entry, optional
desktop shortcut, uninstaller, libmpv and the VC++ runtime if missing).
Needs Inno Setup (`winget install JRSoftware.InnoSetup`) and libmpv in
`MPV_DIR` or `..\media-player-deps\mpv`. The installer is not code-signed,
so Windows SmartScreen shows "Windows protected your PC": click
*More info*, then *Run anyway*. Uninstalling keeps your settings and library.

`nitebox [url-or-path]` plays a video with libmpv inside the Slint window
(defaults to the Big Buck Bunny trailer, (c) Blender Foundation, CC BY 3.0).
Space or the on-screen button toggles pause.

### Controls

Keyboard, mouse and gamepad all drive one focus model, so every screen works
with any of them.

| | Keyboard | Gamepad / remote | Mouse |
|---|---|---|---|
| Move | Arrows, Tab / Shift+Tab | D-pad, left stick, LB / RB | hover |
| Select | Enter | A | click |
| Back | Esc, Backspace | B | back button |
| Options menu | Menu key, Shift+F10 | Menu (Start) | right-click, or the `⋯` on a card |
| Play / pause | Space | Menu (Start) in the player | click the video |

Held directions repeat (gamepad included). Posters open the title's detail
page; *Continue watching* cards resume directly.

## Ratings, cast and trailers (optional)

Add-ons give the basics. For more, paste your own free API key for any of
these services (Settings > Metadata):

| service | adds | key |
|---|---|---|
| TMDB | cast with photos, directors and writers, trailers, tagline, age rating, title logos, backdrops, *More like this* | <https://www.themoviedb.org/settings/api> (v3 key or v4 read token) |
| OMDb | IMDb, Rotten Tomatoes and Metacritic ratings, awards | <https://www.omdbapi.com/apikey.aspx> |
| MDBList | IMDb, Rotten Tomatoes critics and audience, Metacritic, Letterboxd, Trakt ratings | <https://mdblist.com/preferences/> |
| Fanart.tv | hand-picked HD title logos | <https://fanart.tv/get-an-api-key/> |

With no keys the app works exactly as before. Keys live in the OS
credential store and sync to a paired TV. Answers are cached on disk
(TMDB 7 days, OMDb 3, MDBList 1, Fanart.tv 14). For development the keys
can also come from `MP_TMDB_KEY`, `MP_OMDB_KEY`, `MP_MDBLIST_KEY` and
`MP_FANART_KEY`.

**Trailers** are YouTube videos. With [yt-dlp](https://github.com/yt-dlp/yt-dlp)
on `PATH` or next to the app's executable they will play in the app's own
player (through mpv's built-in ytdl hook); without it they open in the
browser.

## License

Nitebox is free software under the GNU General Public License,
version 3 or later (GPL-3.0-or-later). See [LICENSE](LICENSE).

### Third-party software

- **libmpv / FFmpeg**: the Windows builds bundle `libmpv-2.dll` from
  [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake)
  (see [third_party/README.md](third_party/README.md) for the exact release),
  licensed GPL-2.0-or-later and including FFmpeg and other libraries under
  GPL/LGPL. Source: [mpv](https://github.com/mpv-player/mpv),
  [FFmpeg](https://ffmpeg.org) and that build recipe.
- **Slint**: the UI toolkit ([slint.dev](https://slint.dev)), used under its
  GPL-3.0-only option.
- **Rust crates**: each release includes `THIRD-PARTY-NOTICES.txt`
  listing every linked crate with its licence and source.
- **Microsoft Visual C++ Redistributable**: the installer runs it only if
  the runtime is missing.
