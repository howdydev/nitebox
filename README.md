# Nitebox

Nitebox is a fast, open-source media center written in
Rust, with its own libmpv-based player. Windows first; an Android TV app is planned on the same core.

- Works with **Stremio-compatible add-ons** (the public add-on protocol).
- **Ships no content sources.** No add-ons, catalogs, torrents or links are
  bundled; you choose which add-ons and debrid accounts to use.
- **Not affiliated with, endorsed by, or connected to Stremio.**

## Layout

| crate | purpose |
|---|---|
| `crates/core` | public async API facade for the front-ends |
| `crates/addons` | Stremio-compatible protocol models + HTTP client |
| `crates/debrid` | `DebridProvider` trait |
| `crates/player` | libmpv player: control handle + OpenGL renderer |
| `crates/streams`, `library`, `net`, `sync`, `torrent` | stubs |
| `crates/pairing` | pair PC and TV on the local network (code or QR), then sync add-ons, settings and, if allowed, debrid sign-ins |
| `crates/meta` | optional TMDB / OMDb / MDBList / Fanart.tv enrichment: ratings, cast, trailers, logos, similar titles |
| `crates/devtool` | developer CLI |
| `crates/app-desktop` | Slint desktop app |

## Build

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

GPL-3.0-or-later. See [LICENSE](LICENSE).
