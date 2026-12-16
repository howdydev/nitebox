//! Query normalisation and text relevance.

/// Shortest query worth sending to add-ons (in characters, after trimming).
pub const MIN_QUERY_CHARS: usize = 2;

/// A cleaned-up query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    /// What is sent to add-ons: trimmed, inner whitespace collapsed.
    pub text: String,
    /// Lowercase, accent-folded words used for matching and cache keys.
    pub words: Vec<String>,
    /// A trailing year such as "dune 2021", used to boost matching titles.
    pub year: Option<u16>,
}

impl Query {
    /// `None` when the query is too short to search.
    pub fn parse(raw: &str) -> Option<Self> {
        let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.chars().count() < MIN_QUERY_CHARS {
            return None;
        }
        let words = words(&text);
        if words.is_empty() {
            return None;
        }
        let year = words
            .last()
            .filter(|_| words.len() > 1)
            .and_then(|w| parse_year(w));
        Some(Self { text, words, year })
    }

    /// Stable key for caches: case and accents ignored.
    pub fn key(&self) -> String {
        self.words.join(" ")
    }

    /// Words without a trailing year.
    fn title_words(&self) -> &[String] {
        match self.year {
            Some(_) => &self.words[..self.words.len() - 1],
            None => &self.words,
        }
    }

    /// How well `title` (released in `year`) matches, 0 to 100.
    pub fn relevance(&self, title: &str, year: Option<u16>) -> u32 {
        let title_words = words(title);
        let q = self.title_words();
        let q_joined = q.join(" ");
        let t_joined = title_words.join(" ");
        let mut score: u32 = if t_joined == q_joined || t_joined == self.key() {
            90
        } else if t_joined.starts_with(&format!("{q_joined} ")) {
            75
        } else if q
            .iter()
            .all(|w| title_words.iter().any(|t| t.starts_with(w)))
        {
            60
        } else if q
            .iter()
            .any(|w| title_words.iter().any(|t| t.starts_with(w)))
        {
            35
        } else {
            10
        };
        if let (Some(want), Some(got)) = (self.year, year) {
            if want == got {
                score += 10;
            } else {
                score = score.saturating_sub(10);
            }
        }
        score
    }
}

/// Lowercase alphanumeric words with common accents folded, so "Amélie"
/// matches "amelie".
pub fn words(s: &str) -> Vec<String> {
    let folded: String = s
        .chars()
        .flat_map(char::to_lowercase)
        .map(fold)
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    folded.split_whitespace().map(str::to_owned).collect()
}

fn fold(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        other => other,
    }
}

fn parse_year(w: &str) -> Option<u16> {
    (w.len() == 4)
        .then(|| w.parse::<u16>().ok())
        .flatten()
        .filter(|y| (1880..=2100).contains(y))
}

/// First four-digit year in a `releaseInfo` such as "2019" or "2019-2023".
pub fn year_of(release_info: Option<&str>) -> Option<u16> {
    let s = release_info?;
    s.as_bytes()
        .windows(4)
        .position(|w| w.iter().all(u8::is_ascii_digit))
        .and_then(|i| parse_year(&s[i..i + 4]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_normalises() {
        assert_eq!(Query::parse(" "), None);
        assert_eq!(Query::parse("a"), None);
        let q = Query::parse("  The   Matrix ").unwrap();
        assert_eq!(q.text, "The Matrix");
        assert_eq!(q.key(), "the matrix");
        assert_eq!(q.year, None);
        let q = Query::parse("Dune 2021").unwrap();
        assert_eq!(q.year, Some(2021));
        assert_eq!(
            Query::parse("1917").unwrap().year,
            None,
            "a lone year is a title"
        );
        assert_eq!(Query::parse("Amélie").unwrap().key(), "amelie");
    }

    #[test]
    fn relevance_orders_sensibly() {
        let q = Query::parse("the office").unwrap();
        let exact = q.relevance("The Office", None);
        let prefix = q.relevance("The Office Christmas Party", None);
        let words = q.relevance("Office, The", None);
        let some = q.relevance("The Bear", None);
        let none = q.relevance("Severance", None);
        assert!(exact > prefix && prefix > words && words > some && some > none);
    }

    #[test]
    fn year_boosts_and_penalises() {
        let q = Query::parse("dune 2021").unwrap();
        assert!(q.relevance("Dune", Some(2021)) > q.relevance("Dune", Some(1984)));
        assert_eq!(q.relevance("Dune", Some(2021)), 100);
    }

    #[test]
    fn years_from_release_info() {
        assert_eq!(year_of(Some("2019")), Some(2019));
        assert_eq!(year_of(Some("2005–2013")), Some(2005));
        assert_eq!(year_of(Some("TBA")), None);
        assert_eq!(year_of(None), None);
    }
}
