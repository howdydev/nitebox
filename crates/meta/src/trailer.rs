//! How to play a trailer.
//!
//! Trailers are almost always on YouTube. mpv can play them in the app's
//! own player through its built-in `ytdl_hook` script, which needs
//! [yt-dlp](https://github.com/yt-dlp/yt-dlp) installed (on `PATH` or next
//! to the app's executable) and a libmpv built with Lua (the Windows
//! shinchiro builds and distro packages are). Without yt-dlp, the trailer
//! opens in the browser instead.

use std::path::{Path, PathBuf};

use crate::Trailer;

/// What the app should do with a trailer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrailerPlan {
    /// Load `url` in the player after setting `options` on mpv.
    Player {
        url: String,
        options: Vec<(&'static str, String)>,
    },
    /// Open `url` in the system browser.
    Browser { url: String },
}

/// Executable names to look for.
fn names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["yt-dlp.exe", "yt-dlp_x86.exe"]
    } else {
        &["yt-dlp"]
    }
}

/// Find yt-dlp next to the executable, then on `PATH`.
pub fn find_ytdlp() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf));
    let path = std::env::var_os("PATH");
    let path_dirs = path.iter().flat_map(std::env::split_paths);
    find_in(exe_dir.into_iter().chain(path_dirs))
}

fn find_in(dirs: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    dirs.into_iter()
        .find_map(|d| names().iter().map(|n| d.join(n)).find(|p| p.is_file()))
}

/// Decide how to play `trailer`, given where yt-dlp is (if anywhere).
/// `max_height` caps the stream quality (e.g. 1080 or 2160).
pub fn plan_trailer(
    trailer: &Trailer,
    ytdlp: Option<&Path>,
    max_height: u32,
) -> Option<TrailerPlan> {
    let url = trailer.watch_url()?;
    Some(match ytdlp {
        Some(path) => TrailerPlan::Player {
            url,
            options: vec![
                ("ytdl", "yes".into()),
                (
                    "script-opts",
                    format!("ytdl_hook-ytdl_path={}", path.display()),
                ),
                (
                    "ytdl-format",
                    format!(
                        "bestvideo[height<=?{max_height}]+bestaudio/best[height<=?{max_height}]/best"
                    ),
                ),
            ],
        },
        None => TrailerPlan::Browser { url },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VideoSite;

    fn yt() -> Trailer {
        Trailer {
            name: "Official Trailer".into(),
            site: VideoSite::YouTube,
            key: "abc123".into(),
            kind: "Trailer".into(),
            official: true,
            language: Some("en".into()),
        }
    }

    #[test]
    fn browser_without_ytdlp() {
        assert_eq!(
            plan_trailer(&yt(), None, 1080),
            Some(TrailerPlan::Browser {
                url: "https://www.youtube.com/watch?v=abc123".into()
            })
        );
    }

    #[test]
    fn player_with_ytdlp() {
        let Some(TrailerPlan::Player { url, options }) =
            plan_trailer(&yt(), Some(Path::new("/usr/bin/yt-dlp")), 1080)
        else {
            panic!("expected player plan");
        };
        assert_eq!(url, "https://www.youtube.com/watch?v=abc123");
        assert!(options.contains(&("ytdl", "yes".into())));
        assert!(
            options
                .iter()
                .any(|(k, v)| *k == "script-opts" && v.ends_with("yt-dlp"))
        );
    }

    #[test]
    fn finds_ytdlp_in_dir() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(find_in([dir.path().to_path_buf()]), None);
        let exe = dir.path().join(names()[0]);
        std::fs::write(&exe, b"").unwrap();
        assert_eq!(find_in([dir.path().to_path_buf()]), Some(exe));
    }
}
