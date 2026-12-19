//! Public player API on top of libmpv.
//!
//! [`Player`] is the thread-safe control handle (load, pause, seek...).
//! [`GlRenderer`] draws video frames into the caller's OpenGL context through
//! the libmpv render API, so the UI toolkit stays in charge of the window.

use libmpv2::Mpv;
use libmpv2_sys as sys;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum PlayerError {
    #[error("libmpv: {0}")]
    Mpv(#[from] libmpv2::Error),
    #[error("libmpv render API error {0}")]
    Render(c_int),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, PlayerError>;

/// Playback state as seen by the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackState {
    #[default]
    Idle,
    Playing,
    Paused,
}

/// Per-file options for [`Player::load_with`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadOptions {
    /// mpv `start`: `"754.2"` seconds, `"42%"`; `None` from the beginning.
    pub start: Option<String>,
    /// mpv `http-header-fields` value ("" for none).
    pub http_headers: String,
    /// A separate audio file or URL to play with the video (YouTube
    /// trailers that come as video-only and audio-only files).
    pub audio_file: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
}

/// One entry of mpv's `track-list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackInfo {
    pub id: i64,
    pub kind: TrackKind,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub channels: Option<i64>,
    pub selected: bool,
    pub external: bool,
    pub default: bool,
    pub forced: bool,
}

/// Thread-safe control handle. Cheap to clone.
#[derive(Clone)]
pub struct Player {
    mpv: Arc<Mpv>,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player").finish_non_exhaustive()
    }
}

impl Player {
    /// Create a libmpv instance that renders through the render API only.
    pub fn new() -> Result<Self> {
        let mpv = Mpv::with_initializer(|init| {
            init.set_option("vo", "libmpv")?;
            init.set_option("hwdec", "auto-safe")?;
            init.set_option("keep-open", "yes")?;
            init.set_option("terminal", "yes")?;
            init.set_option("msg-level", "all=warn")?;
            // No yt-dlp on Android: its fallback only hides the real error.
            #[cfg(target_os = "android")]
            init.set_option("ytdl", "no")?;
            // TV chips are weak at 4K: cheap scalers, no HDR peak detection,
            // hardware decoding. mediacodec-copy like mpv-android's default:
            // the zero-copy "mediacodec" (AImageReader) showed green bars on
            // the right and bottom on the Google TV Streamer (decoder padding
            // not cropped). Speed comes from the native video layer instead.
            #[cfg(target_os = "android")]
            {
                init.set_option("profile", "fast")?;
                init.set_option("hwdec", "mediacodec-copy")?;
                init.set_option("hdr-compute-peak", "no")?;
                init.set_option("vd-lavc-dr", "yes")?;
                // For the native video layer (app-android), where mpv draws
                // into a SurfaceView with vo=gpu instead of the render API.
                init.set_option("gpu-context", "android")?;
                init.set_option("opengl-es", "yes")?;
            }
            Ok(())
        })?;
        Ok(Self { mpv: Arc::new(mpv) })
    }

    pub fn load(&self, url: &str) -> Result<()> {
        tracing::info!(url, "loadfile");
        Ok(self.mpv.command("loadfile", &[url, "replace"])?)
    }

    pub fn set_paused(&self, paused: bool) -> Result<()> {
        Ok(self.mpv.set_property("pause", paused)?)
    }

    pub fn is_paused(&self) -> bool {
        self.mpv.get_property::<bool>("pause").unwrap_or(false)
    }

    /// Toggle pause; returns the new paused state.
    pub fn toggle_pause(&self) -> Result<bool> {
        let paused = !self.is_paused();
        self.set_paused(paused)?;
        Ok(paused)
    }

    pub fn state(&self) -> PlaybackState {
        let idle = self.mpv.get_property::<bool>("idle-active").unwrap_or(true);
        match (idle, self.is_paused()) {
            (true, _) => PlaybackState::Idle,
            (false, true) => PlaybackState::Paused,
            (false, false) => PlaybackState::Playing,
        }
    }

    pub fn seek_relative(&self, seconds: f64) -> Result<()> {
        Ok(self
            .mpv
            .command("seek", &[&seconds.to_string(), "relative"])?)
    }

    pub fn seek_absolute(&self, seconds: f64) -> Result<()> {
        Ok(self
            .mpv
            .command("seek", &[&seconds.to_string(), "absolute"])?)
    }

    /// Stop playback and unload the current file.
    pub fn stop(&self) -> Result<()> {
        Ok(self.mpv.command("stop", &[])?)
    }

    /// Volume in percent (0..=100 is the normal range).
    pub fn set_volume(&self, volume: f64) -> Result<()> {
        Ok(self.mpv.set_property("volume", volume)?)
    }

    pub fn set_mute(&self, mute: bool) -> Result<()> {
        Ok(self.mpv.set_property("mute", mute)?)
    }

    pub fn set_speed(&self, speed: f64) -> Result<()> {
        Ok(self.mpv.set_property("speed", speed)?)
    }

    /// Read a numeric mpv property (e.g. "time-pos", "duration").
    pub fn property_f64(&self, name: &str) -> Option<f64> {
        self.mpv.get_property::<f64>(name).ok()
    }

    /// Read any mpv property as a string (e.g. "hwdec-current").
    pub fn property_string(&self, name: &str) -> Option<String> {
        self.mpv.get_property::<String>(name).ok()
    }

    /// Load `url` with per-file options: a start position (mpv `start`
    /// syntax: seconds, `50%`...) and HTTP request headers.
    pub fn load_with(&self, url: &str, opts: &LoadOptions) -> Result<()> {
        // These are global options that apply to the next file loaded, so
        // always set them (back to defaults when unused).
        self.set_string("start", opts.start.as_deref().unwrap_or("none"))?;
        self.set_string("http-header-fields", &opts.http_headers)?;
        self.set_audio_file(opts.audio_file.as_deref())?;
        self.load(url)
    }

    /// Set (or clear) the external audio file for the next file loaded.
    /// `append` adds one item without splitting it on `:` or `;`.
    pub fn set_audio_file(&self, url: Option<&str>) -> Result<()> {
        self.command("change-list", &["audio-files", "clr", ""])?;
        if let Some(u) = url {
            self.command("change-list", &["audio-files", "append", u])?;
        }
        Ok(())
    }

    /// Set any mpv property or option from its string form.
    pub fn set_string(&self, name: &str, value: &str) -> Result<()> {
        Ok(self.mpv.set_property(name, value)?)
    }

    /// Run any mpv command.
    pub fn command(&self, name: &str, args: &[&str]) -> Result<()> {
        Ok(self.mpv.command(name, args)?)
    }

    /// Add an external subtitle file or URL without selecting it.
    pub fn add_subtitle(&self, url: &str, title: &str, lang: &str) -> Result<()> {
        self.command("sub-add", &[url, "auto", title, lang])
    }

    /// Select an audio track by id (`None`: no audio).
    pub fn set_audio_track(&self, id: Option<i64>) -> Result<()> {
        self.set_string("aid", &id.map_or("no".into(), |i| i.to_string()))
    }

    /// Select a subtitle track by id (`None`: subtitles off).
    pub fn set_subtitle_track(&self, id: Option<i64>) -> Result<()> {
        self.set_string("sid", &id.map_or("no".into(), |i| i.to_string()))
    }

    fn list_len(&self, list: &str) -> usize {
        self.mpv
            .get_property::<i64>(&format!("{list}/count"))
            .unwrap_or(0)
            .clamp(0, 512) as usize
    }

    /// The loaded file's tracks (`track-list`).
    pub fn tracks(&self) -> Vec<TrackInfo> {
        (0..self.list_len("track-list"))
            .filter_map(|i| {
                let s = |k: &str| self.property_string(&format!("track-list/{i}/{k}"));
                let kind = match s("type")?.as_str() {
                    "audio" => TrackKind::Audio,
                    "sub" => TrackKind::Subtitle,
                    "video" => TrackKind::Video,
                    _ => return None,
                };
                Some(TrackInfo {
                    id: s("id")?.parse().ok()?,
                    kind,
                    title: s("title").filter(|t| !t.is_empty()),
                    lang: s("lang").filter(|t| !t.is_empty()),
                    codec: s("codec").filter(|t| !t.is_empty()),
                    channels: self
                        .mpv
                        .get_property::<i64>(&format!("track-list/{i}/demux-channel-count"))
                        .ok(),
                    selected: s("selected").is_some_and(|v| v == "yes"),
                    external: s("external").is_some_and(|v| v == "yes"),
                    default: s("default").is_some_and(|v| v == "yes"),
                    forced: s("forced").is_some_and(|v| v == "yes"),
                })
            })
            .collect()
    }

    /// The loaded file's chapters (`chapter-list`): start time and title.
    pub fn chapters(&self) -> Vec<(f64, Option<String>)> {
        (0..self.list_len("chapter-list"))
            .filter_map(|i| {
                let time = self.property_f64(&format!("chapter-list/{i}/time"))?;
                let title = self
                    .property_string(&format!("chapter-list/{i}/title"))
                    .filter(|t| !t.is_empty());
                Some((time, title))
            })
            .collect()
    }

    /// Create the OpenGL renderer. Must be called on the thread that owns the
    /// current GL context; `get_proc_address` is only used during this call.
    /// `on_update` is called from an mpv thread when a new frame is due and
    /// must only schedule a redraw (no mpv calls inside it).
    ///
    /// This talks to the libmpv render API directly (not through the
    /// `libmpv2` wrapper) because rendering must pass
    /// `MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME = 0`: by default
    /// `mpv_render_context_render` sleeps until the frame's display time,
    /// which kept the UI thread blocked ~40 ms per video frame.
    pub fn create_gl_renderer(
        &self,
        get_proc_address: &dyn Fn(&CStr) -> *const c_void,
        on_update: impl Fn() + Send + 'static,
    ) -> Result<GlRenderer> {
        // libmpv resolves every GL function during context creation, so a
        // pointer to the borrowed closure is valid for as long as it is used.
        type Gpa<'a> = &'a dyn Fn(&CStr) -> *const c_void;
        let gpa: Gpa<'_> = get_proc_address;

        unsafe extern "C" fn resolve(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
            // SAFETY: ctx points at `gpa` above, alive during the create call.
            let gpa = unsafe { &*(ctx as *const Gpa<'_>) };
            gpa(unsafe { CStr::from_ptr(name) }) as *mut c_void
        }

        let get_integerv = {
            let p = get_proc_address(c"glGetIntegerv");
            (!p.is_null())
                .then(|| unsafe { std::mem::transmute::<*const c_void, GlGetIntegerv>(p) })
        };

        let mut init = sys::mpv_opengl_init_params {
            get_proc_address: Some(resolve),
            get_proc_address_ctx: &gpa as *const Gpa<'_> as *mut c_void,
        };
        let mut params = [
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_API_TYPE,
                data: sys::MPV_RENDER_API_TYPE_OPENGL.as_ptr() as *mut c_void,
            },
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: &mut init as *mut _ as *mut c_void,
            },
            sys::mpv_render_param {
                type_: 0,
                data: ptr::null_mut(),
            },
        ];
        let mut ctx: *mut sys::mpv_render_context = ptr::null_mut();
        // SAFETY: valid mpv handle (kept alive by the Arc stored below),
        // params terminated by type 0.
        let err = unsafe {
            sys::mpv_render_context_create(&mut ctx, self.mpv.ctx.as_ptr(), params.as_mut_ptr())
        };
        if err < 0 || ctx.is_null() {
            return Err(PlayerError::Render(err));
        }

        let callback: Box<Box<dyn Fn() + Send>> = Box::new(Box::new(on_update));
        let callback = Box::into_raw(callback);
        unsafe extern "C" fn trampoline(data: *mut c_void) {
            // SAFETY: data is the boxed callback owned by the GlRenderer.
            let f = unsafe { &*(data as *const Box<dyn Fn() + Send>) };
            f();
        }
        unsafe {
            sys::mpv_render_context_set_update_callback(
                ctx,
                Some(trampoline),
                callback as *mut c_void,
            )
        };

        Ok(GlRenderer {
            ctx,
            callback,
            get_integerv,
            _mpv: self.mpv.clone(),
        })
    }
}

type GlGetIntegerv = unsafe extern "system" fn(pname: u32, data: *mut i32);
const GL_FRAMEBUFFER_BINDING: u32 = 0x8CA6;

/// Draws video into an OpenGL framebuffer. Not `Send`: keep it on the GL thread.
pub struct GlRenderer {
    ctx: *mut sys::mpv_render_context,
    callback: *mut Box<dyn Fn() + Send>,
    get_integerv: Option<GlGetIntegerv>,
    /// Keeps the mpv core alive until the render context is freed.
    _mpv: Arc<Mpv>,
}

impl GlRenderer {
    /// Render the current frame into the currently bound framebuffer,
    /// covering `width` x `height` physical pixels. Never waits for the
    /// frame's display time.
    pub fn render(&self, width: u32, height: u32) -> Result<()> {
        let mut fbo = 0i32;
        if let Some(f) = self.get_integerv {
            unsafe { f(GL_FRAMEBUFFER_BINDING, &mut fbo) };
        }
        // Clear pending update flags so mpv keeps calling the update callback.
        unsafe { sys::mpv_render_context_update(self.ctx) };
        let mut fbo = sys::mpv_opengl_fbo {
            fbo,
            w: width as c_int,
            h: height as c_int,
            internal_format: 0,
        };
        let mut flip: c_int = 1;
        let mut block: c_int = 0;
        let mut params = [
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_OPENGL_FBO,
                data: &mut fbo as *mut _ as *mut c_void,
            },
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_FLIP_Y,
                data: &mut flip as *mut _ as *mut c_void,
            },
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                data: &mut block as *mut _ as *mut c_void,
            },
            sys::mpv_render_param {
                type_: 0,
                data: ptr::null_mut(),
            },
        ];
        let err = unsafe { sys::mpv_render_context_render(self.ctx, params.as_mut_ptr()) };
        if err < 0 {
            return Err(PlayerError::Render(err));
        }
        Ok(())
    }

    /// Tell mpv a frame was presented (improves frame timing).
    pub fn report_swap(&self) {
        unsafe { sys::mpv_render_context_report_swap(self.ctx) };
    }
}

impl Drop for GlRenderer {
    fn drop(&mut self) {
        // SAFETY: freeing the context first stops all update callbacks, so
        // the callback box can be released afterwards.
        unsafe {
            sys::mpv_render_context_free(self.ctx);
            drop(Box::from_raw(self.callback));
        }
    }
}

/// Run a headless libmpv instance with command-line style `args`
/// (`--name=value`, the last one being the input, as built by
/// `mp_skip::audio::mpv_extract_args`) until the file ends. Used to decode
/// a stretch of audio to a WAV file for intro detection. Returns early
/// with an error when `cancel` is set.
pub fn run_headless(
    args: &[String],
    http_headers: &str,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<()> {
    let (input, opts) = args
        .split_last()
        .ok_or(PlayerError::Other("no input".into()))?;
    let mpv = Mpv::with_initializer(|init| {
        init.set_option("vo", "null")?;
        init.set_option("terminal", "no")?;
        for a in opts {
            let Some(a) = a.strip_prefix("--") else {
                continue;
            };
            match a.split_once('=') {
                Some((k, v)) => init.set_option(k, v)?,
                None if a == "no-config" || a == "really-quiet" => {}
                None => init.set_option(a, "yes")?,
            }
        }
        if !http_headers.is_empty() {
            init.set_option("http-header-fields", http_headers)?;
        }
        Ok(())
    })?;
    mpv.command("loadfile", &[input.as_str(), "replace"])?;
    loop {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(PlayerError::Other("cancelled".into()));
        }
        match mpv.wait_event(0.5) {
            Some(Ok(libmpv2::events::Event::EndFile(_))) => return Ok(()),
            Some(Err(e)) => return Err(e.into()),
            _ => {}
        }
    }
}
