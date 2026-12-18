//! Merge results from many sources into one ranked, de-duplicated list.
//!
//! Two results are the same title when they share an IMDb id. Results
//! without one (custom add-on ids, TMDB titles with no IMDb link) fall back
//! to type + title + year.

use crate::query::{Query, words, year_of};
use mp_addons::MetaPreview;
use std::collections::HashMap;

/// Which row of the results a hit goes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    Movies,
    Series,
    /// Anime, channels, TV and other add-on types.
    Other,
}

impl Group {
    pub fn of(type_: &str) -> Self {
        match type_ {
            "movie" => Self::Movies,
            "series" => Self::Series,
            _ => Self::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Movies => "Movies",
            Self::Series => "Series",
            Self::Other => "More",
        }
    }
}

/// One title in the results.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    /// Id to open the title with, e.g. `tt0133093`. Add-on ids win over
    /// TMDB ones, because add-ons can serve meta and streams for them.
    pub id: String,
    pub type_: String,
    pub name: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub description: Option<String>,
    pub release_info: Option<String>,
    pub imdb_rating: Option<String>,
    /// Names of the sources that returned it, best first.
    pub sources: Vec<String>,
    /// Higher is better.
    pub score: u32,
}

impl SearchHit {
    pub fn group(&self) -> Group {
        Group::of(&self.type_)
    }

    pub fn year(&self) -> Option<u16> {
        year_of(self.release_info.as_deref())
    }

    /// Whether this came only from TMDB, i.e. no add-on knows it yet.
    pub fn from_addon(&self) -> bool {
        !self.id.starts_with("tmdb:")
    }
}

/// A result as one source returned it.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub meta: MetaPreview,
    /// IMDb id when known separately from `meta.id` (TMDB results).
    pub imdb_id: Option<String>,
    /// Position in the source's own list, 0 = its best match.
    pub position: usize,
}

/// The IMDb id in an add-on id such as `tt0944947` or `tt0944947:1:2`.
pub fn imdb_id(id: &str) -> Option<&str> {
    let head = id.split(':').next()?;
    (head.len() > 2 && head.starts_with("tt") && head[2..].bytes().all(|b| b.is_ascii_digit()))
        .then_some(head)
}

#[derive(Debug, Default)]
pub struct Merger {
    hits: Vec<Entry>,
    by_key: HashMap<String, usize>,
}

#[derive(Debug)]
struct Entry {
    hit: SearchHit,
    best_relevance: u32,
    best_position: usize,
    /// Rank of the best source (add-on order, TMDB last).
    best_source: usize,
}

impl Merger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.hits.len()
    }

    pub fn is_empty(&self) -> bool {
        self.hits.is_empty()
    }

    /// Add one source's results. `source_rank` orders sources (the user's
    /// add-on order); lower is preferred.
    pub fn add(
        &mut self,
        query: &Query,
        source: &str,
        source_rank: usize,
        candidates: impl IntoIterator<Item = Candidate>,
    ) {
        for c in candidates {
            if c.meta.name.trim().is_empty() || c.meta.id.is_empty() {
                continue;
            }
            let meta = c.meta;
            let imdb = c
                .imdb_id
                .as_deref()
                .and_then(imdb_id)
                .or_else(|| imdb_id(&meta.id))
                .map(str::to_owned);
            let year = year_of(meta.release_info.as_deref());
            let group = Group::of(&meta.type_);
            let title_key = format!(
                "{group:?}|{}|{}",
                words(&meta.name).join(" "),
                year.map(|y| y.to_string()).unwrap_or_default()
            );
            let relevance = query.relevance(&meta.name, year);
            let existing = imdb
                .as_ref()
                .and_then(|id| self.by_key.get(&format!("imdb|{id}")))
                .or_else(|| self.by_key.get(&title_key))
                .copied();
            let idx = match existing {
                Some(i) => {
                    let e = &mut self.hits[i];
                    merge_into(&mut e.hit, &meta, imdb.as_deref());
                    if !e.hit.sources.iter().any(|s| s == source) {
                        e.hit.sources.push(source.to_owned());
                    }
                    e.best_relevance = e.best_relevance.max(relevance);
                    e.best_position = e.best_position.min(c.position);
                    e.best_source = e.best_source.min(source_rank);
                    i
                }
                None => {
                    let id = match (&imdb, meta.id.starts_with("tmdb:")) {
                        (Some(tt), true) => tt.clone(),
                        _ => meta.id.clone(),
                    };
                    self.hits.push(Entry {
                        hit: SearchHit {
                            id,
                            type_: meta.type_.clone(),
                            name: meta.name.clone(),
                            poster: meta.poster.clone(),
                            background: meta.background.clone(),
                            description: meta.description.clone(),
                            release_info: meta.release_info.clone(),
                            imdb_rating: meta.imdb_rating.clone(),
                            sources: vec![source.to_owned()],
                            score: 0,
                        },
                        best_relevance: relevance,
                        best_position: c.position,
                        best_source: source_rank,
                    });
                    self.hits.len() - 1
                }
            };
            if let Some(tt) = &imdb {
                self.by_key.insert(format!("imdb|{tt}"), idx);
            }
            self.by_key.entry(title_key).or_insert(idx);
        }
    }

    /// Ranked hits, best first.
    pub fn ranked(&self) -> Vec<SearchHit> {
        let mut out: Vec<SearchHit> = self
            .hits
            .iter()
            .map(|e| {
                let mut hit = e.hit.clone();
                hit.score = score(e);
                hit
            })
            .collect();
        // Movies and series are ranked together: the best match comes first
        // whatever its type. Ties go to the better-rated title, then
        // first-seen order (stable sort).
        out.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| rating(b).total_cmp(&rating(a)))
        });
        out
    }
}

fn rating(h: &SearchHit) -> f32 {
    h.imdb_rating
        .as_deref()
        .and_then(|r| r.trim().parse::<f32>().ok())
        .filter(|r| r.is_finite())
        .unwrap_or(0.0)
}

fn score(e: &Entry) -> u32 {
    let position = 20u32.saturating_sub(e.best_position as u32);
    let agreement = 6 * (e.hit.sources.len() as u32).saturating_sub(1).min(4);
    let source = 5u32.saturating_sub(e.best_source as u32);
    let artwork = if e.hit.poster.is_some() { 3 } else { 0 };
    e.best_relevance * 2 + position + agreement + source + artwork
}

/// Fill gaps in `hit` from another source's copy of the same title.
fn merge_into(hit: &mut SearchHit, meta: &MetaPreview, imdb: Option<&str>) {
    // An add-on id beats a TMDB-only id.
    if hit.id.starts_with("tmdb:") {
        if !meta.id.starts_with("tmdb:") {
            hit.id = meta.id.clone();
        } else if let Some(tt) = imdb {
            hit.id = tt.to_owned();
        }
    }
    fill(&mut hit.poster, &meta.poster);
    fill(&mut hit.background, &meta.background);
    fill(&mut hit.description, &meta.description);
    fill(&mut hit.release_info, &meta.release_info);
    fill(&mut hit.imdb_rating, &meta.imdb_rating);
}

fn fill(slot: &mut Option<String>, from: &Option<String>) {
    if slot.as_deref().is_none_or(|s| s.trim().is_empty())
        && let Some(v) = from.as_deref().filter(|v| !v.trim().is_empty())
    {
        *slot = Some(v.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn meta(id: &str, type_: &str, name: &str, year: Option<&str>) -> MetaPreview {
        MetaPreview {
            id: id.into(),
            type_: type_.into(),
            name: name.into(),
            poster: None,
            poster_shape: None,
            description: None,
            release_info: year.map(Into::into),
            imdb_rating: None,
            genres: vec![],
            background: None,
            logo: None,
            runtime: None,
        }
    }

    fn cands(metas: Vec<MetaPreview>) -> Vec<Candidate> {
        metas
            .into_iter()
            .enumerate()
            .map(|(position, meta)| Candidate {
                meta,
                imdb_id: None,
                position,
            })
            .collect()
    }

    #[test]
    fn imdb_ids() {
        assert_eq!(imdb_id("tt0133093"), Some("tt0133093"));
        assert_eq!(imdb_id("tt0944947:1:2"), Some("tt0944947"));
        assert_eq!(imdb_id("tmdb:603"), None);
        assert_eq!(imdb_id("ttabc"), None);
        assert_eq!(imdb_id("tt"), None);
    }

    #[test]
    fn dedupes_by_imdb_and_fills_gaps() {
        let q = Query::parse("matrix").unwrap();
        let mut m = Merger::new();
        m.add(
            &q,
            "A",
            0,
            cands(vec![meta("tt0133093", "movie", "The Matrix", Some("1999"))]),
        );
        let mut with_poster = meta("tt0133093", "movie", "Matrix", None);
        with_poster.poster = Some("p.jpg".into());
        m.add(&q, "B", 1, cands(vec![with_poster]));
        let hits = m.ranked();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "The Matrix", "first source keeps its title");
        assert_eq!(hits[0].poster.as_deref(), Some("p.jpg"));
        assert_eq!(hits[0].sources, vec!["A", "B"]);
    }

    #[test]
    fn tmdb_result_joins_addon_result_and_takes_its_id() {
        let q = Query::parse("matrix").unwrap();
        let mut m = Merger::new();
        m.add(
            &q,
            "TMDB",
            9,
            vec![Candidate {
                meta: meta("tmdb:603", "movie", "The Matrix", Some("1999")),
                imdb_id: Some("tt0133093".into()),
                position: 0,
            }],
        );
        assert_eq!(m.ranked()[0].id, "tt0133093");
        m.add(
            &q,
            "Cinemeta",
            0,
            cands(vec![meta("tt0133093", "movie", "The Matrix", Some("1999"))]),
        );
        let hits = m.ranked();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].from_addon());
        assert_eq!(hits[0].sources, vec!["TMDB", "Cinemeta"]);
    }

    #[test]
    fn falls_back_to_title_and_year() {
        let q = Query::parse("naruto").unwrap();
        let mut m = Merger::new();
        m.add(
            &q,
            "A",
            0,
            cands(vec![meta("kitsu:11", "series", "Naruto", Some("2002"))]),
        );
        m.add(
            &q,
            "B",
            1,
            cands(vec![
                meta("mal:20", "series", "NARUTO", Some("2002")),
                meta("mal:21", "series", "Naruto", Some("2007")),
                meta("mal:22", "movie", "Naruto", Some("2002")),
            ]),
        );
        let hits = m.ranked();
        assert_eq!(hits.len(), 3, "different year or type stays separate");
        assert_eq!(hits[0].id, "kitsu:11");
        assert_eq!(hits[0].sources.len(), 2);
    }

    #[test]
    fn ranks_relevance_then_position_and_agreement() {
        let q = Query::parse("alien").unwrap();
        let mut m = Merger::new();
        m.add(
            &q,
            "A",
            0,
            cands(vec![
                meta("tt1", "movie", "Aliens vs Predator", None),
                meta("tt2", "movie", "Alien", Some("1979")),
                meta("tt3", "movie", "Paul", None),
            ]),
        );
        m.add(
            &q,
            "B",
            1,
            cands(vec![meta("tt4", "movie", "Alien Nation", None)]),
        );
        let ids: Vec<_> = m.ranked().into_iter().map(|h| h.id).collect();
        assert_eq!(ids, vec!["tt2", "tt4", "tt1", "tt3"]);
    }

    #[test]
    fn series_and_movies_rank_together() {
        let q = Query::parse("the office").unwrap();
        let mut m = Merger::new();
        m.add(
            &q,
            "A",
            0,
            cands(vec![meta("tt1", "movie", "The Office Party", None)]),
        );
        m.add(
            &q,
            "A",
            0,
            cands(vec![meta("tt2", "series", "The Office", None)]),
        );
        let ids: Vec<_> = m.ranked().into_iter().map(|h| h.id).collect();
        assert_eq!(ids, vec!["tt2", "tt1"], "exact series match beats a movie");
    }

    #[test]
    fn skips_nameless_results() {
        let q = Query::parse("x y").unwrap();
        let mut m = Merger::new();
        m.add(&q, "A", 0, cands(vec![meta("tt1", "movie", "  ", None)]));
        assert!(m.is_empty());
    }
}
