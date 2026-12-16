use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SegmentKind {
    /// Opening titles or theme song.
    Intro,
    /// "Previously on…".
    Recap,
    /// End credits.
    Credits,
    /// Next-episode preview after the credits.
    Preview,
}

/// Where a segment came from, in order of trust.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkipSource {
    /// Set by the user; always wins.
    Manual,
    Chapters,
    AniSkip,
    Fingerprint,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub kind: SegmentKind,
    pub start: f64,
    pub end: f64,
    pub source: SkipSource,
}

impl Segment {
    pub fn new(kind: SegmentKind, start: f64, end: f64, source: SkipSource) -> Self {
        Self {
            kind,
            start,
            end,
            source,
        }
    }

    pub fn len(&self) -> f64 {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.len() <= 0.0
    }

    pub fn contains(&self, t: f64) -> bool {
        t >= self.start && t < self.end
    }
}

/// The skippable parts of one video.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SkipSegments {
    pub segments: Vec<Segment>,
}

impl SkipSegments {
    pub fn new(mut segments: Vec<Segment>) -> Self {
        segments.retain(|s| s.len() >= 1.0);
        segments.sort_by(|a, b| a.start.total_cmp(&b.start));
        Self { segments }
    }

    pub fn get(&self, kind: SegmentKind) -> Option<&Segment> {
        self.segments.iter().find(|s| s.kind == kind)
    }

    pub fn intro(&self) -> Option<&Segment> {
        self.get(SegmentKind::Intro)
    }

    pub fn credits(&self) -> Option<&Segment> {
        self.get(SegmentKind::Credits)
    }

    /// Combine results from several sources: for each kind the most
    /// trusted source wins.
    pub fn merge(lists: impl IntoIterator<Item = Vec<Segment>>) -> Self {
        let mut best: Vec<Segment> = Vec::new();
        for s in lists.into_iter().flatten() {
            match best.iter_mut().find(|b| b.kind == s.kind) {
                Some(b) if s.source < b.source => *b = s,
                Some(_) => {}
                None => best.push(s),
            }
        }
        Self::new(best)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SegmentKind::*;
    use SkipSource::*;

    #[test]
    fn merge_prefers_trusted_sources() {
        let merged = SkipSegments::merge([
            vec![
                Segment::new(Intro, 60.0, 90.0, Fingerprint),
                Segment::new(Credits, 1300.0, 1400.0, Fingerprint),
            ],
            vec![Segment::new(Intro, 61.0, 91.5, Chapters)],
            vec![Segment::new(Intro, 0.0, 0.5, AniSkip)],
        ]);
        assert_eq!(merged.intro().unwrap().source, Chapters);
        assert_eq!(merged.credits().unwrap().source, Fingerprint);
        assert_eq!(merged.segments.len(), 2);
    }

    #[test]
    fn drops_tiny_segments() {
        let s = SkipSegments::new(vec![Segment::new(Recap, 5.0, 5.5, Chapters)]);
        assert!(s.segments.is_empty());
    }
}
