#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Phase 0 spike: libmpv video inside a Slint window with an overlay button.
//!
//!   app-desktop [video-url-or-path]

use mp_core::player::{GlRenderer, Player};
use std::cell::RefCell;
use std::rc::Rc;

slint::include_modules!();

/// Big Buck Bunny trailer (c) Blender Foundation, CC BY 3.0.
const DEFAULT_VIDEO: &str = "https://download.blender.org/peach/trailer/trailer_1080p.mov";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    // The video is drawn with OpenGL, so require Slint's OpenGL renderer.
    slint::BackendSelector::new()
        .renderer_name("femtovg".into())
        .require_opengl()
        .select()?;

    let _core = mp_core::Core::new();
    let ui = AppWindow::new()?;
    let player = Player::new()?;
    let renderer: Rc<RefCell<Option<GlRenderer>>> = Rc::default();
    // mpv needs the render context before a file is loaded (vo=libmpv),
    // so the URL is loaded right after the context is created.
    let pending_url = Rc::new(RefCell::new(Some(
        std::env::args().nth(1).unwrap_or_else(|| DEFAULT_VIDEO.to_owned()),
    )));

    {
        let weak = ui.as_weak();
        let player = player.clone();
        let renderer = renderer.clone();
        let pending_url = pending_url.clone();
        ui.window().set_rendering_notifier(move |state, api| match state {
            slint::RenderingState::RenderingSetup => {
                let slint::GraphicsAPI::NativeOpenGL { get_proc_address } = api else {
                    tracing::error!("renderer is not OpenGL; video disabled");
                    return;
                };
                let weak = weak.clone();
                let on_update = move || {
                    let weak = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.window().request_redraw();
                        }
                    });
                };
                match player.create_gl_renderer(get_proc_address, on_update) {
                    Ok(r) => {
                        *renderer.borrow_mut() = Some(r);
                        if let Some(url) = pending_url.borrow_mut().take() {
                            if let Err(e) = player.load(&url) {
                                tracing::error!("load {url}: {e}");
                            }
                        }
                    }
                    Err(e) => tracing::error!("mpv render context: {e}"),
                }
            }
            slint::RenderingState::BeforeRendering => {
                if let (Some(r), Some(ui)) = (renderer.borrow().as_ref(), weak.upgrade()) {
                    let size = ui.window().size();
                    if let Err(e) = r.render(size.width, size.height) {
                        tracing::warn!("render: {e}");
                    }
                }
            }
            slint::RenderingState::AfterRendering => {
                if let Some(r) = renderer.borrow().as_ref() {
                    r.report_swap();
                }
            }
            slint::RenderingState::RenderingTeardown => {
                renderer.borrow_mut().take();
            }
            _ => {}
        })?;
    }

    {
        let weak = ui.as_weak();
        let player = player.clone();
        ui.on_toggle_pause(move || {
            if let (Ok(paused), Some(ui)) = (player.toggle_pause(), weak.upgrade()) {
                ui.set_paused(paused);
            }
        });
    }

    // Refresh the status line twice a second.
    let status_timer = slint::Timer::default();
    {
        let weak = ui.as_weak();
        let player = player.clone();
        status_timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(500), move || {
            let Some(ui) = weak.upgrade() else { return };
            let pos = player.property_string("time-pos").and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
            let dur = player.property_string("duration").and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
            let hw = player.property_string("hwdec-current").unwrap_or_else(|| "-".into());
            let codec = player.property_string("video-codec").unwrap_or_default();
            ui.set_paused(player.is_paused());
            ui.set_status(format!("{} / {}  ·  hwdec: {hw}  ·  {codec}", fmt_time(pos), fmt_time(dur)).into());
        });
    }

    ui.run()?;
    Ok(())
}

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}
