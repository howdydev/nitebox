//! Frame grabbing with a second, headless libmpv.
//!
//! The instance never plays: it opens the stream paused, seeks to a
//! keyframe and draws that one frame into a small memory buffer through the
//! libmpv software render API (`MPV_RENDER_API_TYPE_SW`). It is tuned to
//! touch as little of the stream as possible so it does not compete with
//! the main player: no audio or subtitles, no read-ahead cache,
//! keyframe-only seeks (one HTTP range request each on network streams),
//! and cheap decoding.

use libmpv2::Mpv;
use libmpv2::events::Event;
use libmpv2_sys as sys;
use std::ffi::{CString, c_int, c_void};
use std::ptr;
use std::time::{Duration, Instant};

const LOAD_TIMEOUT: Duration = Duration::from_secs(25);
const SEEK_TIMEOUT: Duration = Duration::from_secs(12);
const FRAME_TIMEOUT: Duration = Duration::from_millis(600);

#[derive(Debug)]
pub enum GrabError {
    /// A new request superseded this one.
    Aborted,
    /// The stream has no video track.
    NoVideo,
    Failed(String),
}

impl From<libmpv2::Error> for GrabError {
    fn from(e: libmpv2::Error) -> Self {
        GrabError::Failed(e.to_string())
    }
}

/// What the grabber learnt when it opened a stream.
#[derive(Debug, Clone, Copy)]
pub struct StreamInfo {
    pub duration: f64,
    /// Display width / height.
    pub aspect: f64,
}

pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// RGBA, alpha 255.
    pub rgba: Vec<u8>,
}

pub struct Grabber {
    // Field order matters for Drop: the render context is freed in
    // `Drop::drop` before `mpv` is destroyed.
    render: *mut sys::mpv_render_context,
    mpv: Mpv,
    info: Option<StreamInfo>,
}

impl Grabber {
    pub fn new() -> Result<Self, GrabError> {
        let mpv = Mpv::with_initializer(|init| {
            for (k, v) in [
                ("vo", "libmpv"),
                ("ao", "null"),
                ("audio", "no"),
                ("sid", "no"),
                ("pause", "yes"),
                ("keep-open", "always"),
                ("idle", "yes"),
                ("terminal", "no"),
                ("msg-level", "all=error"),
                ("load-scripts", "no"),
                ("ytdl", "no"),
                ("osc", "no"),
                ("input-default-bindings", "no"),
                ("sub-auto", "no"),
                ("audio-file-auto", "no"),
                ("cover-art-auto", "no"),
                // Read as little as possible: no cache, no read-ahead.
                ("cache", "no"),
                ("demuxer-readahead-secs", "0"),
                ("demuxer-max-bytes", "2MiB"),
                ("demuxer-max-back-bytes", "0"),
                ("network-timeout", "15"),
                // Keyframe seeks only, decoded cheaply in software.
                ("hr-seek", "no"),
                ("hwdec", "no"),
                ("vd-lavc-threads", "2"),
                ("vd-lavc-fast", "yes"),
                ("vd-lavc-skiploopfilter", "all"),
                ("sws-scaler", "fast-bilinear"),
                ("video-sync", "audio"),
                ("framedrop", "no"),
            ] {
                init.set_option(k, v)?;
            }
            Ok(())
        })?;

        // A software render context: frames are drawn into our own buffer.
        let mut params = [
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_API_TYPE,
                data: sys::MPV_RENDER_API_TYPE_SW.as_ptr() as *mut c_void,
            },
            sys::mpv_render_param {
                type_: 0,
                data: ptr::null_mut(),
            },
        ];
        let mut render: *mut sys::mpv_render_context = ptr::null_mut();
        // SAFETY: valid handle, params terminated by type 0.
        let err = unsafe {
            sys::mpv_render_context_create(&mut render, mpv.ctx.as_ptr(), params.as_mut_ptr())
        };
        if err < 0 || render.is_null() {
            return Err(GrabError::Failed(format!("sw render context: {err}")));
        }
        Ok(Self {
            render,
            mpv,
            info: None,
        })
    }

    /// Open `url` (paused). `headers` are extra HTTP header lines
    /// ("Name: value") the main player also sends.
    pub fn open(
        &mut self,
        url: &str,
        headers: &[String],
        abort: &dyn Fn() -> bool,
    ) -> Result<StreamInfo, GrabError> {
        self.info = None;
        self.mpv
            .set_property("http-header-fields", headers.join(","))?;
        self.mpv.command("loadfile", &[url, "replace"])?;
        let deadline = Instant::now() + LOAD_TIMEOUT;
        // FileLoaded, then the first frame (PlaybackRestart): only then
        // are the display size and duration known.
        self.wait(deadline, abort, |ev| match ev {
            Event::PlaybackRestart => Some(Ok(())),
            Event::EndFile(_) => Some(Err(GrabError::Failed("could not open".into()))),
            _ => None,
        })?;
        let has_video = self
            .mpv
            .get_property::<String>("vid")
            .is_ok_and(|v| v != "no" && v != "auto");
        // Cover art (an "album_art" still) is not worth previewing.
        let still = self
            .mpv
            .get_property::<String>("current-tracks/video/albumart")
            .is_ok_and(|v| v == "yes");
        if !has_video || still {
            return Err(GrabError::NoVideo);
        }
        let duration = self.mpv.get_property::<f64>("duration").unwrap_or(0.0);
        // Display size is known once the first frame is decoded; the
        // container's size (plus sample aspect) is a good first guess.
        let aspect = self.display_aspect().unwrap_or(16.0 / 9.0).clamp(0.5, 4.0);
        let info = StreamInfo { duration, aspect };
        self.info = Some(info);
        Ok(info)
    }

    fn display_aspect(&self) -> Option<f64> {
        let w = self.mpv.get_property::<i64>("dwidth").ok()?;
        let h = self.mpv.get_property::<i64>("dheight").ok()?;
        (w > 0 && h > 0).then(|| w as f64 / h as f64)
    }

    /// Grab the keyframe at or before `t` seconds, `width` pixels wide.
    pub fn grab(
        &mut self,
        t: f64,
        width: u32,
        abort: &dyn Fn() -> bool,
    ) -> Result<Frame, GrabError> {
        let Some(info) = self.info else {
            return Err(GrabError::Failed("nothing open".into()));
        };
        // Old events (e.g. the restart after the load or a previous seek)
        // must not be mistaken for this seek's restart.
        self.drain();
        self.mpv
            .command("seek", &[&format!("{t:.3}"), "absolute+keyframes"])?;
        let deadline = Instant::now() + SEEK_TIMEOUT;
        let mut seeking = false;
        self.wait(deadline, abort, |ev| match ev {
            Event::Seek => {
                seeking = true;
                None
            }
            Event::PlaybackRestart if seeking => Some(Ok(())),
            Event::EndFile(_) => Some(Err(GrabError::Failed("stream ended".into()))),
            _ => None,
        })?;

        // Wait for the seeked frame to reach the render context.
        let until = Instant::now() + FRAME_TIMEOUT;
        loop {
            // SAFETY: valid render context, used only on this thread.
            let flags = unsafe { sys::mpv_render_context_update(self.render) };
            if flags & u64::from(sys::mpv_render_update_flag_MPV_RENDER_UPDATE_FRAME) != 0
                || Instant::now() >= until
            {
                break;
            }
            if abort() {
                return Err(GrabError::Aborted);
            }
            std::thread::sleep(Duration::from_millis(4));
        }

        let aspect = self.display_aspect().unwrap_or(info.aspect).clamp(0.5, 4.0);
        let w = width.max(16) & !1;
        let h = ((f64::from(w) / aspect).round() as u32).max(8) & !1;
        // Stride: 64-byte aligned rows for mpv's fast path.
        let stride = (w as usize * 4).next_multiple_of(64);
        // Over-allocate so the start can be aligned to 64 bytes as well.
        let mut buf = vec![0u8; stride * h as usize + 64];
        let offset = buf.as_ptr().align_offset(64);
        let mut size: [c_int; 2] = [w as c_int, h as c_int];
        let format = CString::new("rgb0").expect("static");
        let mut stride_arg: usize = stride;
        let mut params = [
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_SIZE,
                data: size.as_mut_ptr() as *mut c_void,
            },
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_FORMAT,
                data: format.as_ptr() as *mut c_void,
            },
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_STRIDE,
                data: &mut stride_arg as *mut usize as *mut c_void,
            },
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_POINTER,
                // SAFETY: offset < 64 and the buffer has 64 spare bytes.
                data: unsafe { buf.as_mut_ptr().add(offset) } as *mut c_void,
            },
            sys::mpv_render_param {
                type_: 0,
                data: ptr::null_mut(),
            },
        ];
        // SAFETY: all params point at live locals of the right types; the
        // target buffer holds `stride * h` bytes past the aligned start.
        let err = unsafe { sys::mpv_render_context_render(self.render, params.as_mut_ptr()) };
        if err < 0 {
            return Err(GrabError::Failed(format!("render: {err}")));
        }

        // rgb0 rows -> tightly packed RGBA.
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for row in 0..h as usize {
            let start = offset + row * stride;
            for px in buf[start..start + w as usize * 4].as_chunks::<4>().0 {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        Ok(Frame {
            width: w,
            height: h,
            rgba,
        })
    }

    /// Unload the stream (closes its HTTP connection).
    pub fn close(&mut self) {
        self.info = None;
        let _ = self.mpv.command("stop", &[]);
    }

    /// Drop queued events.
    fn drain(&self) {
        while self.mpv.wait_event(0.0).is_some() {}
    }

    /// Pump mpv events until `pick` returns a result, the deadline passes
    /// or `abort` says the request is stale.
    fn wait(
        &self,
        deadline: Instant,
        abort: &dyn Fn() -> bool,
        mut pick: impl FnMut(&Event<'_>) -> Option<Result<(), GrabError>>,
    ) -> Result<(), GrabError> {
        loop {
            if abort() {
                return Err(GrabError::Aborted);
            }
            if Instant::now() >= deadline {
                return Err(GrabError::Failed("timed out".into()));
            }
            match self.mpv.wait_event(0.05) {
                Some(Ok(ev)) => {
                    if let Some(r) = pick(&ev) {
                        return r;
                    }
                }
                // END_FILE with an error (e.g. 404, unsupported format).
                Some(Err(e)) => return Err(GrabError::Failed(e.to_string())),
                None => {}
            }
        }
    }
}

impl Drop for Grabber {
    fn drop(&mut self) {
        // SAFETY: the render context must go before the mpv core (which is
        // destroyed when `self.mpv` drops right after this).
        unsafe { sys::mpv_render_context_free(self.render) };
    }
}
