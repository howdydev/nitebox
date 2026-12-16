//! "Play a link or magnet": what a pasted text points at.

use mp_core::torrent::TorrentRef;

#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    /// A plain http(s) link to a video (or a debrid download link).
    Url(String),
    /// A magnet link or a bare info hash. `name` from the magnet's `dn`.
    Torrent {
        torrent: TorrentRef,
        name: Option<String>,
    },
}

impl Link {
    /// A title for the player.
    pub fn title(&self) -> String {
        match self {
            Link::Url(u) => {
                let path = u.split(['?', '#']).next().unwrap_or(u);
                let last = path
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or(path);
                let name = percent_decode(last);
                if name.is_empty() { u.clone() } else { name }
            }
            Link::Torrent { torrent, name } => name
                .clone()
                .unwrap_or_else(|| format!("Torrent {}", &torrent.info_hash.as_str()[..8])),
        }
    }

    /// A stable id for the player session (never saved to the library).
    pub fn id(&self) -> String {
        match self {
            Link::Url(u) => format!("link:{u}"),
            Link::Torrent { torrent, .. } => format!("link:{}", torrent.info_hash),
        }
    }
}

pub fn parse(text: &str) -> Result<Link, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("Paste a magnet link, an info hash or a video URL.".into());
    }
    if let Some(query) = t.strip_prefix("magnet:?") {
        return magnet(query);
    }
    if t.starts_with("http://") || t.starts_with("https://") {
        return Ok(Link::Url(t.to_owned()));
    }
    if let Ok(hash) = t.parse() {
        return Ok(Link::Torrent {
            torrent: TorrentRef::new(hash),
            name: None,
        });
    }
    Err("That isn't a magnet link, an info hash or an http(s) link.".into())
}

fn magnet(query: &str) -> Result<Link, String> {
    let mut hash = None;
    let mut name = None;
    let mut trackers = Vec::new();
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let v = percent_decode(v);
        match k {
            "xt" => {
                if let Some(h) = v.strip_prefix("urn:btih:") {
                    hash = h.parse().ok();
                }
            }
            "dn" => name = Some(v.replace('+', " ")),
            "tr" => trackers.push(v),
            _ => {}
        }
    }
    let hash = hash.ok_or("This magnet link has no BitTorrent info hash (xt=urn:btih:…).")?;
    let mut torrent = TorrentRef::new(hash);
    torrent.trackers = trackers;
    Ok(Link::Torrent { torrent, name })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) =
                u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINTEL: &str = "08ada5a7a6183aae1e09d831df6748d566095a10";

    #[test]
    fn magnets_hashes_and_urls() {
        let m = parse(&format!(
            "magnet:?xt=urn:btih:{SINTEL}&dn=Sintel&tr=udp%3A%2F%2Fexplodie.org%3A6969"
        ))
        .unwrap();
        match &m {
            Link::Torrent { torrent, name } => {
                assert_eq!(torrent.info_hash.as_str(), SINTEL);
                assert_eq!(name.as_deref(), Some("Sintel"));
                assert_eq!(torrent.trackers, vec!["udp://explodie.org:6969"]);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(m.title(), "Sintel");
        assert!(matches!(
            parse(&format!("  {} ", SINTEL.to_uppercase())),
            Ok(Link::Torrent { .. })
        ));
        let u = parse("https://example.com/films/Big%20Buck%20Bunny.mp4?x=1").unwrap();
        assert_eq!(u.title(), "Big Buck Bunny.mp4");
        assert!(parse("hello").is_err());
        assert!(parse("magnet:?dn=x").is_err());
    }
}
