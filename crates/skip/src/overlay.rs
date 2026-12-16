//! What the player overlay should offer at the current position.

use crate::{SegmentKind, SkipSegments};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Prompt {
    /// "Skip intro": seek to `to`.
    SkipIntro { to: f64 },
    /// "Skip recap": seek to `to`.
    SkipRecap { to: f64 },
    /// "Next episode", with an auto-play countdown that ends at
    /// `autoplay_at` (the end of the credits, or of the video).
    NextEpisode { autoplay_at: f64 },
}

#[derive(Debug, Clone, Copy)]
pub struct OverlayOptions {
    /// Without detected credits, offer the next episode this long before
    /// the end.
    pub fallback_next_secs: f64,
    /// Don't offer a skip that would save less than this.
    pub min_skip_secs: f64,
}

impl Default for OverlayOptions {
    fn default() -> Self {
        Self {
            fallback_next_secs: 30.0,
            min_skip_secs: 3.0,
        }
    }
}

/// The prompt for `position`, if any. `has_next` is whether there is a
/// next episode to go to; without one only skip buttons are offered.
pub fn prompt(
    segs: &SkipSegments,
    position: f64,
    duration: f64,
    has_next: bool,
    opts: &OverlayOptions,
) -> Option<Prompt> {
    for s in &segs.segments {
        if !s.contains(position)
            || s.end - position < opts.min_skip_secs && s.kind != SegmentKind::Credits
        {
            continue;
        }
        match s.kind {
            SegmentKind::Intro => return Some(Prompt::SkipIntro { to: s.end }),
            SegmentKind::Recap => return Some(Prompt::SkipRecap { to: s.end }),
            SegmentKind::Credits | SegmentKind::Preview if has_next => {
                return Some(Prompt::NextEpisode {
                    autoplay_at: s.end.min(duration),
                });
            }
            _ => {}
        }
    }
    if has_next
        && segs.credits().is_none()
        && duration > 0.0
        && duration - position <= opts.fallback_next_secs
    {
        return Some(Prompt::NextEpisode {
            autoplay_at: duration,
        });
    }
    None
}

/// When the main content ends: the start of the credits, if known. Useful
/// to mark an episode watched at the credits rather than at a fixed 90%.
pub fn content_end(segs: &SkipSegments, duration: f64) -> f64 {
    segs.credits().map(|c| c.start).unwrap_or(duration)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Segment, SkipSource};

    fn segs() -> SkipSegments {
        SkipSegments::new(vec![
            Segment::new(SegmentKind::Recap, 0.0, 40.0, SkipSource::Chapters),
            Segment::new(SegmentKind::Intro, 40.0, 130.0, SkipSource::Chapters),
            Segment::new(SegmentKind::Credits, 1300.0, 1380.0, SkipSource::Chapters),
            Segment::new(SegmentKind::Preview, 1380.0, 1400.0, SkipSource::Chapters),
        ])
    }

    #[test]
    fn prompts_along_an_episode() {
        let o = OverlayOptions::default();
        let s = segs();
        assert_eq!(
            prompt(&s, 10.0, 1400.0, true, &o),
            Some(Prompt::SkipRecap { to: 40.0 })
        );
        assert_eq!(
            prompt(&s, 50.0, 1400.0, true, &o),
            Some(Prompt::SkipIntro { to: 130.0 })
        );
        assert_eq!(
            prompt(&s, 128.0, 1400.0, true, &o),
            None,
            "too close to the end of the intro"
        );
        assert_eq!(prompt(&s, 600.0, 1400.0, true, &o), None);
        assert_eq!(
            prompt(&s, 1310.0, 1400.0, true, &o),
            Some(Prompt::NextEpisode {
                autoplay_at: 1380.0
            })
        );
        assert_eq!(
            prompt(&s, 1390.0, 1400.0, true, &o),
            Some(Prompt::NextEpisode {
                autoplay_at: 1400.0
            })
        );
        // Last episode: no next-episode prompt, skip buttons still work.
        assert_eq!(prompt(&s, 1310.0, 1400.0, false, &o), None);
        assert_eq!(
            prompt(&s, 50.0, 1400.0, false, &o),
            Some(Prompt::SkipIntro { to: 130.0 })
        );
        assert_eq!(content_end(&s, 1400.0), 1300.0);
    }

    #[test]
    fn fallback_without_credits() {
        let o = OverlayOptions::default();
        let s = SkipSegments::default();
        assert_eq!(prompt(&s, 1000.0, 1400.0, true, &o), None);
        assert_eq!(
            prompt(&s, 1375.0, 1400.0, true, &o),
            Some(Prompt::NextEpisode {
                autoplay_at: 1400.0
            })
        );
        assert_eq!(content_end(&s, 1400.0), 1400.0);
    }
}
