//! One switch for features that are not ready for a release yet: they stay
//! in the code but are hidden from the UI and not started.
//!
//! Turn them on with the `experimental` cargo feature
//! (`cargo run -p app-desktop --features experimental`), in any build by
//! starting the app with `NITEBOX_EXPERIMENTAL=1`, or from inside the app:
//! press OK (or click) 7 times on Settings > About > version, which keeps
//! the choice in the data folder (needed on a TV, where there is no
//! environment to set). Tests always see them.
//!
//! Hidden for now:
//! - Settings > Devices: LAN pairing and sync (not yet tested between two
//!   real devices), and its background sync service.
//! - Settings > Integrations and the Discord key row: Discord presence
//!   (Nitebox has no Discord application id yet).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// Presses on the version row that toggle the switch.
pub const TAPS: u8 = 7;

/// Turned on in the app (Settings > About): kept across restarts.
static IN_APP: OnceLock<AtomicBool> = OnceLock::new();

fn flag_path() -> std::path::PathBuf {
    crate::sources::data_dir().join("experimental")
}

fn in_app() -> &'static AtomicBool {
    IN_APP.get_or_init(|| AtomicBool::new(flag_path().exists()))
}

/// Whether experimental features are shown.
pub fn enabled() -> bool {
    if forced() {
        return true;
    }
    in_app().load(Ordering::Relaxed)
}

/// On by the build or the environment, so the in-app switch can't turn
/// them off.
pub fn forced() -> bool {
    if cfg!(any(test, feature = "experimental")) {
        return true;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("NITEBOX_EXPERIMENTAL").is_ok_and(|v| v == "1" || v == "true"))
}

/// Flip the in-app switch and remember it. Background services that only
/// start with experimental features (device sync) need a restart.
pub fn toggle() -> bool {
    let on = !in_app().load(Ordering::Relaxed);
    in_app().store(on, Ordering::Relaxed);
    let path = flag_path();
    let res = if on {
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, b"1"))
    } else {
        std::fs::remove_file(&path).or_else(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Ok(())
            } else {
                Err(e)
            }
        })
    };
    if let Err(e) = res {
        tracing::warn!(path = %path.display(), "experimental switch: {e}");
    }
    tracing::info!(on, "experimental features switched in the app");
    on
}
