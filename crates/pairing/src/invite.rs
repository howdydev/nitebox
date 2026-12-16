//! Pairing codes, the invite link inside the QR code, and the QR itself.
//!
//! The device that is waiting to be paired (usually the TV) shows an
//! [`Invite`]: an 8-character code plus a QR code. The other device either
//! scans the QR (which also carries the addresses and the public key to
//! pin), or finds the TV on the network and the user types the code.
//!
//! The code is a password for a PAKE (SPAKE2), so an attacker on the
//! network gets one guess per connection and learns nothing to try offline;
//! the waiting device also closes the invite after a few wrong guesses.

use std::net::SocketAddr;
use std::time::{Duration, SystemTime};

use rand::Rng;
use url::Url;

use crate::identity::{b64, unb64};

/// Crockford base32: no I, L, O or U, so codes read aloud and type cleanly.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// 8 symbols: 40 bits.
pub const CODE_LEN: usize = 8;
/// How long an invite stays open.
pub const INVITE_TTL: Duration = Duration::from_secs(10 * 60);
/// Wrong codes allowed before the invite closes.
pub const MAX_ATTEMPTS: u32 = 5;

pub const URI_SCHEME: &str = "mpsync";

/// A random pairing code, `XXXXXXXX`.
pub fn new_code() -> String {
    let mut rng = rand::rng();
    (0..CODE_LEN)
        .map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char)
        .collect()
}

/// Shown as `XXXX-XXXX`.
pub fn display_code(code: &str) -> String {
    if code.len() == CODE_LEN {
        format!("{}-{}", &code[..4], &code[4..])
    } else {
        code.to_owned()
    }
}

/// Canonical form of what the user typed: separators and spaces dropped,
/// upper case, and the look-alikes Crockford maps (O to 0, I and L to 1).
/// `None` if it can't be a code.
pub fn normalize_code(typed: &str) -> Option<String> {
    let mut out = String::with_capacity(CODE_LEN);
    for c in typed.chars() {
        let c = match c.to_ascii_uppercase() {
            '-' | ' ' | '_' => continue,
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        if !c.is_ascii() || !ALPHABET.contains(&(c as u8)) {
            return None;
        }
        out.push(c);
    }
    (out.len() == CODE_LEN).then_some(out)
}

/// An open invite on the waiting device.
#[derive(Debug, Clone, PartialEq)]
pub struct Invite {
    /// The code, without separator. Show it with [`display_code`].
    pub code: String,
    pub expires_at: SystemTime,
    /// The link encoded in the QR code.
    pub link: InviteLink,
}

impl Invite {
    pub fn display_code(&self) -> String {
        display_code(&self.code)
    }

    pub fn qr(&self) -> QrMatrix {
        QrMatrix::encode(&self.link.to_uri())
    }

    pub fn is_expired(&self) -> bool {
        SystemTime::now() >= self.expires_at
    }
}

/// What the QR code says: where the waiting device listens, its public key
/// (pinned by the scanner) and the code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteLink {
    pub code: String,
    pub public_key: Vec<u8>,
    pub addrs: Vec<SocketAddr>,
    pub name: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LinkError {
    #[error("not a pairing link")]
    NotALink,
    #[error("pairing link from a newer version of the app")]
    Version,
    #[error("pairing link is missing {0}")]
    Missing(&'static str),
}

impl InviteLink {
    /// `mpsync://pair?v=1&c=CODE&k=KEY&a=ip:port,ip:port&n=NAME`
    pub fn to_uri(&self) -> String {
        let mut u = Url::parse(&format!("{URI_SCHEME}://pair")).expect("static url");
        let addrs: Vec<String> = self.addrs.iter().map(ToString::to_string).collect();
        u.query_pairs_mut()
            .append_pair("v", "1")
            .append_pair("c", &self.code)
            .append_pair("k", &b64(&self.public_key))
            .append_pair("a", &addrs.join(","))
            .append_pair("n", &self.name);
        u.to_string()
    }

    pub fn parse(s: &str) -> Result<Self, LinkError> {
        let u = Url::parse(s.trim()).map_err(|_| LinkError::NotALink)?;
        if u.scheme() != URI_SCHEME || u.host_str() != Some("pair") {
            return Err(LinkError::NotALink);
        }
        let get = |k: &str| {
            u.query_pairs()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.into_owned())
        };
        if get("v").as_deref() != Some("1") {
            return Err(LinkError::Version);
        }
        let code = get("c")
            .as_deref()
            .and_then(normalize_code)
            .ok_or(LinkError::Missing("code"))?;
        let public_key = get("k")
            .as_deref()
            .and_then(unb64)
            .filter(|k| k.len() == 32)
            .ok_or(LinkError::Missing("key"))?;
        let addrs: Vec<SocketAddr> = get("a")
            .unwrap_or_default()
            .split(',')
            .filter_map(|a| a.parse().ok())
            .collect();
        if addrs.is_empty() {
            return Err(LinkError::Missing("address"));
        }
        Ok(Self {
            code,
            public_key,
            addrs,
            name: get("n").unwrap_or_default(),
        })
    }
}

/// A QR code as a square of dark/light modules, for the UI to draw (plus
/// an SVG for convenience). No quiet zone: leave 4 modules of margin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    pub width: usize,
    /// Row-major, `true` is dark.
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn encode(text: &str) -> Self {
        let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M)
            .or_else(|_| qrcode::QrCode::new(text))
            .expect("invite link fits in a QR code");
        Self {
            width: code.width(),
            modules: code
                .to_colors()
                .into_iter()
                .map(|c| c == qrcode::Color::Dark)
                .collect(),
        }
    }

    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.width + x]
    }

    /// An SVG with a 4-module quiet zone, `size` pixels square.
    pub fn to_svg(&self, size: u32) -> String {
        let n = self.width + 8;
        let mut path = String::new();
        for y in 0..self.width {
            for x in 0..self.width {
                if self.is_dark(x, y) {
                    path.push_str(&format!("M{} {}h1v1h-1z", x + 4, y + 4));
                }
            }
        }
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 {n} {n}" shape-rendering="crispEdges"><rect width="{n}" height="{n}" fill="#fff"/><path d="{path}" fill="#000"/></svg>"##
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_valid_and_normalize() {
        for _ in 0..100 {
            let c = new_code();
            assert_eq!(c.len(), CODE_LEN);
            assert_eq!(normalize_code(&c).as_deref(), Some(c.as_str()));
            assert_eq!(
                normalize_code(&display_code(&c).to_lowercase()).as_deref(),
                Some(c.as_str())
            );
        }
        assert_eq!(normalize_code("abcd-efgh").as_deref(), Some("ABCDEFGH"));
        assert_eq!(normalize_code("o1il 2345").as_deref(), Some("01112345"));
        assert_eq!(normalize_code("ABCD-EFG"), None);
        assert_eq!(normalize_code("ABCD-EFGU"), None);
        assert_eq!(normalize_code("ABCD-EFGé"), None);
    }

    #[test]
    fn link_round_trips() {
        let link = InviteLink {
            code: "ABCD2345".into(),
            public_key: vec![7; 32],
            addrs: vec![
                "192.168.1.20:47821".parse().unwrap(),
                "[fe80::1]:47821".parse().unwrap(),
            ],
            name: "Living room TV & more".into(),
        };
        let uri = link.to_uri();
        assert!(uri.starts_with("mpsync://pair?v=1&"));
        assert_eq!(InviteLink::parse(&uri).unwrap(), link);
        assert_eq!(
            InviteLink::parse("https://example.com"),
            Err(LinkError::NotALink)
        );
        assert_eq!(
            InviteLink::parse(&uri.replace("v=1", "v=2")),
            Err(LinkError::Version)
        );
    }

    #[test]
    fn qr_encodes_link() {
        let link = InviteLink {
            code: new_code(),
            public_key: vec![1; 32],
            addrs: vec!["10.0.0.2:47821".parse().unwrap()],
            name: "TV".into(),
        };
        let qr = QrMatrix::encode(&link.to_uri());
        assert_eq!(qr.modules.len(), qr.width * qr.width);
        assert!(qr.width >= 21);
        // Finder pattern corner is dark.
        assert!(qr.is_dark(0, 0));
        assert!(qr.to_svg(256).starts_with("<svg"));
    }
}
