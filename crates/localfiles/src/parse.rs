//! Title, year and season / episode from a video's file name (and, when the
//! name alone says too little, its folders).
//!
//! Handles the usual release and library layouts:
//! `Inception.2010.1080p.BluRay.x264.mkv`, `Inception (2010)/movie.mkv`,
//! `The.Office.US.S02E03.720p.mkv`, `Show/Season 2/03 - Title.mkv`,
//! `show.2x03.mkv`, `[Group] Show - S01E05 [1080p].mkv`.

use std::path::Path;

/// File extensions treated as videos.
pub const VIDEO_EXTS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "wmv", "ts", "m2ts", "mts", "webm", "mpg", "mpeg", "flv",
    "ogv", "3gp", "divx", "rmvb", "vob",
];

/// Whether the path has a video extension.
pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| VIDEO_EXTS.iter().any(|v| v.eq_ignore_ascii_case(e)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParsedKind {
    Movie,
    Episode { season: u32, episode: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// Clean title, e.g. "The Office US". Never empty (falls back to the
    /// file name).
    pub title: String,
    pub year: Option<u16>,
    pub kind: ParsedKind,
}

/// Release-name words that end the title.
const JUNK: &[&str] = &[
    "480p",
    "576p",
    "720p",
    "1080p",
    "1080i",
    "2160p",
    "4k",
    "uhd",
    "hdr",
    "hdr10",
    "hdr10+",
    "dv",
    "dovi",
    "sdr",
    "bluray",
    "blu-ray",
    "bdrip",
    "brrip",
    "bdremux",
    "remux",
    "webrip",
    "web-dl",
    "webdl",
    "web",
    "hdtv",
    "dvdrip",
    "dvd",
    "dvdscr",
    "hdrip",
    "x264",
    "x265",
    "h264",
    "h265",
    "h",
    "hevc",
    "avc",
    "xvid",
    "divx",
    "aac",
    "aac2",
    "ac3",
    "eac3",
    "dts",
    "dts-hd",
    "truehd",
    "atmos",
    "flac",
    "opus",
    "proper",
    "repack",
    "extended",
    "unrated",
    "uncut",
    "remastered",
    "imax",
    "10bit",
    "8bit",
    "multi",
    "internal",
    "limited",
    "amzn",
    "nf",
    "dsnp",
    "hmax",
    "atvp",
    "hulu",
    "pcok",
    "complete",
    "subbed",
    "dubbed",
    "yts",
    "yify",
    "rarbg",
];

/// Folder names that hold seasons, not the show's name.
fn is_season_folder(name: &str) -> Option<u32> {
    let l = name.trim().to_ascii_lowercase();
    for p in [
        "season",
        "series",
        "staffel",
        "saison",
        "temporada",
        "stagione",
    ] {
        if let Some(rest) = l.strip_prefix(p) {
            return rest
                .trim()
                .trim_start_matches(['.', '_', '-'])
                .trim()
                .parse()
                .ok();
        }
    }
    if let Some(rest) = l.strip_prefix('s')
        && !rest.is_empty()
        && rest.len() <= 2
        && rest.bytes().all(|b| b.is_ascii_digit())
    {
        return rest.parse().ok();
    }
    if l == "specials" {
        return Some(0);
    }
    None
}

/// Words of a name: separators become spaces, bracketed release groups at
/// the start are dropped.
fn words(name: &str) -> Vec<String> {
    let mut s = name.trim().to_owned();
    // "[Group] Title" / "(Group) Title"
    while let Some(rest) = s.strip_prefix('[') {
        match rest.find(']') {
            Some(end) => s = rest[end + 1..].trim_start().to_owned(),
            None => break,
        }
    }
    let spaced: String = s
        .chars()
        .map(|c| match c {
            '.' | '_' | '[' | ']' | '(' | ')' | '{' | '}' | ',' => ' ',
            c => c,
        })
        .collect();
    spaced
        .split_whitespace()
        .map(str::to_owned)
        .filter(|w| w != "-")
        .collect()
}

fn year_of(w: &str) -> Option<u16> {
    let y: u16 = w.parse().ok().filter(|_| w.len() == 4)?;
    (1900..=2099).contains(&y).then_some(y)
}

fn is_junk(w: &str) -> bool {
    let l = w.to_ascii_lowercase();
    JUNK.contains(&l.as_str())
        || l.starts_with("ddp")
        || l.starts_with("dd5")
        || l.starts_with("dd2")
        || l.starts_with("x26")
        || l.starts_with("h26")
        || (l.ends_with("bit") && l[..l.len() - 3].bytes().all(|b| b.is_ascii_digit()))
}

/// `S01E02`, `s1e2`, `S01E02E03`, `S01E02-E03` -> (1, 2).
fn sxe(w: &str) -> Option<(u32, u32)> {
    let l = w.to_ascii_lowercase();
    let rest = l.strip_prefix('s')?;
    let e = rest.find('e')?;
    let season = rest[..e].parse().ok().filter(|_| (1..=3).contains(&e))?;
    let after = &rest[e + 1..];
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() || digits.len() > 4 {
        return None;
    }
    // Allow a multi-episode tail (E03, -E03), nothing else.
    let tail = &after[digits.len()..];
    if !(tail.is_empty() || tail.starts_with('e') || tail.starts_with("-e")) {
        return None;
    }
    Some((season, digits.parse().ok()?))
}

/// `2x03` -> (2, 3), but not `1920x1080`.
fn nxm(w: &str) -> Option<(u32, u32)> {
    let l = w.to_ascii_lowercase();
    let (a, b) = l.split_once('x')?;
    if a.is_empty() || a.len() > 2 || b.is_empty() || b.len() > 3 {
        return None;
    }
    if !a.bytes().all(|c| c.is_ascii_digit()) || !b.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((a.parse().ok()?, b.parse().ok()?))
}

/// `E05`, `Ep05`, `EP.05` -> 5 (season from the folder).
fn lone_episode(w: &str) -> Option<u32> {
    let l = w.to_ascii_lowercase();
    let rest = l
        .strip_prefix("ep")
        .or_else(|| l.strip_prefix('e'))
        .filter(|r| !r.is_empty() && r.len() <= 4)?;
    rest.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| rest.parse().ok())
        .flatten()
}

/// Title words before `end`, with a trailing year split off.
fn title_and_year(ws: &[String]) -> (String, Option<u16>) {
    let mut ws: Vec<&str> = ws.iter().map(String::as_str).collect();
    while ws.last().is_some_and(|w| *w == "-" || w.is_empty()) {
        ws.pop();
    }
    let mut year = None;
    if ws.len() > 1
        && let Some(y) = ws.last().and_then(|w| year_of(w))
    {
        year = Some(y);
        ws.pop();
    }
    let title = ws
        .join(" ")
        .trim_matches(|c: char| c == '-' || c.is_whitespace())
        .to_owned();
    (title, year)
}

fn join_title(ws: &[String]) -> String {
    ws.join(" ")
        .trim_matches(|c: char| c == '-' || c.is_whitespace())
        .to_owned()
}

/// The season a folder holds: "Season 2", "S02", or a release folder such
/// as "Show.S02.1080p".
fn folder_season(name: &str) -> Option<u32> {
    is_season_folder(name).or_else(|| {
        words(name).iter().skip(1).find_map(|w| {
            let l = w.to_ascii_lowercase();
            let r = l.strip_prefix('s')?;
            (r.len() == 2 && r.bytes().all(|b| b.is_ascii_digit()))
                .then(|| r.parse().ok())
                .flatten()
        })
    })
}

/// A movie-style parse: title up to the year (the last one that isn't the
/// first word, so "2012" and "1917" stay titles) or the first junk word.
fn movie_words(ws: &[String]) -> (String, Option<u16>) {
    let junk_at = ws.iter().position(|w| is_junk(w)).unwrap_or(ws.len());
    let year_at = ws[..junk_at]
        .iter()
        .enumerate()
        .skip(1)
        .rev()
        .find(|(_, w)| year_of(w).is_some())
        .map(|(i, _)| i);
    match year_at {
        Some(i) => (join_title(&ws[..i]), year_of(&ws[i])),
        None => title_and_year(&ws[..junk_at]),
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_owned()
}

fn folder_name(path: &Path, up: usize) -> Option<String> {
    let mut p = path.parent()?;
    for _ in 0..up {
        p = p.parent()?;
    }
    p.file_name().and_then(|s| s.to_str()).map(str::to_owned)
}

/// Names too generic to be a title.
fn generic(title: &str) -> bool {
    let l = title.to_ascii_lowercase();
    l.is_empty()
        || l.bytes().all(|b| b.is_ascii_digit())
        || [
            "movie", "film", "video", "episode", "main", "feature", "title",
        ]
        .contains(&l.as_str())
        || (l.starts_with("title t") && l[7..].bytes().all(|b| b.is_ascii_digit()))
        || (l.starts_with("title_t"))
}

/// The show's name from the folders above an episode, skipping a season
/// folder.
fn show_from_folders(path: &Path) -> Option<(String, Option<u16>)> {
    let first = folder_name(path, 0)?;
    let name = if is_season_folder(&first).is_some() {
        folder_name(path, 1)?
    } else {
        first
    };
    let ws = words(&name);
    // A folder like "Show.S01.1080p" names its season too: cut there.
    let cut = ws
        .iter()
        .position(|w| {
            let l = w.to_ascii_lowercase();
            is_season_folder(&l).is_some() || sxe(&l).is_some()
        })
        .unwrap_or(ws.len());
    let (t, y) = movie_words(&ws[..cut]);
    (!t.is_empty()).then_some((t, y))
}

/// Parse a video's path.
pub fn parse(path: &Path) -> Parsed {
    let name = stem(path);
    let ws = words(&name);

    // Episodes: SxxEyy, NxM, or "E05" / "Episode 5" under a season folder.
    let season_dir = folder_name(path, 0).and_then(|f| folder_season(&f));
    let mut ep: Option<(usize, usize, u32, u32)> = None; // (start, end, s, e)
    for (i, w) in ws.iter().enumerate() {
        if let Some((s, e)) = sxe(w).or_else(|| nxm(w)) {
            ep = Some((i, i + 1, s, e));
            break;
        }
        // "S01 E02"
        let l = w.to_ascii_lowercase();
        if let Some(s) = l
            .strip_prefix('s')
            .filter(|r| !r.is_empty() && r.len() <= 2 && r.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|r| r.parse().ok())
            && let Some(e) = ws.get(i + 1).and_then(|n| lone_episode(n))
        {
            ep = Some((i, i + 2, s, e));
            break;
        }
        if let Some(season) = season_dir {
            if let Some(e) = lone_episode(w) {
                ep = Some((i, i + 1, season, e));
                break;
            }
            if (l == "episode" || l == "ep")
                && let Some(e) = ws.get(i + 1).and_then(|n| n.parse().ok())
            {
                ep = Some((i, i + 2, season, e));
                break;
            }
        }
    }
    // "Show/Season 2/03 - Title.mkv": a leading number under a season folder.
    if ep.is_none()
        && let Some(season) = season_dir
        && let Some(e) = ws
            .first()
            .filter(|w| w.len() <= 3 && w.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|w| w.parse().ok())
    {
        ep = Some((0, 1, season, e));
    }

    if let Some((start, _, season, episode)) = ep {
        let (mut title, mut year) = title_and_year(&ws[..start]);
        if generic(&title)
            && let Some((t, y)) = show_from_folders(path)
        {
            title = t;
            year = year.or(y);
        }
        if title.is_empty() {
            title = name.clone();
        }
        return Parsed {
            title,
            year,
            kind: ParsedKind::Episode { season, episode },
        };
    }

    let (mut title, mut year) = movie_words(&ws);
    // "Inception (2010)/movie.mkv", "Inception (2010)/inception-1080p.mkv":
    // the folder knows the year (and maybe a better title).
    if let Some(dir) = folder_name(path, 0) {
        let (dt, dy) = movie_words(&words(&dir));
        let same = !dt.is_empty() && dt.eq_ignore_ascii_case(&title);
        // "2012 (2009)" is a title; a bare "01" is not.
        let numeric_film = year.is_some() && title.bytes().all(|b| b.is_ascii_digit());
        let vague = generic(&title) && !numeric_film;
        if !dt.is_empty() && dy.is_some() && year.is_none() && (vague || same) {
            title = dt;
            year = dy;
        } else if vague && !dt.is_empty() {
            title = dt;
            year = year.or(dy);
        } else if year.is_none() && same {
            year = dy;
        }
    }
    if title.is_empty() {
        title = name;
    }
    Parsed {
        title,
        year,
        kind: ParsedKind::Movie,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn p(s: &str) -> Parsed {
        parse(&PathBuf::from(s.replace('\\', "/")))
    }

    fn movie(title: &str, year: Option<u16>) -> Parsed {
        Parsed {
            title: title.into(),
            year,
            kind: ParsedKind::Movie,
        }
    }

    fn ep(title: &str, year: Option<u16>, season: u32, episode: u32) -> Parsed {
        Parsed {
            title: title.into(),
            year,
            kind: ParsedKind::Episode { season, episode },
        }
    }

    #[test]
    fn movies() {
        assert_eq!(
            p("/m/Inception.2010.1080p.BluRay.x264-GRP.mkv"),
            movie("Inception", Some(2010))
        );
        assert_eq!(p("/m/Inception (2010).mkv"), movie("Inception", Some(2010)));
        assert_eq!(p("/m/2012.2009.720p.mkv"), movie("2012", Some(2009)));
        assert_eq!(p("/m/1917 (2019) [2160p].mkv"), movie("1917", Some(2019)));
        assert_eq!(
            p("/m/Blade.Runner.2049.2017.2160p.mkv"),
            movie("Blade Runner 2049", Some(2017))
        );
        assert_eq!(p("/m/Big Buck Bunny.mp4"), movie("Big Buck Bunny", None));
        assert_eq!(p("/m/Sintel.1080p.WEB-DL.mkv"), movie("Sintel", None));
    }

    #[test]
    fn movie_named_by_its_folder() {
        assert_eq!(
            p("/m/Inception (2010)/movie.mkv"),
            movie("Inception", Some(2010))
        );
        assert_eq!(
            p("/m/Inception (2010)/Inception.mkv"),
            movie("Inception", Some(2010))
        );
        assert_eq!(
            p("/m/Arrival (2016)/title_t00.mkv"),
            movie("Arrival", Some(2016))
        );
    }

    #[test]
    fn episodes() {
        assert_eq!(
            p("/tv/The.Office.US.S02E03.720p.HDTV.mkv"),
            ep("The Office US", None, 2, 3)
        );
        assert_eq!(p("/tv/show.2x03.mkv"), ep("show", None, 2, 3));
        assert_eq!(
            p("/tv/[SubsGroup] Frieren - S01E05 [1080p].mkv"),
            ep("Frieren", None, 1, 5)
        );
        assert_eq!(
            p("/tv/Doctor.Who.2005.S01E01.mkv"),
            ep("Doctor Who", Some(2005), 1, 1)
        );
        assert_eq!(p("/tv/Show S01 E04.mkv"), ep("Show", None, 1, 4));
        assert_eq!(p("/tv/Show.S01E04E05.mkv"), ep("Show", None, 1, 4));
    }

    #[test]
    fn episodes_named_by_folders() {
        assert_eq!(
            p("/tv/Breaking Bad/Season 2/03 - Bit by a Dead Bee.mkv"),
            ep("Breaking Bad", None, 2, 3)
        );
        assert_eq!(
            p("/tv/Breaking Bad (2008)/Season 1/S01E01.mkv"),
            ep("Breaking Bad", Some(2008), 1, 1)
        );
        assert_eq!(
            p("/tv/Severance/S02/Episode 4.mkv"),
            ep("Severance", None, 2, 4)
        );
        assert_eq!(
            p("/tv/Severance.S01.1080p.WEB/E05.mkv"),
            ep("Severance", None, 1, 5)
        );
    }

    #[test]
    fn resolutions_are_not_episodes() {
        assert_eq!(p("/m/Clip 1920x1080.mp4").kind, ParsedKind::Movie);
    }

    #[test]
    fn video_extensions() {
        assert!(is_video(Path::new("a/b.MKV")));
        assert!(!is_video(Path::new("a/b.srt")));
        assert!(!is_video(Path::new("a/b")));
    }
}
