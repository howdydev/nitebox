//! Opt-in crash reports to Sentry.
//!
//! Off unless the user turns on Settings > About > Send crash reports, and
//! only in builds made with a Sentry key (`NITEBOX_SENTRY_DSN` at build
//! time). Crashes are still saved locally first (crash.rs); on the next
//! start, reports written after sending was turned on are uploaded once.
//!
//! What is sent: the app version, OS and CPU type, the panic message and
//! code locations (or, for a native crash on Windows, a small minidump with
//! thread stacks and the module list). Personal data is scrubbed: user
//! folder names, email addresses, URL query strings and anything that looks
//! like a key or token. No user id, device name or app log is sent.

use std::path::{Path, PathBuf};

/// The Sentry DSN this build sends to, if any.
const DSN: Option<&str> = match option_env!("NITEBOX_SENTRY_DSN") {
    Some(d) if !d.is_empty() => Some(d),
    _ => None,
};

/// At most this many reports are sent per start.
const MAX_PER_START: usize = 5;

/// Whether this build can send to Sentry at all.
pub fn configured() -> bool {
    DSN.and_then(Dsn::parse).is_some()
}

/// The small, stack-only minidump kept for Sentry next to a native crash
/// report: `crash-<time>-<pid>.sentry.dmp`.
pub fn dump_path(stem: &Path) -> PathBuf {
    stem.with_extension("sentry.dmp")
}

/// On start: send new reports when the user opted in; otherwise drop the
/// Sentry minidumps (the full local ones stay). Runs in the background.
pub fn on_start(dir: PathBuf, enabled: bool, since: u64) {
    if !configured() {
        return;
    }
    std::thread::Builder::new()
        .name("sentry".into())
        .spawn(move || {
            if enabled {
                upload_new(&dir, since);
            } else {
                remove_dumps(&dir);
            }
        })
        .map(drop)
        .unwrap_or_else(|e| tracing::warn!("Sentry thread: {e}"));
}

/// A parsed DSN: `https://<key>@<host>/<project>`.
struct Dsn {
    key: String,
    envelope_url: String,
}

impl Dsn {
    fn parse(dsn: &str) -> Option<Self> {
        let (scheme, rest) = dsn.trim().split_once("://")?;
        let (auth, host_path) = rest.rsplit_once('@')?;
        let key = auth.split(':').next()?.to_owned();
        let (host, path) = host_path.split_once('/')?;
        let path = path.trim_end_matches('/');
        let (prefix, project) = match path.rsplit_once('/') {
            Some((p, id)) => (format!("{p}/"), id),
            None => (String::new(), path),
        };
        if key.is_empty() || host.is_empty() || project.is_empty() {
            return None;
        }
        Some(Self {
            key,
            envelope_url: format!("{scheme}://{host}/{prefix}api/{project}/envelope/"),
        })
    }
}

/// `crash-<time>-<pid>[.seen].txt` -> (`<time>-<pid>`, time).
fn report_id(path: &Path) -> Option<(String, u64)> {
    let name = path.file_name()?.to_str()?;
    let rest = name.strip_prefix("crash-")?;
    let mut parts = rest.splitn(3, ['-', '.']);
    let time = parts.next()?;
    let pid = parts.next()?;
    let t = time.parse::<u64>().ok()?;
    Some((format!("{time}-{pid}"), t))
}

fn upload_new(dir: &Path, since: u64) {
    let Some(dsn) = DSN.and_then(Dsn::parse) else {
        return;
    };
    let mut todo: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .filter_map(|p| {
            let (id, time) = report_id(&p)?;
            (time >= since && !dir.join(format!("sentry-{id}")).exists()).then_some((id, p))
        })
        .collect();
    todo.sort();
    todo.dedup_by(|a, b| a.0 == b.0);
    if todo.is_empty() {
        return;
    }
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let Ok(http) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
    else {
        return;
    };
    for (id, path) in todo.into_iter().rev().take(MAX_PER_START) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let dump_file = dump_path(&dir.join(format!("crash-{id}")));
        let dump = std::fs::read(&dump_file).ok();
        let envelope = build_envelope(&text, dump.as_deref());
        let sent = rt.block_on(async {
            http.post(&dsn.envelope_url)
                .header(
                    "X-Sentry-Auth",
                    format!(
                        "Sentry sentry_version=7, sentry_client=nitebox/{}, sentry_key={}",
                        env!("CARGO_PKG_VERSION"),
                        dsn.key
                    ),
                )
                .header("Content-Type", "application/x-sentry-envelope")
                .body(envelope)
                .send()
                .await
        });
        match sent {
            Ok(r) if r.status().is_success() => {
                let _ = std::fs::write(dir.join(format!("sentry-{id}")), "");
                let _ = std::fs::remove_file(&dump_file);
                tracing::info!("crash report {id} sent to Sentry");
            }
            // Too many / rejected: don't retry this one forever.
            Ok(r) if r.status().is_client_error() => {
                let _ = std::fs::write(dir.join(format!("sentry-{id}")), "");
                tracing::warn!("Sentry refused crash report {id}: {}", r.status());
            }
            Ok(r) => tracing::warn!("Sentry: {}", r.status()),
            // Offline: try again next start.
            Err(e) => {
                tracing::warn!("Sentry: {e}");
                break;
            }
        }
    }
}

fn remove_dumps(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name()
            .to_str()
            .is_some_and(|n| n.ends_with(".sentry.dmp"))
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// One Sentry envelope: the event, and the minidump if there is one.
fn build_envelope(report: &str, dump: Option<&[u8]>) -> Vec<u8> {
    let event_id = event_id();
    let event = build_event(report, &event_id, dump.is_some());
    let event = serde_json::to_vec(&event).unwrap_or_default();
    let mut out = Vec::with_capacity(event.len() + dump.map_or(0, <[u8]>::len) + 256);
    out.extend_from_slice(
        serde_json::json!({ "event_id": event_id })
            .to_string()
            .as_bytes(),
    );
    out.push(b'\n');
    out.extend_from_slice(
        serde_json::json!({ "type": "event", "length": event.len() })
            .to_string()
            .as_bytes(),
    );
    out.push(b'\n');
    out.extend_from_slice(&event);
    out.push(b'\n');
    if let Some(dump) = dump {
        out.extend_from_slice(
            serde_json::json!({
                "type": "attachment",
                "length": dump.len(),
                "filename": "crash.dmp",
                "attachment_type": "event.minidump",
            })
            .to_string()
            .as_bytes(),
        );
        out.push(b'\n');
        out.extend_from_slice(dump);
        out.push(b'\n');
    }
    out
}

fn event_id() -> String {
    use std::hash::{BuildHasher, RandomState};
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let a = RandomState::new().hash_one((nanos, std::process::id()));
    let b = RandomState::new().hash_one((a, nanos));
    format!("{a:016x}{b:016x}")
}

/// The value after `key` on a report line (`Message: ...`).
fn field<'a>(report: &'a str, key: &str) -> Option<&'a str> {
    report
        .lines()
        .find_map(|l| l.strip_prefix(key))
        .map(str::trim)
}

/// Turn a saved report (see crash.rs) into a Sentry event.
fn build_event(report: &str, event_id: &str, has_dump: bool) -> serde_json::Value {
    let first = report.lines().next().unwrap_or_default();
    let kind = first
        .rsplit_once('(')
        .map(|(_, k)| k.trim_end_matches(')'))
        .unwrap_or("crash");
    let time = field(report, "Time (unix):")
        .and_then(|t| t.parse::<u64>().ok())
        .unwrap_or(0);
    let mut event = serde_json::json!({
        "event_id": event_id,
        "timestamp": time,
        "platform": "native",
        "level": "fatal",
        "release": concat!("nitebox@", env!("CARGO_PKG_VERSION")),
        "environment": "production",
        "tags": { "kind": kind, "os": std::env::consts::OS, "arch": std::env::consts::ARCH },
        "contexts": {
            "os": { "name": std::env::consts::OS },
            "device": { "arch": std::env::consts::ARCH },
        },
    });
    if kind == "panic" {
        let message = scrub(field(report, "Message:").unwrap_or("panic"));
        let location = scrub(field(report, "Location:").unwrap_or_default());
        let thread = field(report, "Thread:").unwrap_or_default();
        let backtrace = report.split_once("Backtrace:").map_or("", |(_, b)| b);
        let mut frames = parse_backtrace(backtrace);
        if frames.is_empty() && !location.is_empty() {
            frames.push(location_frame(&location));
        }
        event["exception"] = serde_json::json!({ "values": [{
            "type": "panic",
            "value": message,
            "mechanism": { "type": "panic", "handled": false },
            "stacktrace": { "frames": frames },
        }]});
        event["extra"] = serde_json::json!({ "location": location, "thread": thread });
    } else if has_dump {
        // Sentry reads the exception and stacks from the minidump.
        if let Some(code) = field(report, "Exception:") {
            event["extra"] = serde_json::json!({
                "exception": code.split(" at ").next().unwrap_or(code)
            });
        }
    } else {
        // Android: the crash buffer from the system log, without the app
        // log that follows it (it can name what was playing).
        let body = report
            .split_once("Native crash (from Android's crash log):")
            .map_or(report, |(_, b)| b);
        let body = body.split("\n\nApp log before it:").next().unwrap_or(body);
        let mut crash = scrub(body.trim());
        if crash.len() > 8000 {
            let mut cut = 8000;
            while !crash.is_char_boundary(cut) {
                cut -= 1;
            }
            crash.truncate(cut);
        }
        let signal = crash
            .lines()
            .find(|l| l.contains("signal") || l.contains("Fatal"))
            .map(|l| l.trim().to_owned())
            .unwrap_or_else(|| "native crash".into());
        event["exception"] = serde_json::json!({ "values": [{
            "type": "NativeCrash",
            "value": signal,
            "mechanism": { "type": "signalhandler", "handled": false },
        }]});
        event["extra"] = serde_json::json!({ "crash_log": crash });
    }
    event
}

/// `path:line:col` -> a frame.
fn location_frame(loc: &str) -> serde_json::Value {
    let mut parts = loc.rsplitn(3, ':');
    let col = parts.next().and_then(|c| c.parse::<u32>().ok());
    let line = parts.next().and_then(|l| l.parse::<u32>().ok());
    match (parts.next(), line) {
        (Some(file), Some(line)) => serde_json::json!({
            "filename": file, "lineno": line, "colno": col, "in_app": true,
        }),
        _ => serde_json::json!({ "filename": loc, "in_app": true }),
    }
}

/// Rust's backtrace text into Sentry frames, oldest call first.
fn parse_backtrace(text: &str) -> Vec<serde_json::Value> {
    let mut frames: Vec<serde_json::Value> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(at) = t.strip_prefix("at ") {
            if let Some(last) = frames.last_mut() {
                let loc = location_frame(&scrub(at));
                for k in ["filename", "lineno", "colno"] {
                    if let Some(v) = loc.get(k) {
                        last[k] = v.clone();
                    }
                }
            }
            continue;
        }
        let Some((num, func)) = t.split_once(": ") else {
            continue;
        };
        if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let func = scrub(func);
        let in_app = ["app_desktop::", "nitebox::", "mediaplayer::", "mp_"]
            .iter()
            .any(|p| func.starts_with(p));
        frames.push(serde_json::json!({ "function": func, "in_app": in_app }));
    }
    frames.reverse();
    frames
}

/// Remove personal data from report text: user folder names, emails,
/// URL query strings, and long key- or token-like strings.
pub fn scrub(text: &str) -> String {
    let mut s = text.to_owned();
    // User folders: C:\Users\<name>\, /home/<name>/, /Users/<name>/.
    for marker in ["\\Users\\", "\\users\\", "/home/", "/Users/"] {
        let sep = if marker.starts_with('\\') { '\\' } else { '/' };
        let mut from = 0;
        while let Some(i) = s[from..].find(marker) {
            let start = from + i + marker.len();
            let end = s[start..]
                .find([sep, '\n', '"', '\''])
                .map_or(s.len(), |e| start + e);
            if end > start {
                s.replace_range(start..end, "~");
                from = start + 1;
            } else {
                from = start;
            }
            if from >= s.len() {
                break;
            }
        }
    }
    // Word by word: URLs lose their query, emails and tokens are replaced.
    let mut out = String::with_capacity(s.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if !word.is_empty() {
            out.push_str(&scrub_word(word));
            word.clear();
        }
    };
    for c in s.chars() {
        if c.is_whitespace() || matches!(c, '"' | '\'' | '(' | ')' | '<' | '>' | ',' | '[' | ']') {
            flush(&mut word, &mut out);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

fn scrub_word(word: &str) -> String {
    let lower = word.to_ascii_lowercase();
    if lower.contains("://") {
        let base = word.split(['?', '#']).next().unwrap_or(word);
        // userinfo (user:pass@host) goes too.
        let base = match base.split_once("://") {
            Some((scheme, rest)) => match rest.split_once('/') {
                Some((host, path)) => {
                    let host = host.rsplit('@').next().unwrap_or(host);
                    format!("{scheme}://{host}/{}", scrub_tokens(path))
                }
                None => format!("{scheme}://{}", rest.rsplit('@').next().unwrap_or(rest)),
            },
            None => base.to_owned(),
        };
        return if word.contains('?') {
            format!("{base}?…")
        } else {
            base
        };
    }
    if let Some((user, domain)) = word.split_once('@')
        && !user.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
    {
        return "[email]".into();
    }
    scrub_tokens(word)
}

/// Runs of 32+ letters/digits that mix both look like keys or tokens.
fn scrub_tokens(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        let digits = run.bytes().any(|b| b.is_ascii_digit());
        let letters = run.bytes().any(|b| b.is_ascii_alphabetic());
        if run.len() >= 32 && digits && letters {
            out.push_str("[redacted]");
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in word.chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dsn_parses() {
        let d = Dsn::parse("https://abc123@o1.ingest.us.sentry.io/456").unwrap();
        assert_eq!(d.key, "abc123");
        assert_eq!(
            d.envelope_url,
            "https://o1.ingest.us.sentry.io/api/456/envelope/"
        );
        assert!(Dsn::parse("not a dsn").is_none());
    }

    #[test]
    fn scrubs_personal_data() {
        let s = scrub(
            r"at C:\Users\Liam Smith\AppData\x.rs:1 mail me@example.com https://api.x.com/v1/play?token=abc key 0123456789abcdef0123456789abcdef99",
        );
        assert!(!s.contains("Liam") && !s.contains("Smith"), "{s}");
        assert!(!s.contains("me@example.com"), "{s}");
        assert!(!s.contains("token=abc"), "{s}");
        assert!(s.contains("https://api.x.com/v1/play?…"), "{s}");
        assert!(s.contains("[redacted]"), "{s}");
        assert!(scrub("/home/bob/x.rs").contains("/home/~/x.rs"));
    }

    #[test]
    fn panic_event_has_frames() {
        let report = "Nitebox 0.3.0 crash report (panic)\nTime (unix): 5\nOS: windows x86_64\nThread: main\nMessage: boom\nLocation: src/main.rs:1:2\n\nBacktrace:\n   0: std::panicking::begin_panic\n             at /rustc/x/panicking.rs:10:5\n   1: app_desktop::main\n             at C:\\Users\\bob\\src\\main.rs:1:2\n";
        let e = build_event(report, "id", false);
        let frames = e["exception"]["values"][0]["stacktrace"]["frames"]
            .as_array()
            .unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0]["function"], "app_desktop::main");
        assert_eq!(frames[0]["in_app"], true);
        assert!(!frames[0]["filename"].as_str().unwrap().contains("bob"));
        assert_eq!(report_id(Path::new("crash-12-34.seen.txt")).unwrap().1, 12);
    }
}
