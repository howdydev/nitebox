//! Subtitles the app draws itself (ExoPlayer on Android; mpv draws its
//! own): cue timing with the subtitle delay, SRT / WebVTT parsing for
//! external files, and the look taken from the mpv `sub-*` settings.

#![cfg_attr(not(target_os = "android"), allow(dead_code))]

/// "From time t (seconds), show this text" steps, sorted by time.
#[derive(Default, Clone, Debug)]
pub struct Timeline {
    steps: Vec<(f64, String)>,
}

impl Timeline {
    pub fn push(&mut self, t: f64, text: String) {
        match self.steps.binary_search_by(|s| s.0.total_cmp(&t)) {
            Ok(i) => self.steps[i].1 = text,
            Err(i) => self.steps.insert(i, (t, text)),
        }
    }

    pub fn clear(&mut self) {
        self.steps.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// The text showing at `t`.
    pub fn at(&self, t: f64) -> &str {
        let i = self.steps.partition_point(|s| s.0 <= t);
        if i == 0 { "" } else { &self.steps[i - 1].1 }
    }

    /// A whole subtitle file (SRT or WebVTT).
    pub fn from_file(text: &str) -> Self {
        let cues = parse(text);
        let mut tl = Timeline::default();
        // Ends first, so a cue starting where another ends wins.
        for (_, end, _) in &cues {
            tl.push(*end, String::new());
        }
        // Overlapping cues: join the texts showing at once.
        for (start, end, _) in &cues {
            let text: Vec<&str> = cues
                .iter()
                .filter(|(s, e, _)| s <= start && e > start)
                .map(|(_, _, t)| t.as_str())
                .collect();
            if *end > *start {
                tl.push(*start, text.join("\n"));
            }
        }
        tl
    }
}

/// SRT or WebVTT cues: (start, end, text) in seconds.
pub fn parse(text: &str) -> Vec<(f64, f64, String)> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut out = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((a, b)) = line.split_once("-->") else {
            continue;
        };
        let (Some(start), Some(end)) = (time(a), time(b.split_whitespace().next().unwrap_or("")))
        else {
            continue;
        };
        let mut body = Vec::new();
        while let Some(l) = lines.peek() {
            if l.trim().is_empty() {
                break;
            }
            body.push(strip_tags(lines.next().unwrap_or_default()));
        }
        let body = body.join("\n").trim().to_owned();
        if !body.is_empty() {
            out.push((start, end, body));
        }
    }
    out
}

/// "01:02:03,456", "01:02:03.456" or "02:03.456".
fn time(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let parts: Vec<&str> = s.split(':').collect();
    let (h, m, sec) = match parts.as_slice() {
        [h, m, s] => (h.parse::<f64>().ok()?, m.parse::<f64>().ok()?, s),
        [m, s] => (0.0, m.parse::<f64>().ok()?, s),
        _ => return None,
    };
    Some(h * 3600.0 + m * 60.0 + sec.parse::<f64>().ok()?)
}

/// Drop <i>, <font ...>, {\an8} and similar markup.
fn strip_tags(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut skip: Option<char> = None;
    for c in line.chars() {
        match (skip, c) {
            (None, '<') => skip = Some('>'),
            (None, '{') => skip = Some('}'),
            (Some(end), c) if c == end => skip = None,
            (Some(_), _) => {}
            (None, c) => out.push(c),
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
}

/// How app-drawn subtitles look, from the mpv `sub-*` values in use.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// Font size as a fraction of the window height.
    pub size: f32,
    pub color: (u8, u8, u8, u8),
    pub outline: (u8, u8, u8, u8),
    /// Outline width as a fraction of the window height.
    pub outline_width: f32,
    /// A box behind the text instead of an outline.
    pub boxed: bool,
    /// Gap from the bottom edge as a fraction of the window height.
    pub lift: f32,
}

impl Look {
    /// `get` returns the current value of an mpv property, if set.
    pub fn from_props(get: impl Fn(&str) -> Option<String>) -> Self {
        let num = |k: &str, d: f32| get(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(d);
        // mpv sizes are in pixels of a 720-line window.
        let scale = num("sub-scale", 1.0);
        let pos = num("sub-pos", 100.0).clamp(0.0, 100.0);
        Look {
            size: num("sub-font-size", 46.0) / 720.0 * scale,
            color: get("sub-color")
                .and_then(|c| color(&c))
                .unwrap_or((255, 255, 255, 255)),
            outline: get("sub-border-color")
                .and_then(|c| color(&c))
                .unwrap_or((0, 0, 0, 255)),
            outline_width: num("sub-border-size", 2.5) / 720.0 * scale,
            boxed: get("sub-border-style").is_some_and(|s| s == "opaque-box"),
            lift: num("sub-margin-y", 34.0) / 720.0 + (100.0 - pos) / 100.0 * 0.9,
        }
    }
}

/// mpv colour: "#RRGGBB" or "#AARRGGBB" (alpha first).
fn color(s: &str) -> Option<(u8, u8, u8, u8)> {
    let h = s.trim().trim_start_matches('#');
    let b = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
    match h.len() {
        6 => Some((b(0)?, b(2)?, b(4)?, 255)),
        8 => Some((b(2)?, b(4)?, b(6)?, b(0)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRT: &str = "\u{feff}1\r\n00:00:01,000 --> 00:00:03,500\r\n<i>Hello</i>\r\nthere\r\n\r\n2\r\n00:00:03,500 --> 00:00:05,000\r\n{\\an8}Next &amp; last\r\n";

    #[test]
    fn parses_srt_and_times_with_delay() {
        let cues = parse(SRT);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0], (1.0, 3.5, "Hello\nthere".into()));
        assert_eq!(cues[1].2, "Next & last");
        let tl = Timeline::from_file(SRT);
        assert_eq!(tl.at(0.5), "");
        assert_eq!(tl.at(2.0), "Hello\nthere");
        assert_eq!(tl.at(3.5), "Next & last");
        assert_eq!(tl.at(6.0), "");
        // Delay +1 s: look up position - delay.
        assert_eq!(tl.at(2.2 - 1.0), "Hello\nthere");
        // Delay -1 s (earlier).
        assert_eq!(tl.at(0.2 + 1.0), "Hello\nthere");
    }

    #[test]
    fn parses_vtt() {
        let vtt = "WEBVTT\n\n00:01.000 --> 00:02.000 align:start\nHi\n";
        assert_eq!(parse(vtt), vec![(1.0, 2.0, "Hi".into())]);
    }

    #[test]
    fn look_from_mpv_props() {
        let l = Look::from_props(|k| match k {
            "sub-color" => Some("#FFFF00".into()),
            "sub-border-color" => Some("#80000000".into()),
            "sub-border-style" => Some("opaque-box".into()),
            _ => None,
        });
        assert_eq!(l.color, (255, 255, 0, 255));
        assert_eq!(l.outline, (0, 0, 0, 128));
        assert!(l.boxed);
        assert!((l.size - 46.0 / 720.0).abs() < 1e-6);
    }
}
