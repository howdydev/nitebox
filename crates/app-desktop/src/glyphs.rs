//! Text that every TV can draw. Some Android TV devices (Fire TV on Fire
//! OS 7) have no font for symbols and emoji, so ★, ✓, ♪ and the emoji in
//! add-on stream titles show as empty boxes. On Android, swap the few
//! symbols the app uses for plain text and drop other symbols and emoji;
//! elsewhere text is unchanged.

use std::borrow::Cow;

/// Text safe to draw on any TV (unchanged on other platforms).
pub fn safe(s: &str) -> Cow<'_, str> {
    if cfg!(target_os = "android") {
        plain(s)
    } else {
        Cow::Borrowed(s)
    }
}

/// The rating label: "★ 7.1", or "IMDb 7.1" where ★ may not draw.
pub fn rating(r: &str) -> String {
    if cfg!(target_os = "android") {
        format!("IMDb {r}")
    } else {
        format!("★ {r}")
    }
}

/// Characters common fonts (Roboto) have: letters of any script, Latin
/// punctuation, general punctuation (dashes, quotes, bullet, ellipsis),
/// currency.
fn drawable(c: char) -> bool {
    let u = c as u32;
    u < 0x2100 && !(0x2000..0x2010).contains(&u) && !(0x200b..=0x200f).contains(&u)
        || (0x20a0..0x20c0).contains(&u)
        || (c.is_alphanumeric() && u < 0x1_f000)
}

fn plain(s: &str) -> Cow<'_, str> {
    if s.chars().all(|c| drawable(c) || c.is_whitespace()) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '♪' | '♫' | '♬' => out.push('#'),
            '⋯' => out.push_str("..."),
            '→' => out.push_str("->"),
            c if c.is_whitespace() || drawable(c) => out.push(c),
            _ => {}
        }
    }
    // Tidy the gaps a dropped symbol leaves ("★ 7.1" -> "7.1").
    let tidy: Vec<String> = out
        .lines()
        .map(|l| {
            l.split(' ')
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    Cow::Owned(tidy.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_symbols_keeps_text() {
        assert_eq!(plain("Plain café – “ok” …"), "Plain café – “ok” …");
        assert_eq!(plain("✓ WATCHED"), "WATCHED");
        assert_eq!(plain("👤 45 💾 2.1 GB ⚙️ TPB 🇬🇧"), "45 2.1 GB TPB");
        assert_eq!(
            plain("♪ Never gonna ♪\nline two"),
            "# Never gonna #\nline two"
        );
        assert_eq!(plain("Добро 日本語"), "Добро 日本語");
    }
}
