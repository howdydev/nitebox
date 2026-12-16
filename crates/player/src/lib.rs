//! Public player API on top of libmpv.
//!
//! [`Player`] is the thread-safe control handle (load, pause, seek...).
//! [`GlRenderer`] draws video frames into the caller's OpenGL context through
//! the libmpv render API, so the UI toolkit stays in charge of the window.

use libmpv2::Mpv;
use libmpv2::render::{OpenGLInitParams, RenderContext, RenderParam, RenderParamApiType};
use std::ffi::{CStr, CString, c_void};
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum PlayerError {
    #[error("libmpv: {0}")]
    Mpv(#[from] libmpv2::Error),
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
        Ok(self.mpv.command("seek", &[&seconds.to_string(), "relative"])?)
    }

    pub fn seek_absolute(&self, seconds: f64) -> Result<()> {
        Ok(self.mpv.command("seek", &[&seconds.to_string(), "absolute"])?)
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

    /// Create the OpenGL renderer. Must be called on the thread that owns the
    /// current GL context; `get_proc_address` is only used during this call.
    /// `on_update` is called from an mpv thread when a new frame is due and
    /// must only schedule a redraw (no mpv calls inside it).
    pub fn create_gl_renderer(
        &self,
        get_proc_address: &dyn Fn(&CStr) -> *const c_void,
        on_update: impl Fn() + Send + 'static,
    ) -> Result<GlRenderer> {
        // libmpv resolves every GL function during context creation, and the
        // init params are freed right after it, so a pointer to the borrowed
        // closure is valid for as long as it is used.
        type Gpa<'a> = &'a dyn Fn(&CStr) -> *const c_void;
        let gpa: Gpa<'_> = get_proc_address;
        let gpa_ptr = &gpa as *const Gpa<'_> as usize;

        fn resolve(ctx: &usize, name: &str) -> *mut c_void {
            let gpa = unsafe { &*(*ctx as *const Gpa<'_>) };
            let name = CString::new(name).unwrap_or_default();
            gpa(&name) as *mut c_void
        }

        let get_integerv = {
            let p = get_proc_address(c"glGetIntegerv");
            (!p.is_null()).then(|| unsafe { std::mem::transmute::<*const c_void, GlGetIntegerv>(p) })
        };

        let ctx = self.mpv.create_render_context([
            RenderParam::ApiType(RenderParamApiType::OpenGl),
            RenderParam::InitParams(OpenGLInitParams { get_proc_address: resolve, ctx: gpa_ptr }),
        ])?;
        // SAFETY: `ctx` borrows `*self.mpv`, which lives in an Arc that the
        // GlRenderer keeps alive; field order drops the render context first.
        let mut ctx: RenderContext<'static> = unsafe { std::mem::transmute(ctx) };
        ctx.set_update_callback(on_update);
        Ok(GlRenderer { ctx, get_integerv, _mpv: self.mpv.clone() })
    }
}

type GlGetIntegerv = unsafe extern "system" fn(pname: u32, data: *mut i32);
const GL_FRAMEBUFFER_BINDING: u32 = 0x8CA6;

/// Draws video into an OpenGL framebuffer. Not `Send`: keep it on the GL thread.
pub struct GlRenderer {
    ctx: RenderContext<'static>,
    get_integerv: Option<GlGetIntegerv>,
    _mpv: Arc<Mpv>,
}

impl GlRenderer {
    /// Render the current frame into the currently bound framebuffer,
    /// covering `width` x `height` physical pixels.
    pub fn render(&self, width: u32, height: u32) -> Result<()> {
        let mut fbo = 0i32;
        if let Some(f) = self.get_integerv {
            unsafe { f(GL_FRAMEBUFFER_BINDING, &mut fbo) };
        }
        // Clear pending update flags so mpv keeps calling the update callback.
        let _ = self.ctx.update();
        self.ctx.render::<usize>(fbo, width as i32, height as i32, true)?;
        Ok(())
    }

    /// Tell mpv a frame was presented (improves frame timing).
    pub fn report_swap(&self) {
        self.ctx.report_swap();
    }
}
