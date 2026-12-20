//! An OpenGL texture that mpv renders into, shown by Slint as an image
//! (the trailer pop-up draws the video inside a panel over the page,
//! instead of under the whole window).

use std::ffi::{CStr, c_void};
use std::num::NonZeroU32;

const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_RGBA: u32 = 0x1908;
const GL_RGBA8: u32 = 0x8058;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_TEXTURE_WRAP_S: u32 = 0x2802;
const GL_TEXTURE_WRAP_T: u32 = 0x2803;
const GL_LINEAR: i32 = 0x2601;
const GL_CLAMP_TO_EDGE: i32 = 0x812F;
const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_FRAMEBUFFER_BINDING: u32 = 0x8CA6;
const GL_TEXTURE_BINDING_2D: u32 = 0x8069;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_VIEWPORT: u32 = 0x0BA2;

type GenFn = unsafe extern "system" fn(n: i32, ids: *mut u32);
type DelFn = unsafe extern "system" fn(n: i32, ids: *const u32);
type BindFn = unsafe extern "system" fn(target: u32, id: u32);
type GetIntegervFn = unsafe extern "system" fn(pname: u32, data: *mut i32);
type TexImage2DFn = unsafe extern "system" fn(
    target: u32,
    level: i32,
    internal: i32,
    w: i32,
    h: i32,
    border: i32,
    format: u32,
    ty: u32,
    data: *const c_void,
);
type TexParameteriFn = unsafe extern "system" fn(target: u32, pname: u32, param: i32);
type FramebufferTexture2DFn =
    unsafe extern "system" fn(target: u32, attachment: u32, textarget: u32, tex: u32, level: i32);
type ViewportFn = unsafe extern "system" fn(x: i32, y: i32, w: i32, h: i32);

struct Gl {
    gen_textures: GenFn,
    delete_textures: DelFn,
    bind_texture: BindFn,
    gen_framebuffers: GenFn,
    delete_framebuffers: DelFn,
    bind_framebuffer: BindFn,
    get_integerv: GetIntegervFn,
    tex_image_2d: TexImage2DFn,
    tex_parameteri: TexParameteriFn,
    framebuffer_texture_2d: FramebufferTexture2DFn,
    viewport: ViewportFn,
}

impl Gl {
    // Each entry point's type comes from the field it fills.
    #[allow(clippy::missing_transmute_annotations)]
    fn load(gpa: &dyn Fn(&CStr) -> *const c_void) -> Option<Self> {
        macro_rules! f {
            ($name:literal) => {{
                let p = gpa($name);
                if p.is_null() {
                    return None;
                }
                // SAFETY: the GL context returned this entry point for the
                // named function, whose signature matches the type (the
                // field's type, inferred from where the macro is used).
                unsafe { std::mem::transmute::<*const c_void, _>(p) }
            }};
        }
        Some(Self {
            gen_textures: f!(c"glGenTextures"),
            delete_textures: f!(c"glDeleteTextures"),
            bind_texture: f!(c"glBindTexture"),
            gen_framebuffers: f!(c"glGenFramebuffers"),
            delete_framebuffers: f!(c"glDeleteFramebuffers"),
            bind_framebuffer: f!(c"glBindFramebuffer"),
            get_integerv: f!(c"glGetIntegerv"),
            tex_image_2d: f!(c"glTexImage2D"),
            tex_parameteri: f!(c"glTexParameteri"),
            framebuffer_texture_2d: f!(c"glFramebufferTexture2D"),
            viewport: f!(c"glViewport"),
        })
    }
}

/// The texture and its framebuffer. Use on the GL thread only.
pub struct VideoTexture {
    gl: Gl,
    tex: u32,
    fbo: u32,
    size: (u32, u32),
}

impl VideoTexture {
    pub fn new(gpa: &dyn Fn(&CStr) -> *const c_void) -> Option<Self> {
        Some(Self {
            gl: Gl::load(gpa)?,
            tex: 0,
            fbo: 0,
            size: (0, 0),
        })
    }

    /// Draw a frame with `draw` (which renders into the bound framebuffer
    /// at the given size) into a `w` x `h` texture. Returns the image to
    /// show when the texture was (re)created; `None` when the one already
    /// shown stays valid.
    pub fn render(&mut self, w: u32, h: u32, draw: impl FnOnce(u32, u32)) -> Option<slint::Image> {
        let w = w.max(16);
        let h = h.max(16);
        let gl = &self.gl;
        let mut prev_fbo = 0i32;
        let mut prev_tex = 0i32;
        let mut vp = [0i32; 4];
        // SAFETY: plain GL calls on the current context (the notifier runs
        // on the GL thread with Slint's context current); previous state
        // is restored before returning.
        unsafe {
            (gl.get_integerv)(GL_FRAMEBUFFER_BINDING, &mut prev_fbo);
            (gl.get_integerv)(GL_TEXTURE_BINDING_2D, &mut prev_tex);
            (gl.get_integerv)(GL_VIEWPORT, vp.as_mut_ptr());
        }
        let mut new_image = false;
        if self.tex == 0 || self.size != (w, h) {
            unsafe {
                if self.tex == 0 {
                    (gl.gen_textures)(1, &mut self.tex);
                    (gl.gen_framebuffers)(1, &mut self.fbo);
                }
                (gl.bind_texture)(GL_TEXTURE_2D, self.tex);
                (gl.tex_image_2d)(
                    GL_TEXTURE_2D,
                    0,
                    GL_RGBA8 as i32,
                    w as i32,
                    h as i32,
                    0,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    std::ptr::null(),
                );
                (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
                (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
                (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
                (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
                (gl.bind_framebuffer)(GL_FRAMEBUFFER, self.fbo);
                (gl.framebuffer_texture_2d)(
                    GL_FRAMEBUFFER,
                    GL_COLOR_ATTACHMENT0,
                    GL_TEXTURE_2D,
                    self.tex,
                    0,
                );
                (gl.bind_texture)(GL_TEXTURE_2D, prev_tex as u32);
            }
            self.size = (w, h);
            new_image = true;
        }
        unsafe {
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, self.fbo);
            (gl.viewport)(0, 0, w as i32, h as i32);
        }
        draw(w, h);
        unsafe {
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, prev_fbo as u32);
            (gl.viewport)(vp[0], vp[1], vp[2], vp[3]);
        }
        if !new_image {
            return None;
        }
        let id = NonZeroU32::new(self.tex)?;
        // mpv draws flipped for a bottom-left origin, like the window.
        // SAFETY: the texture lives as long as this VideoTexture, which is
        // dropped only at rendering teardown (the image is replaced first).
        Some(unsafe {
            slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(id, (w, h).into())
                .origin(slint::BorrowedOpenGLTextureOrigin::BottomLeft)
                .build()
        })
    }
}

impl Drop for VideoTexture {
    fn drop(&mut self) {
        if self.tex != 0 {
            // SAFETY: called on the GL thread at teardown, context current.
            unsafe {
                (self.gl.delete_framebuffers)(1, &self.fbo);
                (self.gl.delete_textures)(1, &self.tex);
            }
        }
    }
}
