//! One switch for features that are not ready for a release yet: they stay
//! in the code but are hidden from the UI and not started.
//!
//! Turn them on with the `experimental` cargo feature
//! (`cargo run -p app-desktop --features experimental`) or, in any build,
//! by starting the app with `NITEBOX_EXPERIMENTAL=1`. Tests always see them.
//!
//! Hidden for now:
//! - Settings > Devices: LAN pairing and sync (not yet tested between two
//!   real devices), and its background sync service.
//! - Settings > Integrations and the Discord key row: Discord presence
//!   (Nitebox has no Discord application id yet).

use std::sync::OnceLock;

/// Whether experimental features are shown.
pub fn enabled() -> bool {
    if cfg!(any(test, feature = "experimental")) {
        return true;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("NITEBOX_EXPERIMENTAL").is_ok_and(|v| v == "1" || v == "true"))
}
