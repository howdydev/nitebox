//! HTTP `Range` header handling (single byte ranges, RFC 9110 §14).

/// What part of a resource to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteRange {
    /// No (usable) range: send everything with 200.
    Full,
    /// Send `start..=end` with 206.
    Partial { start: u64, end: u64 },
    /// The range starts past the end: answer 416.
    Unsatisfiable,
}

impl ByteRange {
    /// Parse a `Range` header for a resource of `len` bytes. Malformed or
    /// unsupported headers are ignored, as the RFC allows. With several
    /// ranges only the first is served, which is what players ask for.
    pub fn parse(header: Option<&str>, len: u64) -> Self {
        let Some(spec) = header.and_then(|h| h.trim().strip_prefix("bytes=")) else {
            return ByteRange::Full;
        };
        let first = spec.split(',').next().unwrap_or("").trim();
        let Some((a, b)) = first.split_once('-') else {
            return ByteRange::Full;
        };
        let (a, b) = (a.trim(), b.trim());
        match (a.is_empty(), b.is_empty()) {
            // bytes=-N : the last N bytes
            (true, false) => match b.parse::<u64>() {
                Ok(0) => ByteRange::Unsatisfiable,
                Ok(_) if len == 0 => ByteRange::Unsatisfiable,
                Ok(n) => ByteRange::Partial {
                    start: len.saturating_sub(n),
                    end: len - 1,
                },
                Err(_) => ByteRange::Full,
            },
            // bytes=S- or bytes=S-E
            (false, _) => {
                let Ok(start) = a.parse::<u64>() else {
                    return ByteRange::Full;
                };
                let end = if b.is_empty() {
                    u64::MAX
                } else {
                    match b.parse::<u64>() {
                        Ok(e) if e >= start => e,
                        _ => return ByteRange::Full,
                    }
                };
                if start >= len {
                    ByteRange::Unsatisfiable
                } else {
                    ByteRange::Partial {
                        start,
                        end: end.min(len - 1),
                    }
                }
            }
            (true, true) => ByteRange::Full,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ByteRange::{self, *};

    #[test]
    fn parses_ranges() {
        assert_eq!(ByteRange::parse(None, 100), Full);
        assert_eq!(
            ByteRange::parse(Some("bytes=0-"), 100),
            Partial { start: 0, end: 99 }
        );
        assert_eq!(
            ByteRange::parse(Some("bytes=10-19"), 100),
            Partial { start: 10, end: 19 }
        );
        assert_eq!(
            ByteRange::parse(Some("bytes=90-500"), 100),
            Partial { start: 90, end: 99 }
        );
        assert_eq!(
            ByteRange::parse(Some("bytes=-10"), 100),
            Partial { start: 90, end: 99 }
        );
        assert_eq!(
            ByteRange::parse(Some("bytes=-500"), 100),
            Partial { start: 0, end: 99 }
        );
        assert_eq!(
            ByteRange::parse(Some("bytes=5-6, 20-30"), 100),
            Partial { start: 5, end: 6 }
        );
    }

    #[test]
    fn unsatisfiable_and_garbage() {
        assert_eq!(ByteRange::parse(Some("bytes=100-"), 100), Unsatisfiable);
        assert_eq!(ByteRange::parse(Some("bytes=-0"), 100), Unsatisfiable);
        assert_eq!(ByteRange::parse(Some("bytes=0-"), 0), Unsatisfiable);
        assert_eq!(ByteRange::parse(Some("bytes=20-10"), 100), Full);
        assert_eq!(ByteRange::parse(Some("items=0-1"), 100), Full);
        assert_eq!(ByteRange::parse(Some("bytes=x-"), 100), Full);
        assert_eq!(ByteRange::parse(Some("bytes=-"), 100), Full);
    }
}
