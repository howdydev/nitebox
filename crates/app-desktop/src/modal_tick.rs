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

#[cfg(windows)]
mod win {
    use super::AppWindow;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use slint::ComponentHandle;
    use std::cell::RefCell;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        KillTimer, SetTimer, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_NCDESTROY, WM_TIMER,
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
