//! Community reviews on title pages: Trakt comments and TMDB reviews, from
//! the Nitebox server (`crates/sync-server/src/reviews.rs`), so nobody needs
//! a key or an account to read them. Left out on kids profiles, where
//! strangers' unfiltered text doesn't belong.

use serde_json::Value;

use crate::{ReviewData, glyphs};

/// Shown in Settings > About, as Trakt's API policy asks.
pub const TRAKT_NOTICE: &str = "Nitebox uses Trakt but is not endorsed or certified by Trakt";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Review {
    /// "Trakt" or "TMDB".
    pub source: String,
    pub author: String,
    /// Out of 10.
    pub rating: Option<u8>,
    pub likes: u32,
    /// "2024-03-02".
    pub date: Option<String>,
    pub spoiler: bool,
    pub text: String,
}

/// The server's answer: `{ "reviews": [...] }`.
fn parse(answer: &Value) -> Vec<Review> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    answer["reviews"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| Review {
            source: text(&r["source"]),
            author: text(&r["author"]),
            rating: r["rating"].as_u64().and_then(|n| u8::try_from(n).ok()),
            likes: r["likes"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
            date: r["date"].as_str().map(str::to_owned),
            spoiler: r["spoiler"].as_bool().unwrap_or(false),
            text: text(&r["text"]),
        })
        .filter(|r| !r.text.is_empty())
        .collect()
}

/// Where a title's reviews are, or `None` for ids the server doesn't know
/// (only IMDb ids) and types without reviews.
pub fn url(base: &str, type_: &str, id: &str) -> Option<String> {
    let known = matches!(type_, "movie" | "series")
        && id
            .strip_prefix("tt")
            .is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()));
    known.then(|| format!("{}/reviews/{type_}/{id}.json", base.trim_end_matches('/')))
}

pub async fn fetch(http: &reqwest::Client, url: &str) -> Result<Vec<Review>, reqwest::Error> {
    let answer: Value = http
        .get(url)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(parse(&answer))
}

/// "2 March 2024".
fn long_date(date: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let mut parts = date.split('-');
    let year: u32 = parts.next()?.parse().ok()?;
    let month: usize = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    Some(format!(
        "{day} {} {year}",
        MONTHS.get(month.checked_sub(1)?)?
    ))
}

impl Review {
    /// "Trakt  ·  42 likes  ·  2 March 2024".
    fn footer(&self) -> String {
        let mut parts = vec![self.source.clone()];
        match self.likes {
            0 => {}
            1 => parts.push("1 like".into()),
            n => parts.push(format!("{n} likes")),
        }
        parts.extend(self.date.as_deref().and_then(long_date));
        parts.join("  ·  ")
    }

    pub fn view(&self) -> ReviewData {
        ReviewData {
            author: glyphs::safe(&self.author).as_ref().into(),
            initials: crate::extras::initials(&self.author).into(),
            rating: self
                .rating
                .map(|r| format!("{r}/10"))
                .unwrap_or_default()
                .into(),
            footer: self.footer().into(),
            // The card shows a few lines: no need to lay out an essay.
            excerpt: if self.spoiler {
                Default::default()
            } else {
                let short: String = self.text.chars().take(420).collect();
                glyphs::safe(&short.replace('\n', " ")).as_ref().into()
            },
            spoiler: self.spoiler,
        }
    }
}

/// Reviews for the mock catalog, clearly made up.
pub fn samples() -> Vec<Review> {
    (0..6)
        .map(|i| Review {
            source: if i % 2 == 0 { "Trakt" } else { "TMDB" }.into(),
            author: format!("Sample Reviewer {}", i + 1),
            rating: (i != 3).then_some(6 + (i % 4) as u8),
            likes: if i % 2 == 0 { 40 - i * 5 } else { 0 },
            date: Some(format!("2024-0{}-1{i}", i + 1)),
            spoiler: i == 2,
            text: "A sample review, shown for layout only. It goes on for a few sentences so the \
                   card has to cut it short.\n\nThe rest is in the reader, which scrolls when the \
                   text is longer than the window. "
                .repeat(1 + i as usize * 3),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_imdb_titles_have_reviews() {
        assert_eq!(
            url("https://x.app/", "movie", "tt0111161").as_deref(),
            Some("https://x.app/reviews/movie/tt0111161.json")
        );
        assert_eq!(url("https://x.app", "movie", "kitsu:1"), None);
        assert_eq!(url("https://x.app", "channel", "tt1"), None);
        assert_eq!(url("https://x.app", "movie", "tt"), None);
    }

    #[test]
    fn answers_are_read_and_spoilers_hidden() {
        let a: Value = serde_json::from_str(
            r#"{"cacheMaxAge":3600,"reviews":[{"source":"Trakt","author":"Sam Lee","rating":8,
            "likes":1,"date":"2024-03-02","spoiler":true,"text":"He was dead."},
            {"source":"TMDB","author":"Kim","rating":null,"likes":0,"date":null,
            "spoiler":false,"text":"Fine\nfilm"}]}"#,
        )
        .unwrap();
        let reviews = parse(&a);
        let v = reviews[0].view();
        assert_eq!(v.footer, "Trakt  ·  1 like  ·  2 March 2024");
        assert_eq!(v.rating, "8/10");
        assert_eq!(v.excerpt, "", "no spoiler text on the card");
        let v = reviews[1].view();
        assert_eq!((v.footer.as_str(), v.rating.as_str()), ("TMDB", ""));
        assert_eq!(v.excerpt, "Fine film");
    }
}
