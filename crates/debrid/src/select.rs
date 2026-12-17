//! Choosing which file of a multi-file torrent to play.

use crate::{DebridError, TorrentRef};

/// A file as a provider lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateFile {
    /// Position in the torrent's own file list, when the provider tells us.
    pub torrent_index: Option<u32>,
    /// Path inside the torrent, `/`-separated.
    pub path: String,
    pub size: u64,
}

const VIDEO_EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "wmv", "webm", "ts", "m2ts", "mpg", "mpeg", "flv", "ogv",
    "3gp",
];

fn is_video(path: &str) -> bool {
    path.rsplit_once('.')
        .map(|(_, ext)| VIDEO_EXTENSIONS.iter().any(|v| ext.eq_ignore_ascii_case(v)))
        .unwrap_or(false)
}

fn is_sample(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower
        .split(['/', '\\', '.', '-', '_', ' '])
        .any(|part| part == "sample")
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Season and episode named in a file name: `S01E02`, `s1e2`, `1x02`,
/// `S01.E02`. `None` when it names none (or only a season).
pub fn episode_in_name(path: &str) -> Option<(u32, u32)> {
    let name = file_name(path).to_ascii_lowercase();
    let b = name.as_bytes();
    let num = |i: usize| -> Option<(u32, usize)> {
        let end = (i..b.len())
            .find(|&k| !b[k].is_ascii_digit())
            .unwrap_or(b.len());
        (end > i && end - i <= 4)
            .then(|| (name[i..end].parse().ok(), end))
            .and_then(|(n, e)| Some((n?, e)))
    };
    let boundary = |i: usize| i == 0 || !b[i - 1].is_ascii_alphanumeric();
    for i in 0..b.len() {
        // S01E02 / S01.E02 / S01 E02
        if b[i] == b's'
            && boundary(i)
            && let Some((s, mut k)) = num(i + 1)
        {
            if k < b.len() && matches!(b[k], b'.' | b' ' | b'_' | b'-') {
                k += 1;
            }
            if k < b.len()
                && b[k] == b'e'
                && let Some((e, _)) = num(k + 1)
            {
                return Some((s, e));
            }
        }
        // 1x02
        if b[i].is_ascii_digit()
            && boundary(i)
            && let Some((s, k)) = num(i)
            && k < b.len()
            && b[k] == b'x'
            && let Some((e, end)) = num(k + 1)
            && (end == b.len() || !b[end].is_ascii_alphanumeric())
            && s < 100
        {
            return Some((s, e));
        }
    }
    None
}

/// Pick the file to play, returning its position in `files`.
///
/// Order of preference:
/// 1. a file whose name matches the stream's `filename` hint (the add-on
///    names the exact file, and providers number files their own way);
/// 2. the torrent's `file_idx`, unless that file names another episode;
/// 3. with an episode wanted, the video file named for that episode;
/// 4. the largest video that is not a sample, then the largest video, but
///    never one that names another episode.
pub fn pick_file(files: &[CandidateFile], torrent: &TorrentRef) -> Result<usize, DebridError> {
    let wrong_episode = |f: &CandidateFile| match (torrent.episode, episode_in_name(&f.path)) {
        (Some(want), Some(got)) => want != got,
        _ => false,
    };
    if let Some(hint) = torrent.filename.as_deref() {
        let hint = file_name(hint);
        if let Some(pos) = files
            .iter()
            .position(|f| file_name(&f.path).eq_ignore_ascii_case(hint))
        {
            return Ok(pos);
        }
    }
    if let Some(idx) = torrent.file_idx
        && let Some(pos) = files.iter().position(|f| f.torrent_index == Some(idx))
        && !wrong_episode(&files[pos])
    {
        return Ok(pos);
    }
    if let Some(want) = torrent.episode {
        let named = |allow_sample: bool| {
            files
                .iter()
                .enumerate()
                .filter(|(_, f)| is_video(&f.path) && (allow_sample || !is_sample(&f.path)))
                .filter(|(_, f)| episode_in_name(&f.path) == Some(want))
                .max_by_key(|(_, f)| f.size)
                .map(|(i, _)| i)
        };
        if let Some(pos) = named(false).or_else(|| named(true)) {
            return Ok(pos);
        }
    }
    let largest = |allow_sample: bool| {
        files
            .iter()
            .enumerate()
            .filter(|(_, f)| is_video(&f.path) && (allow_sample || !is_sample(&f.path)))
            .filter(|(_, f)| !wrong_episode(f))
            .max_by_key(|(_, f)| f.size)
            .map(|(i, _)| i)
    };
    largest(false)
        .or_else(|| largest(true))
        .ok_or(DebridError::NoPlayableFile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InfoHash;

    fn f(i: u32, path: &str, size: u64) -> CandidateFile {
        CandidateFile {
            torrent_index: Some(i),
            path: path.into(),
            size,
        }
    }

    fn t() -> TorrentRef {
        TorrentRef::new(
            "08ada5a7a6183aae1e09d831df6748d566095a10"
                .parse::<InfoHash>()
                .unwrap(),
        )
    }

    #[test]
    fn prefers_file_idx() {
        let files = [f(0, "a.mkv", 10), f(1, "b.mkv", 1_000)];
        assert_eq!(pick_file(&files, &t().with_file_idx(0)).unwrap(), 0);
    }

    #[test]
    fn then_filename_hint() {
        let files = [f(0, "Show/S01E01.mkv", 10), f(1, "Show/S01E02.mkv", 1_000)];
        assert_eq!(
            pick_file(&files, &t().with_filename("s01e01.mkv")).unwrap(),
            0
        );
        // missing index falls back to the hint
        assert_eq!(
            pick_file(&files, &t().with_file_idx(9).with_filename("S01E01.mkv")).unwrap(),
            0
        );
    }

    fn pack() -> Vec<CandidateFile> {
        // A season pack as a provider lists it: its own numbering, sorted
        // by name, the biggest file a later episode.
        vec![
            f(0, "Show.S01.1080p/Show.S01E03.1080p.mkv", 1_900),
            f(1, "Show.S01.1080p/Show.S01E01.1080p.mkv", 1_500),
            f(2, "Show.S01.1080p/Show.S01E02.1080p.mkv", 1_700),
            f(3, "Show.S01.1080p/Sample/Show.S01E01.sample.mkv", 50),
            f(4, "Show.S01.1080p/Show.S01.nfo", 1),
        ]
    }

    #[test]
    fn season_pack_filename_beats_a_mismatched_index() {
        // fileIdx 0 is E01 in torrent order, but the provider's 0 is E03.
        let t = t()
            .with_file_idx(0)
            .with_filename("Show.S01E01.1080p.mkv")
            .with_episode(1, 1);
        assert_eq!(pick_file(&pack(), &t).unwrap(), 1);
    }

    #[test]
    fn season_pack_index_naming_another_episode_is_skipped() {
        let t = t().with_file_idx(0).with_episode(1, 2);
        assert_eq!(pick_file(&pack(), &t).unwrap(), 2);
    }

    #[test]
    fn season_pack_by_episode_never_by_size() {
        let t = t().with_episode(1, 1);
        assert_eq!(pick_file(&pack(), &t).unwrap(), 1);
        // Episode not in the pack: nothing named for another episode.
        let t = t().with_episode(1, 9);
        assert!(pick_file(&pack(), &t).is_err());
    }

    #[test]
    fn episode_names() {
        assert_eq!(episode_in_name("a/Show.S01E02.mkv"), Some((1, 2)));
        assert_eq!(episode_in_name("show s2e10 720p.mp4"), Some((2, 10)));
        assert_eq!(episode_in_name("Show.S01.E05.mkv"), Some((1, 5)));
        assert_eq!(episode_in_name("Show - 3x07 - Name.mkv"), Some((3, 7)));
        assert_eq!(episode_in_name("Show.S01.1080p.x264.mkv"), None);
        assert_eq!(episode_in_name("Movie.2019.1920x1080.mkv"), None);
        assert_eq!(episode_in_name("Movie.mkv"), None);
    }

    #[test]
    fn largest_video_skipping_samples() {
        let files = [
            f(0, "Movie/sample/movie-sample.mkv", 5_000),
            f(1, "Movie/movie.mkv", 4_000),
            f(2, "Movie/extras.nfo", 9_000),
        ];
        assert_eq!(pick_file(&files, &t()).unwrap(), 1);
    }

    #[test]
    fn sample_only_still_plays() {
        let files = [f(0, "sample.mp4", 5)];
        assert_eq!(pick_file(&files, &t()).unwrap(), 0);
    }

    #[test]
    fn no_video() {
        let files = [f(0, "readme.txt", 5)];
        assert!(matches!(
            pick_file(&files, &t()),
            Err(DebridError::NoPlayableFile)
        ));
    }
}
