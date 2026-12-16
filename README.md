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

Requires Rust (edition 2024), the MSVC build tools, and libmpv: see
[third_party/README.md](third_party/README.md).

`app-desktop [url-or-path]` plays a video with libmpv inside the Slint window
(defaults to the Big Buck Bunny trailer, (c) Blender Foundation, CC BY 3.0).
Space or the on-screen button toggles pause.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
