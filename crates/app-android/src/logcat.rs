//! Send stdout and stderr to logcat, so `tracing`'s console output, panics
//! and libmpv's messages show up in `adb logcat -s mediaplayer`.

use std::ffi::{CString, c_char, c_int};
use std::io::{BufRead, BufReader};
use std::os::fd::FromRawFd;

const ANDROID_LOG_INFO: c_int = 4;

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

unsafe extern "C" {
    fn pipe(fds: *mut c_int) -> c_int;
    fn dup2(old: c_int, new: c_int) -> c_int;
}

pub fn redirect_stdio(tag: &'static str) {
    let mut fds = [0 as c_int; 2];
    // SAFETY: plain POSIX calls on fds we own.
    unsafe {
        if pipe(fds.as_mut_ptr()) != 0 {
            return;
        }
        dup2(fds[1], 1);
        dup2(fds[1], 2);
    }
    let read = unsafe { std::fs::File::from_raw_fd(fds[0]) };
    let tag = CString::new(tag).unwrap_or_default();
    let _ = std::thread::Builder::new()
        .name("logcat".into())
        .spawn(move || {
            for line in BufReader::new(read).lines().map_while(Result::ok) {
                let Ok(text) = CString::new(line) else {
                    continue;
                };
                // SAFETY: both are valid NUL-terminated strings.
                unsafe { __android_log_write(ANDROID_LOG_INFO, tag.as_ptr(), text.as_ptr()) };
            }
        });
}
