//! Windows: trailers in YouTube's own embedded player, in a web view laid
//! over the trailer pop-up's video area.
//!
//! YouTube answers the app's own stream lookup with "Sign in to confirm
//! you're not a bot" on many connections, while its embedded player always
//! works. The page (nitebox.app/trailer/, in the website's public folder)
//! hosts the embed, so YouTube sees a proper referrer, and reports back
//! through `window.ipc.postMessage`: "ready", "ended", "close" (Esc) or
//! "error:<code>".

use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crate::AppWindow;

const PAGE: &str = "https://nitebox.app/trailer/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebMsg {
    Ready,
    Ended,
    Close,
    Error(String),
}

/// Give up on a page that hasn't said "ready" by then.
const LOAD_TIMEOUT: Duration = Duration::from_secs(12);

pub struct TrailerWeb {
    view: wry::WebView,
    // Kept alive with the view.
    _context: wry::WebContext,
    rect: (i32, i32, u32, u32),
    rx: Receiver<WebMsg>,
    opened: Instant,
    ready: bool,
}

impl TrailerWeb {
    pub fn open(ui: &AppWindow, youtube: &str, data_dir: &Path) -> Result<Self, String> {
        use slint::ComponentHandle;
        let (tx, rx): (Sender<WebMsg>, _) = channel();
        let rect = video_rect(ui);
        let handle = ui.window().window_handle();
        clip_children(&handle);
        // WebView2 keeps its profile next to the exe by default, which is
        // read-only under Program Files: then it never draws.
        let mut context = wry::WebContext::new(Some(data_dir.join("webview2")));
        let view = wry::WebViewBuilder::new_with_web_context(&mut context)
            .with_url(format!("{PAGE}?v={youtube}"))
            .with_bounds(bounds(rect))
            .with_background_color((0, 0, 0, 255))
            .with_autoplay(true)
            .with_focused(false)
            .with_ipc_handler(move |req| {
                let body = req.body().as_str();
                let msg = match body {
                    "ready" => WebMsg::Ready,
                    "ended" => WebMsg::Ended,
                    "close" => WebMsg::Close,
                    other => WebMsg::Error(other.trim_start_matches("error:").to_owned()),
                };
                let _ = tx.send(msg);
            })
            .build_as_child(&handle)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            view,
            _context: context,
            rect,
            rx,
            opened: Instant::now(),
            ready: false,
        })
    }

    /// The page never reported back.
    pub fn timed_out(&self) -> bool {
        !self.ready && self.opened.elapsed() > LOAD_TIMEOUT
    }

    /// Follow the pop-up when the window is resized.
    pub fn place(&mut self, ui: &AppWindow) {
        let rect = video_rect(ui);
        if rect != self.rect {
            self.rect = rect;
            if let Err(e) = self.view.set_bounds(bounds(rect)) {
                tracing::debug!("trailer web view bounds: {e}");
            }
        }
    }

    /// Messages from the page since the last call.
    pub fn messages(&mut self) -> Vec<WebMsg> {
        let m: Vec<WebMsg> = self.rx.try_iter().collect();
        if m.iter().any(|m| *m != WebMsg::Close) {
            self.ready = true;
        }
        m
    }
}

/// The app window draws with OpenGL over its whole area; without
/// WS_CLIPCHILDREN it paints over the web view, which then shows a stale
/// copy of the page behind it.
fn clip_children(handle: &slint::WindowHandle) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_CLIPCHILDREN,
    };
    let Ok(h) = handle.window_handle() else {
        return;
    };
    if let RawWindowHandle::Win32(w) = h.as_raw() {
        let hwnd = w.hwnd.get() as windows_sys::Win32::Foundation::HWND;
        // SAFETY: a live top-level window owned by this thread.
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            SetWindowLongPtrW(hwnd, GWL_STYLE, style | WS_CLIPCHILDREN as isize);
        }
    }
}

fn bounds((x, y, w, h): (i32, i32, u32, u32)) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::PhysicalPosition::new(x, y).into(),
        size: wry::dpi::PhysicalSize::new(w, h).into(),
    }
}

/// The pop-up's video area in physical pixels; mirrors TrailerModal in
/// ui/components/trailer-modal.slint (and Theme.s in tokens.slint).
fn video_rect(ui: &AppWindow) -> (i32, i32, u32, u32) {
    use slint::ComponentHandle;
    let win = ui.window();
    let scale = win.scale_factor();
    let size = win.size();
    let lw = size.width as f32 / scale;
    let lh = size.height as f32 / scale;
    let s = (lw / 1920.0).min(lh / 1080.0).clamp(0.6, 1.5);
    let bar = 64.0 * s;
    let pw = (lw * 0.78).min((lh * 0.78 - bar) * 16.0 / 9.0);
    let vh = pw * 9.0 / 16.0;
    let ph = vh + bar;
    let x = (lw - pw) / 2.0;
    let y = (lh - ph) / 2.0;
    (
        (x * scale).round() as i32,
        (y * scale).round() as i32,
        (pw * scale).round() as u32,
        (vh * scale).round() as u32,
    )
}
