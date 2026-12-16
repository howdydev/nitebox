#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    // The core facade will drive catalogs and playback; unused in phase 0.
    let _core = mp_core::Core::new();
    AppWindow::new()?.run()
}
