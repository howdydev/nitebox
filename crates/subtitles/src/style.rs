//! Subtitle sync offset and styling, as mpv options.
//!
//! Property names follow mpv 0.38+ (`sub-outline-*`, `sub-border-style`).

use serde::{Deserialize, Serialize};

use crate::Language;

/// An sRGB color with alpha (255 = opaque).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const WHITE: Color = Color::rgb(255, 255, 255);
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const YELLOW: Color = Color::rgb(255, 235, 59);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// mpv's `#AARRGGBB`.
    pub fn to_mpv(self) -> String {
        format!("#{:02X}{:02X}{:02X}{:02X}", self.a, self.r, self.g, self.b)
    }

    /// Parse `#RRGGBB` or `#AARRGGBB`.
    pub fn parse(s: &str) -> Option<Self> {
        let hex = s.strip_prefix('#')?;
        let v = u32::from_str_radix(hex, 16).ok()?;
        match hex.len() {
            6 => Some(Color::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)),
            8 => Some(Color {
                a: (v >> 24) as u8,
                r: (v >> 16) as u8,
                g: (v >> 8) as u8,
                b: v as u8,
            }),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum VerticalAlign {
    Top,
    Center,
    #[default]
    Bottom,
}

/// How subtitles look. Defaults suit reading from a couch: large white
/// text with a dark outline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtitleStyle {
    /// Font family; `None` uses mpv's default.
    pub font: Option<String>,
    /// Text size in mpv units (scaled to a 720-line screen).
    pub font_size: f64,
    pub bold: bool,
    pub color: Color,
    pub outline_color: Color,
    pub outline_size: f64,
    pub shadow_offset: f64,
    pub shadow_color: Color,
    /// Draw a box behind the text instead of an outline.
    pub background_box: bool,
    pub background_color: Color,
    pub align: VerticalAlign,
    /// Distance from the edge, in the same units as `font_size`.
    pub margin: f64,
    /// Apply this style to styled (ASS/SSA) subtitles too. Off keeps their
    /// own look, which matters for anime typesetting.
    pub override_styled: bool,
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        Self {
            font: None,
            font_size: 52.0,
            bold: false,
            color: Color::WHITE,
            outline_color: Color::BLACK,
            outline_size: 3.0,
            shadow_offset: 1.0,
            shadow_color: Color::BLACK.with_alpha(128),
            background_box: false,
            background_color: Color::BLACK.with_alpha(160),
            align: VerticalAlign::Bottom,
            margin: 36.0,
            override_styled: false,
        }
    }
}

/// Everything subtitle-related the user can set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtitleSettings {
    pub enabled: bool,
    /// Positive shows subtitles later, negative earlier.
    pub offset_ms: i64,
    /// Extra size multiplier on top of `style.font_size`.
    pub scale: f64,
    pub style: SubtitleStyle,
    /// Picked automatically from embedded tracks, in order.
    pub preferred_languages: Vec<Language>,
    pub prefer_hearing_impaired: bool,
}

impl Default for SubtitleSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            offset_ms: 0,
            scale: 1.0,
            style: SubtitleStyle::default(),
            preferred_languages: Vec::new(),
            prefer_hearing_impaired: false,
        }
    }
}

/// Offset step for the remote's left/right while the sync menu is open.
pub const OFFSET_STEP_MS: i64 = 100;

impl SubtitleSettings {
    /// Nudge the offset, e.g. by ±[`OFFSET_STEP_MS`]. Clamped to ±10 min.
    pub fn nudge(&mut self, delta_ms: i64) {
        self.offset_ms = (self.offset_ms + delta_ms).clamp(-600_000, 600_000);
    }

    /// Only the offset, for applying a nudge without resending the style.
    pub fn mpv_delay(&self) -> (&'static str, String) {
        ("sub-delay", format_secs(self.offset_ms))
    }

    /// `(property, value)` pairs to set on mpv, at start-up or whenever the
    /// settings change.
    pub fn mpv_options(&self) -> Vec<(&'static str, String)> {
        let s = &self.style;
        let mut o = vec![
            ("sub-visibility", yes_no(self.enabled)),
            self.mpv_delay(),
            ("sub-scale", num(self.scale)),
            ("sub-font-size", num(s.font_size)),
            ("sub-bold", yes_no(s.bold)),
            ("sub-color", s.color.to_mpv()),
            ("sub-outline-color", s.outline_color.to_mpv()),
            ("sub-outline-size", num(s.outline_size)),
            ("sub-shadow-offset", num(s.shadow_offset)),
            ("sub-shadow-color", s.shadow_color.to_mpv()),
            ("sub-back-color", s.background_color.to_mpv()),
            (
                "sub-border-style",
                if s.background_box {
                    "background-box"
                } else {
                    "outline-and-shadow"
                }
                .into(),
            ),
            (
                "sub-align-y",
                match s.align {
                    VerticalAlign::Top => "top",
                    VerticalAlign::Center => "center",
                    VerticalAlign::Bottom => "bottom",
                }
                .into(),
            ),
            ("sub-margin-y", num(s.margin)),
            (
                "sub-ass-override",
                if s.override_styled { "force" } else { "scale" }.into(),
            ),
        ];
        if let Some(font) = &s.font {
            o.push(("sub-font", font.clone()));
        }
        let slang: Vec<String> = self
            .preferred_languages
            .iter()
            .flat_map(|l| [Some(l.code.clone()), l.iso639_2().map(str::to_owned)])
            .flatten()
            .collect();
        if !slang.is_empty() {
            o.push(("slang", slang.join(",")));
        }
        o
    }
}

fn yes_no(b: bool) -> String {
    if b { "yes" } else { "no" }.into()
}

fn num(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn format_secs(ms: i64) -> String {
    num(ms as f64 / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get<'a>(o: &'a [(&str, String)], k: &str) -> &'a str {
        &o.iter().find(|(n, _)| *n == k).unwrap().1
    }

    #[test]
    fn colors() {
        assert_eq!(Color::rgb(255, 0, 16).to_mpv(), "#FFFF0010");
        assert_eq!(Color::parse("#FF0010"), Some(Color::rgb(255, 0, 16)));
        assert_eq!(
            Color::parse("#80000000"),
            Some(Color::BLACK.with_alpha(128))
        );
        assert_eq!(Color::parse("red"), None);
    }

    #[test]
    fn default_options() {
        let o = SubtitleSettings::default().mpv_options();
        assert_eq!(get(&o, "sub-delay"), "0");
        assert_eq!(get(&o, "sub-color"), "#FFFFFFFF");
        assert_eq!(get(&o, "sub-border-style"), "outline-and-shadow");
        assert_eq!(get(&o, "sub-ass-override"), "scale");
        assert!(!o.iter().any(|(k, _)| *k == "sub-font" || *k == "slang"));
    }

    #[test]
    fn custom_options_and_offset() {
        let mut s = SubtitleSettings {
            preferred_languages: vec![Language::parse("en"), Language::parse("pob")],
            ..Default::default()
        };
        s.style.font = Some("Inter".into());
        s.style.background_box = true;
        s.style.align = VerticalAlign::Top;
        s.style.override_styled = true;
        s.nudge(-OFFSET_STEP_MS);
        s.nudge(-OFFSET_STEP_MS * 3);
        s.nudge(50);
        let o = s.mpv_options();
        assert_eq!(get(&o, "sub-delay"), "-0.35");
        assert_eq!(get(&o, "sub-font"), "Inter");
        assert_eq!(get(&o, "sub-border-style"), "background-box");
        assert_eq!(get(&o, "sub-align-y"), "top");
        assert_eq!(get(&o, "sub-ass-override"), "force");
        assert_eq!(get(&o, "slang"), "en,eng,pt,por");
        s.nudge(10_000_000);
        assert_eq!(s.offset_ms, 600_000);
    }

    #[test]
    fn settings_roundtrip_and_partial_json() {
        let s: SubtitleSettings = serde_json::from_str(r#"{"offset_ms": 250}"#).unwrap();
        assert_eq!(s.offset_ms, 250);
        assert_eq!(s.style, SubtitleStyle::default());
        let back: SubtitleSettings =
            serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }
}
