//! Phones: the touch layout's tab bar and the Android phone hooks
//! (rotation, brightness, picture-in-picture, background playback).
//!
//! The phone layout is only switched on when the app runs on an Android
//! phone or tablet (not a TV), so none of this touches the PC or TV apps.
//! On a PC, `NITEBOX_PHONE=1` shows the phone layout for development.

#[cfg(target_os = "android")]
use crate::PhoneBridge;
use crate::{App, AppWindow, home};
#[cfg(target_os = "android")]
use slint::ComponentHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static PHONE: AtomicBool = AtomicBool::new(false);

/// Running with the phone layout.
pub fn phone() -> bool {
    PHONE.load(Ordering::Relaxed)
}

/// Decide once at startup: an Android device with a touchscreen that is not
/// a TV.
pub fn detect() -> bool {
    #[cfg(target_os = "android")]
    let on = crate::android::is_phone();
    #[cfg(not(target_os = "android"))]
    let on = std::env::var("NITEBOX_PHONE").is_ok_and(|v| v == "1");
    PHONE.store(on, Ordering::Relaxed);
    on
}

/// What the phone hooks last asked of Android, so each is only sent on a
/// change.
#[derive(Debug, Default)]
pub struct PhoneState {
    last: Option<Instant>,
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    orientation: Option<i32>,
    /// The player set its own screen brightness (a swipe).
    pub brightness_set: bool,
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    auto_pip: Option<bool>,
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    service: Option<(String, bool)>,
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pip_checked: bool,
    /// The video was in the floating window the last time the app was on
    /// screen (closing that window stops the app: playback pauses).
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub was_pip: bool,
}

/// Tabs of ui/phone/parts.slint's PhoneTabBar.
const TAB_HOME: i32 = 0;
const TAB_DISCOVER: i32 = 1;
const TAB_SEARCH: i32 = 2;
const TAB_WATCHLIST: i32 = 3;
const TAB_SETTINGS: i32 = 4;

/// android.content.pm.ActivityInfo.SCREEN_ORIENTATION_*.
#[cfg(target_os = "android")]
mod orient {
    pub const UNSPECIFIED: i32 = -1;
    pub const SENSOR_LANDSCAPE: i32 = 6;
    pub const USER_PORTRAIT: i32 = 12;
}

impl App {
    /// A tap on the phone's bottom tab bar.
    pub(crate) fn phone_tab(&mut self, ui: &AppWindow, tab: i32) {
        if self.session.is_some() {
            return;
        }
        if self.menu.is_some() {
            self.close_menu(ui);
        }
        if self.detail.is_some() {
            self.detail_back.clear();
            self.close_detail(ui);
        }
        if self.surprise_open {
            self.close_surprise(ui);
        }
        if tab == TAB_SEARCH {
            if self.settings.is_some() {
                self.close_settings(ui);
            }
            self.open_search(ui);
            return;
        }
        if self.search.is_some() {
            self.close_search(ui);
        }
        if tab != TAB_SETTINGS && self.settings.is_some() {
            self.close_settings(ui);
        }
        if tab != TAB_DISCOVER && self.discover.is_some() {
            self.close_discover(ui);
        }
        match tab {
            TAB_HOME => {
                let a = self.home.click(ui, home::NAV_LANE, 0);
                self.home_action(ui, a);
            }
            TAB_DISCOVER if self.discover.is_none() => {
                let a = self.home.click(ui, home::NAV_LANE, home::TAB_DISCOVER);
                self.home_action(ui, a);
            }
            TAB_WATCHLIST => {
                let a = self.home.click(ui, home::NAV_LANE, home::TAB_WATCHLIST);
                self.home_action(ui, a);
            }
            TAB_SETTINGS if self.settings.is_none() => self.open_settings(ui),
            _ => {}
        }
    }

    /// From the app tick: keep Android in step with what is on screen.
    pub(crate) fn phone_tick(&mut self, ui: &AppWindow) {
        if !phone() {
            return;
        }
        let now = Instant::now();
        if self
            .phone
            .last
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(250))
        {
            return;
        }
        self.phone.last = Some(now);
        #[cfg(target_os = "android")]
        self.phone_android(ui);
        #[cfg(not(target_os = "android"))]
        let _ = ui;
    }

    #[cfg(target_os = "android")]
    fn phone_android(&mut self, ui: &AppWindow) {
        use crate::android::{self, exo};
        let background = android::background_for().is_some();
        let playing = self.session.is_some();
        if playing && !self.phone.pip_checked {
            self.phone.pip_checked = true;
            ui.global::<PhoneBridge>()
                .set_pip_supported(exo::pip_supported());
        }
        let in_pip = !background && exo::in_pip();
        if !background {
            self.phone.was_pip = playing && in_pip;
        }
        // Browsing stays upright on phones (tablets turn freely); the
        // player turns sideways.
        if !background && !in_pip {
            let want = if playing {
                Some(orient::SENSOR_LANDSCAPE)
            } else {
                match exo::smallest_width_dp() {
                    0 => None,
                    w if w < 600 => Some(orient::USER_PORTRAIT),
                    _ => Some(orient::UNSPECIFIED),
                }
            };
            if want.is_some() && want != self.phone.orientation {
                self.phone.orientation = want;
                if let Some(o) = want {
                    exo::set_orientation(o);
                }
            }
        }
        if !playing && self.phone.brightness_set {
            self.phone.brightness_set = false;
            exo::set_brightness(-1.0);
        }
        // Leaving the app mid-video (Android 12+) shrinks it to a floating
        // window.
        let auto = self.session.as_ref().is_some_and(|s| !s.paused);
        if self.phone.auto_pip != Some(auto) && ui.global::<PhoneBridge>().get_pip_supported() {
            self.phone.auto_pip = Some(auto);
            exo::set_auto_pip(auto, 16.0 / 9.0);
        }
        // Background playback: a notification keeps the app alive.
        let want = self
            .session
            .as_ref()
            .filter(|_| self.prefs.background_audio)
            .map(|s| (s.title.clone(), s.paused));
        if want != self.phone.service {
            match &want {
                Some((title, paused)) => exo::start_playback(title, *paused),
                None => exo::stop_playback(),
            }
            self.phone.service = want;
        }
        if exo::take_toggle() && self.session.is_some() {
            self.with_session(crate::session::Session::toggle_play);
        }
    }
}
