//! Locates libmpv. Set `MPV_DIR` to a folder holding `mpv.lib` (MSVC import
//! library) and `libmpv-2.dll`; defaults to `../media-player-deps/mpv` next to
//! the workspace. See `third_party/README.md`.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=MPV_DIR");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let dir = match std::env::var_os("MPV_DIR") {
        Some(d) => PathBuf::from(d),
        None => manifest.join("../../../media-player-deps/mpv"),
    };
    if !dir.join("mpv.lib").exists() && cfg!(windows) {
        println!(
            "cargo:warning=mpv.lib not found in {} (set MPV_DIR, see third_party/README.md)",
            dir.display()
        );
    }
    println!("cargo:rustc-link-search=native={}", dir.display());

    // Copy the DLL into OUT_DIR and add that as a search path: cargo puts
    // search paths inside the target dir on PATH for `cargo run`/`cargo test`.
    // Also copy it next to the final binaries so they start outside cargo.
    let dll = dir.join("libmpv-2.dll");
    println!("cargo:rerun-if-changed={}", dll.display());
    if dll.exists() {
        let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
        copy_if_newer(&dll, &out.join("libmpv-2.dll"));
        println!("cargo:rustc-link-search=native={}", out.display());
        // OUT_DIR is somewhere under target/<profile>/build/
        let profile = out
            .ancestors()
            .find(|a| a.file_name().is_some_and(|n| n == "build"))
            .and_then(Path::parent);
        if let Some(profile) = profile {
            copy_if_newer(&dll, &profile.join("libmpv-2.dll"));
        }
    }
}

fn copy_if_newer(src: &Path, dst: &Path) {
    let newer = match (src.metadata(), dst.metadata()) {
        (Ok(s), Ok(d)) => s.len() != d.len() || s.modified().ok() > d.modified().ok(),
        _ => true,
    };
    if newer {
        let _ = std::fs::create_dir_all(dst.parent().unwrap());
        if let Err(e) = std::fs::copy(src, dst) {
            println!("cargo:warning=could not copy {}: {e}", src.display());
        }
    }
}
