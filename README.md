# media-player

A fast, open-source media center written in Rust, with its own libmpv-based
player. Windows first; an Android TV app is planned on the same core.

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
| `crates/devtool` | developer CLI |
| `crates/app-desktop` | Slint desktop app |

## Build

```
cargo build --workspace
cargo test --workspace
cargo run -p devtool -- manifest <manifest-url>
cargo run -p devtool -- catalog <manifest-url> <type> <catalog-id>
cargo run -p app-desktop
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

Requires Rust (edition 2024), the MSVC build tools, and libmpv: see
[third_party/README.md](third_party/README.md).

`app-desktop [url-or-path]` plays a video with libmpv inside the Slint window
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

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
