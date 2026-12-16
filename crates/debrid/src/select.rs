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

/// Pick the file to play, returning its position in `files`.
///
/// Order of preference: the torrent's `file_idx`, then a file whose name
/// matches the `filename` hint, then the largest video that is not a
/// sample, then the largest video.
pub fn pick_file(files: &[CandidateFile], torrent: &TorrentRef) -> Result<usize, DebridError> {
    if let Some(idx) = torrent.file_idx
        && let Some(pos) = files.iter().position(|f| f.torrent_index == Some(idx))
    {
        return Ok(pos);
    }
    if let Some(hint) = torrent.filename.as_deref() {
        let hint = file_name(hint);
        if let Some(pos) = files
            .iter()
            .position(|f| file_name(&f.path).eq_ignore_ascii_case(hint))
        {
            return Ok(pos);
        }
    }
    let largest = |allow_sample: bool| {
        files
            .iter()
            .enumerate()
            .filter(|(_, f)| is_video(&f.path) && (allow_sample || !is_sample(&f.path)))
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
