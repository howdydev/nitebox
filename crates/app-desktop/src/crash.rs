//! Crash reports, kept on this computer.
//!
//! A panic, and on Windows a native crash (in libmpv, a driver...), writes
//! a report to `<data dir>/crashes`: a text file, plus a minidump for
//! native crashes. The next start offers to report it. Nothing is sent
//! anywhere: "Report" opens a prefilled GitHub issue in the browser, which
//! the user reads and submits (or not) themselves.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Where new issues are filed (Report on GitHub).
pub const ISSUES_URL: &str = "https://github.com/howdydev/media-player-project/issues/new";

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// A saved report not looked at yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub path: PathBuf,
    pub text: String,
}

/// The crash report folder under the data folder.
pub fn dir_in(data_dir: &Path) -> PathBuf {
    data_dir.join("crashes")
}

/// Record panics and native crashes from now on. Call first thing.
pub fn install(dir: PathBuf) {
    let _ = DIR.set(dir);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".into());
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_default();
        let thread = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_owned();
        let backtrace = std::backtrace::Backtrace::force_capture();
        let mut text = header("panic");
        let _ = writeln!(text, "Thread: {thread}");
        let _ = writeln!(text, "Message: {message}");
        let _ = writeln!(text, "Location: {location}");
        let _ = writeln!(text, "\nBacktrace:\n{backtrace}");
        write_report(&text);
        previous(info);
    }));
    #[cfg(windows)]
    native::install();
}

/// The first lines of every report.
fn header(kind: &str) -> String {
    format!(
        "Ardeo {version} crash report ({kind})\nTime (unix): {time}\nOS: {os} {arch}\n",
        version = env!("CARGO_PKG_VERSION"),
        time = unix_now(),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
    )
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `crashes/crash-<time>-<pid>`, without an extension.
fn report_stem() -> Option<PathBuf> {
    let dir = DIR.get()?;
    let _ = std::fs::create_dir_all(dir);
    Some(dir.join(format!("crash-{}-{}", unix_now(), std::process::id())))
}

fn write_report(text: &str) -> Option<PathBuf> {
    let path = report_stem()?.with_extension("txt");
    std::fs::write(&path, text).ok()?;
    Some(path)
}

/// Reports not seen yet, newest first.
pub fn pending(dir: &Path) -> Vec<Report> {
    let mut out: Vec<Report> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.starts_with("crash-") && n.ends_with(".txt") && !n.ends_with(".seen.txt")
            })
        })
        .filter_map(|path| {
            let text = std::fs::read_to_string(&path).ok()?;
            Some(Report { path, text })
        })
        .collect();
    out.sort_by(|a, b| b.path.cmp(&a.path));
    out
}

/// How many reports are kept, seen or not.
pub fn count(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("crash-") && n.ends_with(".txt"))
        })
        .count()
}

/// Don't offer these reports again (they stay in the folder).
pub fn mark_seen(reports: &[Report]) {
    for r in reports {
        let seen = r.path.with_extension("seen.txt");
        if let Err(e) = std::fs::rename(&r.path, &seen) {
            tracing::warn!(path = %r.path.display(), "marking crash report seen: {e}");
        }
    }
}

/// A "new issue" link with the report filled in. The body is cut to keep
/// the URL short enough for browsers; the full report stays in the folder.
pub fn issue_url(report: &Report) -> String {
    const MAX_BODY: usize = 5000;
    let first = report.text.lines().next().unwrap_or("Crash report");
    let mut body = String::from(
        "**What were you doing when Ardeo closed?**\n\n\n**Crash report** (from the crashes folder):\n\n```\n",
    );
    let mut text = report.text.as_str();
    if text.len() > MAX_BODY {
        let mut cut = MAX_BODY;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text = &text[..cut];
    }
    body.push_str(text);
    if text.len() < report.text.len() {
        body.push_str("\n… (cut; attach the full file from the crashes folder)");
    }
    body.push_str("\n```\n");
    format!(
        "{ISSUES_URL}?title={}&labels=crash&body={}",
        encode(first),
        encode(&body)
    )
}

/// Percent-encode a query value.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Native crashes on Windows: an unhandled exception filter that writes a
/// minidump and a short text report, then lets Windows carry on as usual.
#[cfg(windows)]
mod native {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Diagnostics::Debug::{
        EXCEPTION_POINTERS, MINIDUMP_EXCEPTION_INFORMATION, MiniDumpWithIndirectlyReferencedMemory,
        MiniDumpWithThreadInfo, MiniDumpWithUnloadedModules, MiniDumpWriteDump,
        SetUnhandledExceptionFilter,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
    };

    /// Let the next handler (Windows Error Reporting) run too.
    const EXCEPTION_CONTINUE_SEARCH: i32 = 0;

    pub fn install() {
        // SAFETY: registers a plain function as the process-wide filter.
        unsafe {
            SetUnhandledExceptionFilter(Some(filter));
        }
    }

    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        static ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if ONCE.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let Some(stem) = super::report_stem() else {
            return EXCEPTION_CONTINUE_SEARCH;
        };
        // SAFETY: Windows passes valid exception pointers to the filter.
        let (code, address) = unsafe {
            match info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) {
                Some(r) => (r.ExceptionCode as u32, r.ExceptionAddress as usize),
                None => (0, 0),
            }
        };
        let dump = stem.with_extension("dmp");
        let mut dumped = false;
        if let Ok(file) = std::fs::File::create(&dump) {
            let exception = MINIDUMP_EXCEPTION_INFORMATION {
                ThreadId: unsafe { GetCurrentThreadId() },
                ExceptionPointers: info as *mut EXCEPTION_POINTERS,
                ClientPointers: 0,
            };
            // SAFETY: the file handle is open for writing for the call.
            dumped = unsafe {
                MiniDumpWriteDump(
                    GetCurrentProcess(),
                    GetCurrentProcessId(),
                    file.as_raw_handle() as _,
                    MiniDumpWithThreadInfo
                        | MiniDumpWithUnloadedModules
                        | MiniDumpWithIndirectlyReferencedMemory,
                    &exception,
                    std::ptr::null(),
                    std::ptr::null(),
                ) != 0
            };
        }
        let mut text = super::header("native crash");
        text.push_str(&format!(
            "Exception: 0x{code:08X} at 0x{address:X}\nMinidump: {}\n",
            if dumped {
                dump.display().to_string()
            } else {
                "(could not be written)".into()
            }
        ));
        let _ = std::fs::write(stem.with_extension("txt"), text);
        EXCEPTION_CONTINUE_SEARCH
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_url_is_encoded_and_cut() {
        let r = Report {
            path: PathBuf::from("crash-1-2.txt"),
            text: format!("Ardeo 0.1.0 crash report (panic)\n{}", "é".repeat(4000)),
        };
        let url = issue_url(&r);
        assert!(url.starts_with(ISSUES_URL));
        assert!(!url.contains(' '));
        assert!(url.contains("title=Ardeo%200.1.0"));
    }

    #[test]
    fn pending_skips_seen_reports() {
        let dir = std::env::temp_dir().join(format!("ardeo-crash-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("crash-1-1.txt"), "a").unwrap();
        std::fs::write(dir.join("crash-2-1.seen.txt"), "b").unwrap();
        let p = pending(&dir);
        assert_eq!(p.len(), 1);
        mark_seen(&p);
        assert!(pending(&dir).is_empty());
        assert_eq!(count(&dir), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
