//! Language codes as add-ons and OpenSubtitles send them: ISO 639-1
//! (`en`), 639-2/B or /T (`eng`, `fre`/`fra`), English names
//! (`English`), and region variants (`pt-BR`, `pob`, `zh-TW`).

use std::fmt;

use serde::{Deserialize, Serialize};

/// A normalized language: lower-case ISO 639-1 code plus an optional
/// upper-case region (`pt-BR`). Unknown inputs are kept lower-cased.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Language {
    pub code: String,
    pub region: Option<String>,
}

/// (639-1, 639-2/B, 639-2/T, English name)
const TABLE: &[(&str, &str, &str, &str)] = &[
    ("ar", "ara", "ara", "Arabic"),
    ("bg", "bul", "bul", "Bulgarian"),
    ("bn", "ben", "ben", "Bengali"),
    ("ca", "cat", "cat", "Catalan"),
    ("cs", "cze", "ces", "Czech"),
    ("da", "dan", "dan", "Danish"),
    ("de", "ger", "deu", "German"),
    ("el", "gre", "ell", "Greek"),
    ("en", "eng", "eng", "English"),
    ("es", "spa", "spa", "Spanish"),
    ("et", "est", "est", "Estonian"),
    ("eu", "baq", "eus", "Basque"),
    ("fa", "per", "fas", "Persian"),
    ("fi", "fin", "fin", "Finnish"),
    ("fr", "fre", "fra", "French"),
    ("ga", "gle", "gle", "Irish"),
    ("gl", "glg", "glg", "Galician"),
    ("he", "heb", "heb", "Hebrew"),
    ("hi", "hin", "hin", "Hindi"),
    ("hr", "hrv", "hrv", "Croatian"),
    ("hu", "hun", "hun", "Hungarian"),
    ("id", "ind", "ind", "Indonesian"),
    ("is", "ice", "isl", "Icelandic"),
    ("it", "ita", "ita", "Italian"),
    ("ja", "jpn", "jpn", "Japanese"),
    ("ko", "kor", "kor", "Korean"),
    ("lt", "lit", "lit", "Lithuanian"),
    ("lv", "lav", "lav", "Latvian"),
    ("mk", "mac", "mkd", "Macedonian"),
    ("ms", "may", "msa", "Malay"),
    ("nl", "dut", "nld", "Dutch"),
    ("no", "nor", "nor", "Norwegian"),
    ("pl", "pol", "pol", "Polish"),
    ("pt", "por", "por", "Portuguese"),
    ("ro", "rum", "ron", "Romanian"),
    ("ru", "rus", "rus", "Russian"),
    ("sk", "slo", "slk", "Slovak"),
    ("sl", "slv", "slv", "Slovenian"),
    ("sq", "alb", "sqi", "Albanian"),
    ("sr", "srp", "srp", "Serbian"),
    ("sv", "swe", "swe", "Swedish"),
    ("ta", "tam", "tam", "Tamil"),
    ("th", "tha", "tha", "Thai"),
    ("tr", "tur", "tur", "Turkish"),
    ("uk", "ukr", "ukr", "Ukrainian"),
    ("ur", "urd", "urd", "Urdu"),
    ("vi", "vie", "vie", "Vietnamese"),
    ("zh", "chi", "zho", "Chinese"),
];

impl Language {
    /// Parse whatever an add-on or OpenSubtitles sent.
    pub fn parse(input: &str) -> Self {
        let s = input.trim();
        let lower = s.to_ascii_lowercase();
        // OpenSubtitles' own codes for regional variants.
        match lower.as_str() {
            "pob" | "pt-br" | "pt_br" | "brazilian" | "portuguese (brazil)" => {
                return Self::with_region("pt", "BR");
            }
            "pt-pt" | "pt_pt" => return Self::with_region("pt", "PT"),
            "zh-cn" | "zh_cn" | "chs" | "zhs" => return Self::with_region("zh", "CN"),
            "zh-tw" | "zh_tw" | "cht" | "zht" | "zhtw" => return Self::with_region("zh", "TW"),
            "es-419" | "spl" | "spn" | "es-mx" => return Self::with_region("es", "419"),
            "iw" => return Self::plain("he"),
            "nb" | "nob" | "nn" | "nno" => return Self::plain("no"),
            _ => {}
        }
        let (base, region) = match lower.split_once(['-', '_']) {
            Some((b, r)) if !r.is_empty() && r.len() <= 3 => {
                (b.to_owned(), Some(r.to_ascii_uppercase()))
            }
            _ => (lower.clone(), None),
        };
        let code = TABLE
            .iter()
            .find(|(one, b, t, name)| {
                base == *one || base == *b || base == *t || base == name.to_ascii_lowercase()
            })
            .map(|(one, ..)| (*one).to_owned())
            .unwrap_or(base);
        Self { code, region }
    }

    fn plain(code: &str) -> Self {
        Self {
            code: code.into(),
            region: None,
        }
    }

    fn with_region(code: &str, region: &str) -> Self {
        Self {
            code: code.into(),
            region: Some(region.into()),
        }
    }

    /// ISO 639-2/B, which mpv's `slang` and most add-ons use.
    pub fn iso639_2(&self) -> Option<&'static str> {
        TABLE.iter().find(|r| r.0 == self.code).map(|r| r.1)
    }

    /// English display name, with the region when there is one.
    pub fn name(&self) -> String {
        let base = TABLE
            .iter()
            .find(|r| r.0 == self.code)
            .map(|r| r.3.to_owned())
            .unwrap_or_else(|| self.code.clone());
        match (self.code.as_str(), self.region.as_deref()) {
            ("pt", Some("BR")) => "Portuguese (Brazil)".into(),
            ("zh", Some("TW")) => "Chinese (Traditional)".into(),
            ("zh", Some("CN")) => "Chinese (Simplified)".into(),
            ("es", Some("419")) => "Spanish (Latin America)".into(),
            (_, Some(r)) => format!("{base} ({r})"),
            _ => base,
        }
    }

    /// Code as OpenSubtitles expects it (`en`, `pt-BR`, `zh-TW`).
    pub fn opensubtitles_code(&self) -> String {
        match (self.code.as_str(), self.region.as_deref()) {
            ("pt", Some("BR")) => "pt-BR".into(),
            ("pt", _) => "pt-PT".into(),
            ("zh", Some("TW")) => "zh-TW".into(),
            ("zh", _) => "zh-CN".into(),
            _ => self.code.clone(),
        }
    }

    /// Same language, ignoring region.
    pub fn same_base(&self, other: &Language) -> bool {
        self.code == other.code
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.region {
            Some(r) => write!(f, "{}-{r}", self.code),
            None => f.write_str(&self.code),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_codes() {
        for s in ["en", "eng", "EN", "English", " english "] {
            assert_eq!(Language::parse(s).to_string(), "en", "{s}");
        }
        assert_eq!(Language::parse("fre").to_string(), "fr");
        assert_eq!(Language::parse("fra").to_string(), "fr");
        assert_eq!(Language::parse("pob").to_string(), "pt-BR");
        assert_eq!(Language::parse("pt-br").to_string(), "pt-BR");
        assert_eq!(Language::parse("zh_TW").to_string(), "zh-TW");
        assert_eq!(Language::parse("en-GB").to_string(), "en-GB");
        assert_eq!(Language::parse("klingon").to_string(), "klingon");
    }

    #[test]
    fn names_and_codes() {
        assert_eq!(Language::parse("ger").name(), "German");
        assert_eq!(Language::parse("pob").name(), "Portuguese (Brazil)");
        assert_eq!(Language::parse("de").iso639_2(), Some("ger"));
        assert_eq!(Language::parse("pob").opensubtitles_code(), "pt-BR");
        assert_eq!(Language::parse("por").opensubtitles_code(), "pt-PT");
        assert!(Language::parse("pt-BR").same_base(&Language::parse("por")));
    }
}
