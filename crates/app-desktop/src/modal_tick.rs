//! Keep the UI alive while Windows moves or resizes the window.
//!
//! Dragging the title bar puts Windows into a modal move loop
//! (`WM_ENTERSIZEMOVE` .. `WM_EXITSIZEMOVE`). The winit event loop does not
//! run during it, so Slint timers and animations stop: the home screen froze
//! for the whole drag (the frame stats measured a 5.4 s event-loop gap), and
//! poster loading, the network poll and every animation caught up at once
//! afterwards.
//!
//! The window is subclassed. While the move loop runs, a 16 ms Win32 timer
//! drives Slint's timers and animations and asks for a redraw. The modal
//! loop still dispatches `WM_TIMER` and `WM_PAINT` to the window.
//!
//! In picture-in-picture the subclass also keeps the window 16:9 while it
//! is resized (`WM_SIZING`), within a width range.

use crate::AppWindow;

#[cfg(windows)]
pub fn install(ui: &slint::Weak<AppWindow>) {
    // The native window only exists once the event loop has started, so try
    // from a timer and retry until the handle is there.
    let ui = ui.clone();
    let timer = std::rc::Rc::new(slint::Timer::default());
    let t = timer.clone();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(50),
        move || {
            let Some(app) = ui.upgrade() else {
                t.stop();
                return;
            };
            if win::attach(&app) {
                t.stop();
            }
        },
    );
    // The timer must outlive this call; it stops itself once attached.
    std::mem::forget(timer);
}

#[cfg(not(windows))]
pub fn install(_ui: &slint::Weak<AppWindow>) {}

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

static PIP: AtomicBool = AtomicBool::new(false);
static PIP_MIN: AtomicI32 = AtomicI32::new(256);
static PIP_MAX: AtomicI32 = AtomicI32::new(1280);

/// Picture-in-picture on or off, with its width limits in physical pixels.
pub fn set_pip(on: bool, min_width: i32, max_width: i32) {
    PIP_MIN.store(min_width.max(64), Ordering::Relaxed);
    PIP_MAX.store(max_width.max(min_width), Ordering::Relaxed);
    PIP.store(on, Ordering::Relaxed);
}

#[cfg(windows)]
mod win {
    use super::AppWindow;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use slint::ComponentHandle;
    use std::cell::RefCell;
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        KillTimer, SetTimer, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_NCDESTROY, WM_SIZING, WM_TIMER,
        WMSZ_BOTTOM, WMSZ_BOTTOMLEFT, WMSZ_LEFT, WMSZ_TOP, WMSZ_TOPLEFT, WMSZ_TOPRIGHT,
    };

    const SUBCLASS_ID: usize = 0x6d70_7469; // "mpti"
    const TIMER_ID: usize = 0x6d70;
    const TICK_MS: u32 = 16;

    thread_local! {
        static WINDOW: RefCell<Option<slint::Weak<AppWindow>>> = const { RefCell::new(None) };
    }

    /// Subclass the app window. Returns false while it has no native handle yet.
    pub fn attach(app: &AppWindow) -> bool {
        let window = app.window().window_handle();
        let Ok(handle) = window.window_handle() else {
            return false;
        };
        let RawWindowHandle::Win32(h) = handle.as_raw() else {
            return true; // Not a Win32 window: nothing to do.
        };
        let hwnd = h.hwnd.get() as HWND;
        WINDOW.with(|w| *w.borrow_mut() = Some(app.as_weak()));
        // SAFETY: hwnd is this thread's live top-level window; the callback is
        // a plain function and removes itself on WM_NCDESTROY.
        let ok = unsafe { SetWindowSubclass(hwnd, Some(proc_), SUBCLASS_ID, 0) };
        if ok == 0 {
            tracing::warn!("could not subclass the window; it will freeze while dragged");
        }
        true
    }

    unsafe extern "system" fn proc_(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        match msg {
            WM_ENTERSIZEMOVE => unsafe {
                SetTimer(hwnd, TIMER_ID, TICK_MS, None);
            },
            WM_EXITSIZEMOVE => unsafe {
                KillTimer(hwnd, TIMER_ID);
            },
            WM_SIZING if super::PIP.load(Ordering::Relaxed) && lparam != 0 => {
                // SAFETY: for WM_SIZING lparam points at the drag rectangle.
                let r = unsafe { &mut *(lparam as *mut RECT) };
                keep_16_9(r, wparam as u32);
                return 1;
            }
            WM_TIMER if wparam == TIMER_ID => {
                tick();
                return 0;
            }
            WM_NCDESTROY => unsafe {
                KillTimer(hwnd, TIMER_ID);
                RemoveWindowSubclass(hwnd, Some(proc_), SUBCLASS_ID);
            },
            _ => {}
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    /// Fix the rectangle Windows proposes so it stays 16:9 within the width
    /// limits, moving only the edges being dragged.
    fn keep_16_9(r: &mut RECT, edge: u32) {
        let min = super::PIP_MIN.load(Ordering::Relaxed);
        let max = super::PIP_MAX.load(Ordering::Relaxed);
        let (w0, h0) = (r.right - r.left, r.bottom - r.top);
        // Top / bottom edges drive the size by height, the rest by width.
        let width = if edge == WMSZ_TOP || edge == WMSZ_BOTTOM {
            h0 * 16 / 9
        } else {
            w0
        }
        .clamp(min, max);
        let height = width * 9 / 16;
        let left = matches!(edge, WMSZ_LEFT | WMSZ_TOPLEFT | WMSZ_BOTTOMLEFT);
        let top = matches!(edge, WMSZ_TOP | WMSZ_TOPLEFT | WMSZ_TOPRIGHT);
        if left {
            r.left = r.right - width;
        } else {
            r.right = r.left + width;
        }
        if top {
            r.top = r.bottom - height;
        } else {
            r.bottom = r.top + height;
        }
    }

    /// One frame's worth of work while the modal loop owns the thread.
    fn tick() {
        slint::platform::update_timers_and_animations();
        // Repaint too: a frame costs about 1.5 ms on the home screen and only
        // while the window is moving, so this beats missing an animation.
        WINDOW.with(|w| {
            if let Some(app) = w.borrow().as_ref().and_then(|w| w.upgrade()) {
                app.window().request_redraw();
            }
        });
    }
}
