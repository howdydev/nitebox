//! Picking the search result that is really the title on disk.
//!
//! Wrong matches are worse than none (the file would show under another
//! film), so only close name matches with a fitting year are taken.

use crate::index::{Match, Title, TitleKind};

/// A search result, as the app's search returned it.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// Only IMDb ids (`tt…`) can be matched: add-ons serve those.
    pub id: String,
    /// "movie" or "series".
    pub type_: String,
    pub name: String,
    pub year: Option<u16>,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub description: Option<String>,
    pub release_info: Option<String>,
}

/// Lowercase words without punctuation, "&" read as "and", a leading
/// "the" dropped.
fn norm(s: &str) -> Vec<String> {
    let mut words: Vec<String> = s
        .split(|c: char| !c.is_alphanumeric() && c != '&' && c != '\'')
        .map(|w| w.replace('\'', "").to_lowercase())
        .filter(|w| !w.is_empty())
        .map(|w| if w == "&" { "and".to_owned() } else { w })
        .collect();
    if words.len() > 1 && words[0] == "the" {
        words.remove(0);
    }
    words
}

/// 0 to 100: how well the names agree.
fn name_score(a: &str, b: &str) -> u32 {
    let (a, b) = (norm(a), norm(b));
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    if a == b {
        return 100;
    }
    // "The Office US" vs "The Office": one is the other plus a word or two.
    let (short, long) = if a.len() <= b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    if long.starts_with(short) && long.len() - short.len() <= 1 {
        return 85;
    }
    let common = short.iter().filter(|w| long.contains(w)).count();
    (common * 100 / long.len()) as u32
}

fn is_imdb(id: &str) -> bool {
    id.len() > 2 && id.starts_with("tt") && id[2..].bytes().all(|b| b.is_ascii_digit())
}

/// The best fitting candidate for a title, if any is close enough.
pub fn choose(title: &Title, candidates: &[Candidate]) -> Option<Match> {
    let want = title.kind.stremio_type();
    let mut best: Option<(u32, &Candidate)> = None;
    for (rank, c) in candidates.iter().enumerate() {
        if c.type_ != want || !is_imdb(&c.id) {
            continue;
        }
        let name = name_score(&title.name, &c.name);
        let year_ok = match (title.year, c.year) {
            (Some(a), Some(b)) => a.abs_diff(b) <= 1,
            _ => true,
        };
        let exact_year = title.year.is_some() && title.year == c.year;
        let accept = match title.kind {
            // A film needs the right year when the file says one.
            TitleKind::Movie => year_ok && (name >= 85 || (exact_year && name >= 60)),
            // Series files rarely carry a year; when they do it is often
            // the first season's, so it only helps.
            TitleKind::Series => name >= 85 || (exact_year && name >= 60),
        };
        if !accept {
            continue;
        }
        // Earlier results (the search's own ranking) win ties.
        let score = name * 10 + u32::from(exact_year) * 50 + 40u32.saturating_sub(rank as u32);
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, c));
        }
    }
    best.map(|(_, c)| Match {
        id: c.id.clone(),
        name: c.name.clone(),
        poster: c.poster.clone(),
        background: c.background.clone(),
        description: c.description.clone(),
        release_info: c.release_info.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Lookup;

    fn title(kind: TitleKind, name: &str, year: Option<u16>) -> Title {
        Title {
            kind,
            name: name.into(),
            year,
            lookup: Lookup::Pending,
            matched: None,
        }
    }

    fn cand(id: &str, type_: &str, name: &str, year: Option<u16>) -> Candidate {
        Candidate {
            id: id.into(),
            type_: type_.into(),
            name: name.into(),
            year,
            poster: None,
            background: None,
            description: None,
            release_info: year.map(|y| y.to_string()),
        }
    }

    #[test]
    fn exact_name_and_year() {
        let t = title(TitleKind::Movie, "Inception", Some(2010));
        let c = [
            cand("tt0000001", "movie", "Inception: The Cobol Job", Some(2010)),
            cand("tt1375666", "movie", "Inception", Some(2010)),
        ];
        assert_eq!(choose(&t, &c).unwrap().id, "tt1375666");
    }

    #[test]
    fn wrong_year_or_type_is_refused() {
        let t = title(TitleKind::Movie, "Dune", Some(2021));
        assert!(choose(&t, &[cand("tt0087182", "movie", "Dune", Some(1984))]).is_none());
        assert!(choose(&t, &[cand("tt1160419", "series", "Dune", Some(2021))]).is_none());
        assert_eq!(
            choose(&t, &[cand("tt1160419", "movie", "Dune", Some(2021))])
                .unwrap()
                .id,
            "tt1160419"
        );
    }

    #[test]
    fn remakes_pick_the_right_year() {
        let t = title(TitleKind::Movie, "Dune", Some(1984));
        let c = [
            cand("tt1160419", "movie", "Dune", Some(2021)),
            cand("tt0087182", "movie", "Dune", Some(1984)),
        ];
        assert_eq!(choose(&t, &c).unwrap().id, "tt0087182");
    }

    #[test]
    fn punctuation_and_articles() {
        let t = title(TitleKind::Series, "The Office US", None);
        let c = [cand("tt0386676", "series", "The Office", Some(2005))];
        assert_eq!(choose(&t, &c).unwrap().id, "tt0386676");
        let t = title(TitleKind::Movie, "Mission Impossible Fallout", Some(2018));
        let c = [cand(
            "tt4912910",
            "movie",
            "Mission: Impossible - Fallout",
            Some(2018),
        )];
        assert!(choose(&t, &c).is_some());
    }

    #[test]
    fn unrelated_titles_and_tmdb_ids_are_refused() {
        let t = title(TitleKind::Movie, "Big Buck Bunny", None);
        assert!(
            choose(
                &t,
                &[cand("tt0000002", "movie", "Bunny Lake Is Missing", None)]
            )
            .is_none()
        );
        assert!(choose(&t, &[cand("tmdb:10378", "movie", "Big Buck Bunny", None)]).is_none());
    }
}
