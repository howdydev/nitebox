//! Audio language of a source, guessed from the add-on's text: flag emojis
//! (🇮🇹), release tags (ITA, FRENCH, LATINO) and MULTI / dual-audio marks.
//! Most English releases carry no tag, so "no tag" never hides a source.

use mp_core::addons::Stream;

/// Marks a source as having several audio tracks.
const MULTI: &str = "multi";

/// Languages a release text names (ISO 639-1), or [`MULTI`].
pub fn detect(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |code: &str| {
        if !out.iter().any(|c| c == code) {
            out.push(code.to_owned());
        }
    };
    // Flags: two regional indicator letters.
    let chars: Vec<char> = text.chars().collect();
    for w in chars.windows(2) {
        if let (Some(a), Some(b)) = (regional(w[0]), regional(w[1]))
            && let Some(code) = flag_language(a, b)
        {
            add(code);
        }
    }
    // Release tags: whole tokens, as release names write them.
    for token in text.split(|c: char| !c.is_alphanumeric()) {
        if token.is_empty() {
            continue;
        }
        if let Some(code) = tag_language(token) {
            add(code);
        }
    }
    out
}

fn regional(c: char) -> Option<char> {
    let n = c as u32;
    (0x1F1E6..=0x1F1FF)
        .contains(&n)
        .then(|| char::from_u32('A' as u32 + n - 0x1F1E6))
        .flatten()
}

fn flag_language(a: char, b: char) -> Option<&'static str> {
    Some(match (a, b) {
        ('G', 'B') | ('U', 'S') | ('A', 'U') | ('C', 'A') | ('I', 'E') | ('N', 'Z') => "en",
        ('I', 'T') => "it",
        ('F', 'R') => "fr",
        ('D', 'E') | ('A', 'T') => "de",
        ('E', 'S') | ('M', 'X') | ('A', 'R') | ('C', 'O') => "es",
        ('P', 'T') | ('B', 'R') => "pt",
        ('R', 'U') => "ru",
        ('U', 'A') => "uk",
        ('P', 'L') => "pl",
        ('N', 'L') => "nl",
        ('T', 'R') => "tr",
        ('I', 'N') => "hi",
        ('J', 'P') => "ja",
        ('K', 'R') => "ko",
        ('C', 'N') | ('T', 'W') | ('H', 'K') => "zh",
        ('S', 'A') | ('A', 'E') | ('E', 'G') => "ar",
        ('C', 'Z') => "cs",
        ('H', 'U') => "hu",
        ('R', 'O') => "ro",
        ('G', 'R') => "el",
        ('S', 'E') => "sv",
        ('D', 'K') => "da",
        ('N', 'O') => "no",
        ('F', 'I') => "fi",
        ('I', 'L') => "he",
        ('T', 'H') => "th",
        ('V', 'N') => "vi",
        ('I', 'D') => "id",
        _ => return None,
    })
}

/// Release-name language tags. Upper case only, so titles such as "The
/// French Dispatch" or "The Italian Job" don't count.
fn tag_language(token: &str) -> Option<&'static str> {
    if token == "iTALiAN" {
        return Some("it");
    }
    if token.chars().any(|c| c.is_lowercase()) || token.len() < 3 {
        return match token {
            "VF" => Some("fr"),
            _ => None,
        };
    }
    Some(match token {
        "MULTI" | "DUAL" | "MULTi" => MULTI,
        "ENG" | "ENGLISH" => "en",
        "ITA" | "ITALIAN" => "it",
        "FRENCH" | "TRUEFRENCH" | "VFF" | "VFQ" | "VFI" | "FRA" => "fr",
        "GER" | "GERMAN" | "DEUTSCH" => "de",
        "SPA" | "SPANISH" | "ESP" | "CASTELLANO" | "LATINO" | "LAT" => "es",
        "POR" | "PORTUGUESE" | "DUBLADO" => "pt",
        "RUS" | "RUSSIAN" => "ru",
        "UKR" | "UKRAINIAN" => "uk",
        "POL" | "POLISH" | "PLDUB" => "pl",
        "HIN" | "HINDI" => "hi",
        "TAM" | "TAMIL" => "ta",
        "TEL" | "TELUGU" => "te",
        "KOR" | "KOREAN" => "ko",
        "JPN" | "JAPANESE" => "ja",
        "CHI" | "CHINESE" | "MANDARIN" | "CANTONESE" => "zh",
        "TUR" | "TURKISH" => "tr",
        "ARABIC" => "ar",
        "DUTCH" => "nl",
        "HUN" | "HUNGARIAN" => "hu",
        "CZE" | "CZECH" => "cs",
        _ => return None,
    })
}

/// A settings language code as ISO 639-1 ("eng" -> "en", "pt-BR" -> "pt").
fn normalize(code: &str) -> String {
    let base = code
        .split(['-', '_'])
        .next()
        .unwrap_or(code)
        .to_ascii_lowercase();
    match base.as_str() {
        "eng" => "en",
        "ita" => "it",
        "fre" | "fra" => "fr",
        "ger" | "deu" => "de",
        "spa" => "es",
        "por" => "pt",
        "rus" => "ru",
        "jpn" => "ja",
        "kor" => "ko",
        "chi" | "zho" => "zh",
        "hin" => "hi",
        "pol" => "pl",
        "tur" => "tr",
        "ara" => "ar",
        "dut" | "nld" => "nl",
        _ => return base,
    }
    .to_owned()
}

/// Whether a source is clearly in none of the `wanted` audio languages.
/// Untagged and MULTI sources are never "other".
pub fn is_other(langs: &[String], wanted: &[String]) -> bool {
    if langs.is_empty() || wanted.is_empty() || langs.iter().any(|l| l == MULTI) {
        return false;
    }
    let wanted: Vec<String> = wanted.iter().map(|w| normalize(w)).collect();
    !langs.iter().any(|l| wanted.contains(l))
}

/// [`detect`] on everything an add-on says about a stream.
pub fn of_stream(st: &Stream) -> Vec<String> {
    let text = [
        st.name.as_deref(),
        st.title.as_deref(),
        st.description.as_deref(),
        st.behavior_hints.filename.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n");
    detect(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en() -> Vec<String> {
        vec!["en".into()]
    }

    #[test]
    fn flags_and_tags() {
        assert_eq!(detect("Movie.2020.1080p 🇮🇹"), vec!["it"]);
        assert_eq!(detect("Movie.2020.iTALiAN.1080p"), vec!["it"]);
        assert_eq!(detect("Movie 2020 FRENCH 1080p"), vec!["fr"]);
        assert_eq!(
            detect("Movie.2020.MULTI.1080p 🇬🇧 / 🇫🇷"),
            vec!["en", "fr", "multi"]
        );
        assert!(detect("The.French.Dispatch.2021.1080p.WEB").is_empty());
        assert!(detect("The Italian Job 2003 1080p").is_empty());
    }

    #[test]
    fn keeps_untagged_multi_and_wanted() {
        assert!(!is_other(&detect("Show.S01E01.1080p.WEB-DL"), &en()));
        assert!(!is_other(&detect("Show S01 MULTI 1080p 🇮🇹"), &en()));
        assert!(!is_other(&detect("Show 🇬🇧 🇮🇹"), &en()));
        assert!(is_other(&detect("Show S01E01 ITA 1080p"), &en()));
        assert!(is_other(&detect("Show 🇪🇸 LATINO"), &["eng".into()]));
        assert!(!is_other(&detect("Show 🇧🇷 DUBLADO"), &["pt-BR".into()]));
    }
}
