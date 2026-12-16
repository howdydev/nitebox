use std::fmt;
use std::str::FromStr;

use crate::DebridError;

/// A BitTorrent v1 info hash, normalized to 40 lowercase hex characters.
///
/// Parses hex (any case) and the 32-character base32 form found in some
/// magnet links.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InfoHash(String);

impl InfoHash {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Extract the info hash from a `magnet:?xt=urn:btih:...` link.
    pub fn from_magnet(magnet: &str) -> Result<Self, DebridError> {
        let url =
            url::Url::parse(magnet).map_err(|_| DebridError::InvalidHash(magnet.to_owned()))?;
        url.query_pairs()
            .filter(|(k, _)| k == "xt")
            .find_map(|(_, v)| {
                let lower = v.to_ascii_lowercase();
                lower.strip_prefix("urn:btih:").map(|h| h.to_owned())
            })
            .ok_or_else(|| DebridError::InvalidHash(magnet.to_owned()))
            .and_then(|h| h.parse())
    }
}

impl FromStr for InfoHash {
    type Err = DebridError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(InfoHash(s.to_ascii_lowercase()));
        }
        if s.len() == 32
            && let Some(bytes) = base32_decode(s)
        {
            let hex = bytes.iter().map(|b| format!("{b:02x}")).collect();
            return Ok(InfoHash(hex));
        }
        Err(DebridError::InvalidHash(s.to_owned()))
    }
}

impl fmt::Display for InfoHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for InfoHash {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// RFC 4648 base32 without padding; 32 chars -> 20 bytes.
fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(20);
    let (mut buf, mut bits) = (0u64, 0u32);
    for c in s.bytes() {
        let v = match c.to_ascii_uppercase() {
            c @ b'A'..=b'Z' => c - b'A',
            c @ b'2'..=b'7' => c - b'2' + 26,
            _ => return None,
        };
        buf = (buf << 5) | u64::from(v);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    (out.len() == 20).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_any_case() {
        let h: InfoHash = "08ADA5A7A6183AAE1E09D831DF6748D566095A10".parse().unwrap();
        assert_eq!(h.as_str(), "08ada5a7a6183aae1e09d831df6748d566095a10");
    }

    #[test]
    fn parses_base32() {
        // base32 of the 20 bytes 0x00..0x13
        let hex: String = (0u8..20).map(|b| format!("{b:02x}")).collect();
        let h: InfoHash = "AAAQEAYEAUDAOCAJBIFQYDIOB4IBCEQT".parse().unwrap();
        assert_eq!(h.as_str(), hex);
    }

    #[test]
    fn rejects_garbage() {
        assert!("xyz".parse::<InfoHash>().is_err());
        assert!(
            "g8ada5a7a6183aae1e09d831df6748d566095a10"
                .parse::<InfoHash>()
                .is_err()
        );
    }

    #[test]
    fn from_magnet() {
        let m = "magnet:?xt=urn:btih:08ADA5A7A6183AAE1E09D831DF6748D566095A10&dn=Sintel&tr=udp%3A%2F%2Fexample.org%3A80";
        let h = InfoHash::from_magnet(m).unwrap();
        assert_eq!(h.as_str(), "08ada5a7a6183aae1e09d831df6748d566095a10");
    }
}
