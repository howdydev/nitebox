//! Episodes of the shows the user follows (watched some of, or saved to
//! My List): the Calendar tab, "New episode" badges on Continue watching
//! and the "a new episode is out" reminder.
//!
//! Air dates come from the add-on's episode list (`released`, an ISO date).
//! They are calendar dates, so everything here works in whole local days
//! (days since 1970-01-01).

use mp_core::addons::MetaItem;
use mp_core::library::ItemMeta;

/// Badge on a Continue watching card whose next episode came out after the
/// user finished the last one.
pub const NEW_EPISODE_BADGE: &str = "NEW EPISODE";
/// The calendar shows episodes from this many days back...
pub const PAST_DAYS: i64 = 7;
/// ...to this many days ahead.
pub const FUTURE_DAYS: i64 = 90;
/// Most followed shows looked up on each Home load (one meta request each,
/// cached by the add-on client).
pub const MAX_FOLLOWED: usize = 30;
/// Library key/value: the last local day the "new episode" reminder covered.
pub const REMINDED_KV: &str = "calendar.reminded_day";

/// One episode of a series, with its air day when known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Episode {
    pub season: u32,
    pub episode: u32,
    pub day: Option<i64>,
    pub title: Option<String>,
}

/// The series' real episodes (no specials), in order.
pub fn episodes(meta: &MetaItem) -> Vec<Episode> {
    let mut eps: Vec<Episode> = meta
        .videos
        .iter()
        .filter_map(|v| {
            Some(Episode {
                season: v.season.filter(|&s| s > 0)?,
                episode: v.episode?,
                day: v.released.as_deref().and_then(parse_day),
                title: v.title.clone().filter(|t| !t.trim().is_empty()),
            })
        })
        .collect();
    eps.sort_by_key(|e| (e.season, e.episode));
    eps.dedup_by_key(|e| (e.season, e.episode));
    eps
}

/// "2025-03-07T00:00:00.000Z" (or just "2025-03-07") as a day number.
pub fn parse_day(s: &str) -> Option<i64> {
    let s = s.trim();
    let date = s.get(..10)?;
    let mut it = date.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: u32 = it.next()?.parse().ok()?;
    let d: u32 = it.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(1900..=2200).contains(&y) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// (year, month, day) of a day number.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Local time minus UTC, in milliseconds (Windows asks the system; other
/// platforms use UTC, which is at most a few hours off for "today").
fn local_offset_ms() -> i64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        // SAFETY: plain C struct, filled in by the call.
        let mut tz: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
        let id = unsafe { GetTimeZoneInformation(&mut tz) };
        let bias = match id {
            // TIME_ZONE_ID_DAYLIGHT
            2 => tz.Bias + tz.DaylightBias,
            // TIME_ZONE_ID_STANDARD
            1 => tz.Bias + tz.StandardBias,
            // TIME_ZONE_ID_UNKNOWN (no daylight saving)
            0 => tz.Bias,
            _ => 0,
        };
        -i64::from(bias) * 60_000
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// The local day of a Unix time in milliseconds.
pub fn local_day(ms: i64) -> i64 {
    (ms + local_offset_ms()).div_euclid(86_400_000)
}

/// Today, as a local day number.
pub fn today() -> i64 {
    local_day(mp_core::library::now_ms())
}

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// "Today", "Tomorrow", "Yesterday", else "Fri 20 Dec".
pub fn day_label(day: i64, today: i64) -> String {
    match day - today {
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        -1 => "Yesterday".into(),
        _ => {
            // 1970-01-01 was a Thursday.
            let wd = WEEKDAYS[(day + 3).rem_euclid(7) as usize];
            let (_, m, d) = civil_from_days(day);
            format!("{wd} {d} {}", MONTHS[(m - 1) as usize])
        }
    }
}

/// An episode on the calendar.
#[derive(Debug, Clone, PartialEq)]
pub struct CalendarEntry {
    /// The show, as the library stores it.
    pub show: ItemMeta,
    pub season: u32,
    pub episode: u32,
    pub day: i64,
    pub title: Option<String>,
}

impl CalendarEntry {
    /// Card subtitle: "S2 · E5 · Fri 20 Dec".
    pub fn label(&self, today: i64) -> String {
        format!(
            "S{} · E{} · {}",
            self.season,
            self.episode,
            day_label(self.day, today)
        )
    }
}

/// Calendar rows, in order: (title, which entries go in it).
pub const GROUPS: [&str; 5] = ["Recently aired", "Today", "Tomorrow", "This week", "Later"];

/// Which of [`GROUPS`] an air day belongs to.
pub fn group(day: i64, today: i64) -> usize {
    match day - today {
        d if d < 0 => 0,
        0 => 1,
        1 => 2,
        d if d <= 7 => 3,
        _ => 4,
    }
}

/// Episodes of the followed shows that aired in the last [`PAST_DAYS`] or
/// air in the next [`FUTURE_DAYS`], soonest first ("Recently aired" newest
/// first).
pub fn calendar(shows: &[(ItemMeta, MetaItem)], today: i64) -> Vec<CalendarEntry> {
    let mut out: Vec<CalendarEntry> = Vec::new();
    for (show, meta) in shows {
        for e in episodes(meta) {
            let Some(day) = e.day else { continue };
            if day < today - PAST_DAYS || day > today + FUTURE_DAYS {
                continue;
            }
            out.push(CalendarEntry {
                show: show.clone(),
                season: e.season,
                episode: e.episode,
                day,
                title: e.title,
            });
        }
    }
    out.sort_by(|a, b| {
        let key = |e: &CalendarEntry| if e.day < today { -e.day } else { e.day };
        (
            group(a.day, today),
            key(a),
            &a.show.name,
            a.season,
            a.episode,
        )
            .cmp(&(
                group(b.day, today),
                key(b),
                &b.show.name,
                b.season,
                b.episode,
            ))
    });
    out
}

/// The reminder after new episodes aired since the last one (`last_day`):
/// (title, body), or `None` when nothing new aired.
pub fn reminder(entries: &[CalendarEntry], last_day: i64, today: i64) -> Option<(String, String)> {
    let mut aired: Vec<&CalendarEntry> = entries
        .iter()
        .filter(|e| e.day > last_day && e.day <= today)
        .collect();
    aired.sort_by_key(|e| std::cmp::Reverse(e.day));
    let first = aired.first()?;
    let mut shows: Vec<&str> = Vec::new();
    for e in &aired {
        if !shows.contains(&e.show.name.as_str()) {
            shows.push(&e.show.name);
        }
    }
    let ep = format!("S{} E{}", first.season, first.episode);
    let title = match shows.len() {
        1 if aired.len() == 1 => format!("New episode of {}", first.show.name),
        1 => format!("New episodes of {}", first.show.name),
        n => format!("New episodes of {n} of your shows"),
    };
    let body = if shows.len() == 1 {
        format!(
            "{ep}{} is out. It's at the front of Continue watching.",
            first
                .title
                .as_deref()
                .map(|t| format!(", \"{t}\","))
                .unwrap_or_default()
        )
    } else {
        format!("{} and more. See them in Calendar.", shows[..2].join(", "))
    };
    Some((title, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_round_trip() {
        assert_eq!(parse_day("1970-01-01"), Some(0));
        assert_eq!(parse_day("2026-12-19T00:00:00.000Z"), Some(20_806));
        assert_eq!(civil_from_days(20_806), (2026, 12, 19));
        assert_eq!(parse_day("soon"), None);
        // 2026-12-19 is a Saturday.
        assert_eq!(day_label(20_806, 20_800), "Sat 19 Dec");
        assert_eq!(day_label(20_801, 20_800), "Tomorrow");
    }

    #[test]
    fn groups() {
        assert_eq!(group(9, 10), 0);
        assert_eq!(group(10, 10), 1);
        assert_eq!(group(11, 10), 2);
        assert_eq!(group(17, 10), 3);
        assert_eq!(group(18, 10), 4);
    }
}
