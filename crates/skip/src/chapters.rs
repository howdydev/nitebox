//! Segments from chapter markers (mpv's `chapter-list`: title + time).

use serde::{Deserialize, Serialize};

use crate::{Segment, SegmentKind, SkipSource};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chapter {
    pub title: Option<String>,
    /// Start in seconds.
    pub time: f64,
}

/// What a chapter title says it is.
pub fn classify(title: &str) -> Option<SegmentKind> {
    let t = title.trim().to_lowercase();
    let words: Vec<&str> = t
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |w: &str| words.contains(&w);
    let phrase = |p: &str| t.contains(p);

    if has("recap") || has("previously") {
        return Some(SegmentKind::Recap);
    }
    if has("preview") || phrase("next episode") || phrase("next time") {
        return Some(SegmentKind::Preview);
    }
    // "Opening credits" are an intro; check before plain credits.
    if has("intro") || has("opening") || has("op") || has("theme") || phrase("title sequence") {
        return Some(SegmentKind::Intro);
    }
    if has("credits")
        || has("credit")
        || has("ending")
        || has("ed")
        || has("outro")
        || has("endcredits")
    {
        return Some(SegmentKind::Credits);
    }
    None
}

/// Segments from chapters. Each matching chapter runs until the next
/// chapter (or `duration` for the last one). Adjacent matching chapters of
/// the same kind are joined.
pub fn detect(chapters: &[Chapter], duration: f64) -> Vec<Segment> {
    let mut chapters: Vec<&Chapter> = chapters.iter().collect();
    chapters.sort_by(|a, b| a.time.total_cmp(&b.time));
    let mut out: Vec<Segment> = Vec::new();
    for (i, c) in chapters.iter().enumerate() {
        let Some(kind) = c.title.as_deref().and_then(classify) else {
            continue;
        };
        let end = chapters.get(i + 1).map(|n| n.time).unwrap_or(duration);
        if end <= c.time {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.kind == kind && (last.end - c.time).abs() < 0.5 => last.end = end,
            _ => out.push(Segment::new(kind, c.time, end, SkipSource::Chapters)),
        }
    }
    if !out.iter().any(|s| s.kind == SegmentKind::Intro)
        && let Some(seg) = guess_intro(&chapters, duration)
    {
        out.push(seg);
        out.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
    // Only the first intro and the last credits are useful to skip.
    let first_intro = out.iter().position(|s| s.kind == SegmentKind::Intro);
    let last_credits = out.iter().rposition(|s| s.kind == SegmentKind::Credits);
    out.into_iter()
        .enumerate()
        .filter(|(i, s)| match s.kind {
            SegmentKind::Intro => Some(*i) == first_intro,
            SegmentKind::Credits => Some(*i) == last_credits,
            _ => true,
        })
        .map(|(_, s)| s)
        .collect()
}

/// A title that says nothing ("Chapter 2", "02", or none).
fn generic(title: Option<&str>) -> bool {
    let Some(t) = title else { return true };
    let t = t.trim().to_lowercase();
    let t = t.strip_prefix("chapter").unwrap_or(&t).trim();
    t.is_empty()
        || t.chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ' ')
}

/// Many web releases mark the intro as an unnamed chapter: the first short
/// one (15 s to 2 min) in the first ten minutes, when every chapter title
/// is generic. Used only when nothing better names an intro.
fn guess_intro(chapters: &[&Chapter], duration: f64) -> Option<Segment> {
    if chapters.len() < 3 || !chapters.iter().all(|c| generic(c.title.as_deref())) {
        return None;
    }
    chapters.iter().enumerate().find_map(|(i, c)| {
        let end = chapters.get(i + 1).map(|n| n.time).unwrap_or(duration);
        let len = end - c.time;
        (c.time < 600.0 && (15.0..=120.0).contains(&len))
            .then(|| Segment::new(SegmentKind::Intro, c.time, end, SkipSource::Chapters))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use SegmentKind::*;

    #[test]
    fn classifies_titles() {
        assert_eq!(classify("Intro"), Some(Intro));
        assert_eq!(classify("Opening Credits"), Some(Intro));
        assert_eq!(classify("OP"), Some(Intro));
        assert_eq!(classify("Opening Theme"), Some(Intro));
        assert_eq!(classify("End Credits"), Some(Credits));
        assert_eq!(classify("ED"), Some(Credits));
        assert_eq!(classify("Ending"), Some(Credits));
        assert_eq!(classify("Outro"), Some(Credits));
        assert_eq!(classify("Previously On"), Some(Recap));
        assert_eq!(classify("Recap"), Some(Recap));
        assert_eq!(classify("Preview"), Some(Preview));
        assert_eq!(classify("Chapter 2"), None);
        assert_eq!(classify("Edward's room"), None);
        assert_eq!(classify("Opera house"), None);
    }

    fn ch(title: &str, time: f64) -> Chapter {
        Chapter {
            title: Some(title.into()),
            time,
        }
    }

    #[test]
    fn guesses_intro_from_unnamed_chapters() {
        let chapters = [
            ch("Chapter 1", 0.0),
            ch("Chapter 2", 150.0),
            ch("Chapter 3", 210.0),
            ch("Chapter 4", 1500.0),
        ];
        let s = detect(&chapters, 3000.0);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].kind, s[0].start, s[0].end), (Intro, 150.0, 210.0));
        // Named chapters are never guessed.
        let named = [ch("Cold open", 0.0), ch("Rain", 150.0), ch("Fire", 210.0)];
        assert!(detect(&named, 3000.0).is_empty());
    }

    #[test]
    fn segments_from_chapters() {
        let chapters = [
            ch("Recap", 0.0),
            ch("Opening", 45.0),
            ch("Part A", 135.0),
            ch("Part B", 700.0),
            ch("Ending", 1290.0),
            ch("Preview", 1380.0),
        ];
        let s = detect(&chapters, 1420.0);
        let got: Vec<_> = s.iter().map(|s| (s.kind, s.start, s.end)).collect();
        assert_eq!(
            got,
            [
                (Recap, 0.0, 45.0),
                (Intro, 45.0, 135.0),
                (Credits, 1290.0, 1380.0),
                (Preview, 1380.0, 1420.0)
            ]
        );
    }

    #[test]
    fn joins_adjacent_and_handles_untitled() {
        let chapters = [
            Chapter {
                title: None,
                time: 0.0,
            },
            ch("Credits", 1000.0),
            ch("Credits (cont.)", 1050.0),
        ];
        let s = detect(&chapters, 1100.0);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].start, s[0].end), (1000.0, 1100.0));
    }
}
