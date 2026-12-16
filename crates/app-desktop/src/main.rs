#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Desktop front-end: a TV-style home screen and a player overlay, with libmpv
//! video drawn underneath the Slint scene.
//!
//!   app-desktop [video-url-or-path]

mod art;
mod catalog;
mod focus;
mod home;
mod input;
mod perf;
mod session;
mod sources;

// The Android build (crates/app-android) uses this file as its crate root.
#[cfg(target_os = "android")]
#[path = "../../app-android/src/android.rs"]
mod android;

use home::{Home, HomeAction, Mode};
use input::Command;
use mp_core::player::{GlRenderer, Player};
use session::{Effect, Panel, Reported, Session};
use slint::{ModelRc, SharedString, VecModel};
use sources::{Event, Request};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

slint::include_modules!();

/// Big Buck Bunny trailer (c) Blender Foundation, CC BY 3.0.
const DEFAULT_VIDEO: &str = "https://download.blender.org/peach/trailer/trailer_1080p.mov";

/// Push the shared focus state to the window.
pub(crate) fn set_focus(ui: &AppWindow, scope: FocusScopeId, f: focus::Focus, active: bool) {
    let g = ui.global::<FocusState>();
    g.set_scope(scope);
    g.set_lane(f.lane as i32);
    g.set_col(f.col as i32);
    g.set_active(active);
}

struct App {
    ui: slint::Weak<AppWindow>,
    home: Home,
    player: Player,
    video_url: String,
    /// The URL waiting for mpv's render context (vo=libmpv needs it first).
    pending_url: Rc<RefCell<Option<String>>>,
    renderer_ready: Rc<Cell<bool>>,
    session: Option<Session>,
    /// Item playing, for artwork.
    playing_item: u32,
    last_tick: Instant,
    /// Network worker (none when running on the mock catalog).
    requests: Option<std::sync::mpsc::Sender<Request>>,
}

impl App {
    fn ui(&self) -> Option<AppWindow> {
        self.ui.upgrade()
    }

    fn command(&mut self, cmd: Command) -> bool {
        let Some(ui) = self.ui() else { return false };
        if let Some(s) = self.session.as_mut() {
            let (handled, fx) = s.command(cmd);
            self.apply(&ui, fx);
            self.render_player(&ui);
            return handled;
        }
        let (handled, action) = self.home.command(&ui, cmd);
        self.home_action(&ui, action);
        handled
    }

    fn hover(&mut self, scope: FocusScopeId, lane: usize, col: usize) {
        let Some(ui) = self.ui() else { return };
        match (scope, self.session.as_mut()) {
            (FocusScopeId::Home, None) => self.home.hover(&ui, lane, col),
            (FocusScopeId::Player, Some(s)) => s.hover(lane, col),
            (FocusScopeId::Panel, Some(s)) => s.hover_panel(lane),
            _ => return,
        }
        if self.session.is_some() {
            self.render_player(&ui);
        }
    }

    fn click(&mut self, scope: FocusScopeId, lane: usize, col: usize) {
        let Some(ui) = self.ui() else { return };
        match (scope, self.session.as_mut()) {
            (FocusScopeId::Home, None) => {
                let action = self.home.click(&ui, lane, col);
                self.home_action(&ui, action);
            }
            (FocusScopeId::Player, Some(s)) => {
                let fx = s.click(lane, col);
                self.apply(&ui, fx);
                self.render_player(&ui);
            }
            (FocusScopeId::Panel, Some(s)) => {
                let fx = s.click_panel(lane);
                self.apply(&ui, fx);
                self.render_player(&ui);
            }
            _ => {}
        }
    }

    /// Run a closure on the session, apply its effects and re-render.
    fn with_session(&mut self, f: impl FnOnce(&mut Session) -> Vec<Effect>) {
        let Some(ui) = self.ui() else { return };
        let Some(s) = self.session.as_mut() else {
            return;
        };
        let fx = f(s);
        self.apply(&ui, fx);
        self.render_player(&ui);
    }

    fn home_action(&mut self, ui: &AppWindow, action: HomeAction) {
        let (item, episode) = match action {
            HomeAction::None => return,
            HomeAction::Install => return self.install(ui),
            HomeAction::Play { item, episode } => (item, episode),
        };
        let Some(it) = self.home.item(item).cloned() else {
            return;
        };
        if let Some((type_, id)) = &it.source {
            // Stream resolving comes next; until then every item plays the test video.
            tracing::info!(%type_, %id, "play (stream resolving not wired yet: playing the test video)");
        }
        let episodes = catalog::episodes(&it);
        let index = episode
            .and_then(|(s, n)| episodes.iter().position(|e| e.season == s && e.number == n))
            .or((!episodes.is_empty()).then_some(0));
        let movie_line = format!(
            "Film · {} · {}",
            it.year,
            catalog::fmt_runtime(it.runtime_min)
        );
        let mock_duration = f64::from(it.runtime_min) * 60.0;
        self.session = Some(Session::new(
            it.title.to_owned(),
            movie_line,
            episodes,
            index,
            mock_duration,
        ));
        self.playing_item = item;
        self.last_tick = Instant::now();
        ui.set_player_open(true);
        self.load_video();
        self.render_player(ui);
        ui.window().request_redraw();
    }

    fn load_video(&self) {
        if self.renderer_ready.get() {
            if let Err(e) = self.player.load(&self.video_url) {
                tracing::error!("load {}: {e}", self.video_url);
            }
        } else {
            *self.pending_url.borrow_mut() = Some(self.video_url.clone());
        }
    }

    fn leave_player(&mut self, ui: &AppWindow) {
        self.session = None;
        if let Err(e) = self.player.stop() {
            tracing::warn!("stop: {e}");
        }
        self.pending_url.borrow_mut().take();
        ui.set_player_open(false);
        self.home.sync(ui);
    }

    fn apply(&mut self, ui: &AppWindow, fx: Vec<Effect>) {
        for e in fx {
            let r = match e {
                Effect::SetPaused(p) => self.player.set_paused(p),
                Effect::SeekTo(t) => self.player.seek_absolute(t),
                Effect::SetVolume(v) => self.player.set_volume(v),
                Effect::SetMute(m) => self.player.set_mute(m),
                Effect::SetSpeed(s) => self.player.set_speed(s),
                Effect::SetFullscreen(f) => {
                    ui.window().set_fullscreen(f);
                    Ok(())
                }
                Effect::Restart => {
                    // Mock "next episode": the same trailer again.
                    self.load_video();
                    Ok(())
                }
                Effect::Leave => {
                    self.leave_player(ui);
                    Ok(())
                }
            };
            // Seeks and property sets fail harmlessly while nothing is loaded.
            if let Err(e) = r {
                tracing::debug!("{e}");
            }
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64();
        self.last_tick = now;
        let Some(ui) = self.ui() else { return };
        if self.session.is_none() {
            return;
        }
        let p = &self.player;
        let reported = p.property_f64("duration").map(|duration| Reported {
            position: p.property_f64("time-pos").unwrap_or(0.0),
            duration,
            paused: p.is_paused(),
            buffered: p.property_f64("demuxer-cache-time"),
            eof: p.property_string("eof-reached").is_some_and(|v| v == "yes"),
        });
        if let Some(s) = self.session.as_mut() {
            let fx = s.tick(dt, reported);
            self.apply(&ui, fx);
        }
        self.render_player(&ui);
    }

    /// Install the add-on whose manifest URL is in the empty-state field.
    fn install(&mut self, ui: &AppWindow) {
        let Some(tx) = &self.requests else { return };
        if ui.get_install_busy() {
            return;
        }
        let url = ui.get_install_url().trim().to_owned();
        let looks_ok = url.starts_with("https://") || url.starts_with("http://");
        if !looks_ok {
            ui.set_install_error(true);
            ui.set_install_message(
                "Enter the add-on's manifest URL, starting with https://".into(),
            );
            return;
        }
        ui.set_install_error(false);
        ui.set_install_busy(true);
        ui.set_install_message("Fetching the manifest…".into());
        let _ = tx.send(Request::Install(url));
    }

    /// Apply one event from the network worker.
    fn source_event(&mut self, ui: &AppWindow, ev: Event) {
        match ev {
            Event::NoAddons => {
                ui.set_install_busy(false);
                self.home.set_mode(ui, Mode::Empty);
            }
            Event::Home(catalog) => {
                ui.set_install_busy(false);
                ui.set_install_message(SharedString::new());
                self.home.set_catalog(ui, catalog);
            }
            Event::LoadFailed(why) => {
                tracing::warn!("home: {why}");
                ui.set_install_busy(false);
                ui.set_install_error(true);
                ui.set_install_message(format!("Couldn't load catalogs: {why}").into());
                self.home.set_mode(ui, Mode::Empty);
            }
            Event::Installed { name } => {
                ui.set_install_message(format!("Installed {name}. Loading its catalogs…").into());
                ui.set_install_url(SharedString::new());
            }
            Event::InstallFailed(why) => {
                ui.set_install_busy(false);
                ui.set_install_error(true);
                ui.set_install_message(format!("Couldn't install that add-on: {why}").into());
            }
            Event::Poster { item, image } => self.home.add_poster(item, image),
            Event::Backdrop { item, image } => self.home.add_backdrop(ui, item, image),
        }
    }

    fn stats(&self, s: &Session) -> Vec<StatLine> {
        let p = &self.player;
        let real = s.real;
        let get = |name: &str| if real { p.property_string(name) } else { None };
        let res = match (get("width"), get("height")) {
            (Some(w), Some(h)) => format!("{w}×{h}"),
            _ => "3840×2160 (mock)".into(),
        };
        let fps = get("estimated-vf-fps")
            .and_then(|f| f.parse::<f64>().ok())
            .map_or_else(|| "23.976 (mock)".into(), |f| format!("{f:.3}"));
        let codec = get("video-codec").unwrap_or_else(|| "HEVC Main 10 (mock)".into());
        let hwdec = get("hwdec-current").unwrap_or_else(|| {
            if real {
                "no".into()
            } else {
                "d3d11va (mock)".into()
            }
        });
        let dropped = get("frame-drop-count").unwrap_or_else(|| "0 (mock)".into());
        let bitrate = get("video-bitrate")
            .and_then(|b| b.parse::<f64>().ok())
            .map_or_else(
                || "18.4 Mb/s (mock)".into(),
                |b| format!("{:.1} Mb/s", b / 1e6),
            );
        let audio = &session::AUDIO_TRACKS[s.audio];
        [
            ("Resolution", res),
            ("Frame rate", fps),
            ("Video codec", codec),
            ("Hardware dec.", hwdec),
            ("Dropped", dropped),
            ("Bitrate", bitrate),
            ("Audio", format!("{} · {}", audio.label, audio.detail)),
            ("Speed", session::speed_label(session::SPEEDS[s.speed])),
        ]
        .into_iter()
        .map(|(l, v)| StatLine {
            label: l.into(),
            value: v.into(),
        })
        .collect()
    }

    fn render_player(&self, ui: &AppWindow) {
        let Some(s) = self.session.as_ref() else {
            return;
        };
        let art = &self.home.art;
        let thumb = art
            .thumb
            .get(&self.playing_item)
            .cloned()
            .unwrap_or_default();
        let episode_line = match s.current_episode() {
            Some(e) => format!("S{} · E{} · {}", e.season, e.number, e.title),
            None => s.movie_line.clone(),
        };
        let (next_title, next_line) = match s.next_episode() {
            Some(e) => (
                e.title.clone(),
                format!("S{} · E{} · {}", e.season, e.number, s.title),
            ),
            None => (String::new(), String::new()),
        };
        let panel_title = match s.panel {
            Panel::None => "",
            Panel::Audio => "Audio",
            Panel::Subtitles => "Subtitles",
            Panel::Speed => "Playback speed",
        };
        let panel_items: Vec<PanelItem> = s
            .panel_items()
            .into_iter()
            .map(|(label, detail, selected)| PanelItem {
                label: label.into(),
                detail: detail.into(),
                selected,
            })
            .collect();
        let chapters: Vec<f32> = s.chapters().into_iter().map(|c| c as f32).collect();
        // Next-episode art: a neighbouring seed so it differs from the current one.
        let next_art = art
            .thumb
            .get(&(self.playing_item % 36 + 1))
            .cloned()
            .unwrap_or_default();
        let sub = &session::SUBTITLE_TRACKS[s.subtitles];
        let audio = &session::AUDIO_TRACKS[s.audio];

        ui.set_player(PlayerView {
            title: s.title.clone().into(),
            episode_line: episode_line.into(),
            has_episodes: s.has_episodes(),
            position: s.position as f32,
            duration: s.duration as f32,
            buffered: s.buffered as f32,
            chapters: ModelRc::new(VecModel::from(chapters)),
            paused: s.paused,
            volume: s.volume as f32,
            muted: s.muted,
            speed: session::SPEEDS[s.speed] as f32,
            show_skip_intro: s.skip_intro_visible(),
            show_next_card: s.next_card_visible(),
            next_title: next_title.into(),
            next_line: next_line.into(),
            next_art,
            next_remaining: (s.remaining() / session::NEXT_COUNTDOWN) as f32,
            next_seconds: s.remaining().ceil() as i32,
            stats_visible: s.stats,
            stats: ModelRc::new(VecModel::from(self.stats(s))),
            overlay_visible: s.overlay,
            fullscreen: s.fullscreen,
            panel: match s.panel {
                Panel::None => 0,
                Panel::Audio => 1,
                Panel::Subtitles => 2,
                Panel::Speed => 3,
            },
            panel_title: panel_title.into(),
            panel_items: ModelRc::new(VecModel::from(panel_items)),
            subtitle_label: SharedString::from(sub.label),
            audio_label: SharedString::from(audio.label),
            preview_art: thumb,
        });

        if s.panel != Panel::None {
            set_focus(
                ui,
                FocusScopeId::Panel,
                s.panel_focus.focus().unwrap_or_default(),
                true,
            );
        } else {
            set_focus(
                ui,
                FocusScopeId::Player,
                s.focus.focus().unwrap_or_default(),
                s.focus_active && s.overlay,
            );
        }
    }
}

// `pub(crate)`: the Android build (crates/app-android) includes this file as
// a module and calls `main` from its `android_main`.
pub(crate) fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    // The video is drawn with OpenGL, so require Slint's OpenGL renderer.
    // (On Android the platform is set up by `android_main` instead: Skia on
    // OpenGL ES.)
    #[cfg(not(target_os = "android"))]
    slint::BackendSelector::new()
        .renderer_name("femtovg".into())
        .require_opengl()
        .select()?;

    let _core = mp_core::Core::new();
    let ui = AppWindow::new()?;
    let player = Player::new()?;
    let renderer: Rc<RefCell<Option<GlRenderer>>> = Rc::default();
    let pending_url: Rc<RefCell<Option<String>>> = Rc::default();
    let renderer_ready: Rc<Cell<bool>> = Rc::default();

    // `--mock` (or MP_MOCK_CATALOG=1) shows the built-in mock catalog with
    // generated art instead of add-on catalogs: a development fallback.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mock = args.iter().any(|a| a == "--mock")
        || std::env::var("MP_MOCK_CATALOG").is_ok_and(|v| v == "1");
    let video_url = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .cloned()
        .unwrap_or_else(|| DEFAULT_VIDEO.to_owned());

    // Dev aid for screenshots and testing: MP_WINDOW_SIZE=1920x1080.
    if let Some((w, h)) = std::env::var("MP_WINDOW_SIZE").ok().and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
    }) {
        ui.window().set_size(slint::PhysicalSize::new(w, h));
    }

    let (mut home, requests, events, backdrops) = if mock {
        let started = Instant::now();
        let catalog = catalog::mock();
        let art = home::ArtSet::generate(&catalog);
        tracing::info!("mock catalog: generated artwork in {:?}", started.elapsed());
        let home = Home::new(catalog, art);
        let backdrops = home::ArtSet::spawn_backdrops(home.backdrop_order());
        (home, None, None, Some(backdrops))
    } else {
        tracing::info!(data_dir = %sources::data_dir().display(), "loading add-ons");
        let (tx, rx) = sources::spawn(|| {});
        let _ = tx.send(Request::LoadHome);
        (
            Home::placeholder(Mode::Loading, tx.clone()),
            Some(tx),
            Some(rx),
            None,
        )
    };
    home.install(&ui);
    // Dev aid for automated UI tests: pre-fill the add-on URL field.
    if let Ok(url) = std::env::var("MP_PREFILL_ADDON_URL") {
        ui.set_install_url(url.into());
    }

    let app = Rc::new(RefCell::new(App {
        ui: ui.as_weak(),
        home,
        player: player.clone(),
        video_url,
        pending_url: pending_url.clone(),
        renderer_ready: renderer_ready.clone(),
        session: None,
        playing_item: 0,
        last_tick: Instant::now(),
        requests,
    }));

    {
        let weak = ui.as_weak();
        let player = player.clone();
        let renderer = renderer.clone();
        ui.window()
            .set_rendering_notifier(move |state, api| match state {
                slint::RenderingState::RenderingSetup => {
                    let slint::GraphicsAPI::NativeOpenGL { get_proc_address } = api else {
                        tracing::error!("renderer is not OpenGL; video disabled");
                        return;
                    };
                    let weak = weak.clone();
                    let on_update = move || {
                        let weak = weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade()
                                && ui.get_player_open()
                            {
                                ui.window().request_redraw();
                            }
                        });
                    };
                    match player.create_gl_renderer(get_proc_address, on_update) {
                        Ok(r) => {
                            *renderer.borrow_mut() = Some(r);
                            renderer_ready.set(true);
                            if let Some(url) = pending_url.borrow_mut().take()
                                && let Err(e) = player.load(&url)
                            {
                                tracing::error!("load {url}: {e}");
                            }
                        }
                        Err(e) => tracing::error!("mpv render context: {e}"),
                    }
                }
                slint::RenderingState::BeforeRendering => {
                    perf::frame_begin();
                    // Only draw video while the player is open; the home screen
                    // is opaque and would cover it anyway.
                    if let (Some(r), Some(ui)) = (renderer.borrow().as_ref(), weak.upgrade())
                        && ui.get_player_open()
                    {
                        let size = ui.window().size();
                        if let Err(e) = r.render(size.width, size.height) {
                            tracing::warn!("render: {e}");
                        }
                    }
                }
                slint::RenderingState::AfterRendering => {
                    perf::frame_end();
                    if let Some(r) = renderer.borrow().as_ref() {
                        r.report_swap();
                    }
                }
                slint::RenderingState::RenderingTeardown => {
                    renderer.borrow_mut().take();
                    renderer_ready.set(false);
                }
                _ => {}
            })?;
    }

    // Input: keyboard (and, later, gamepad) commands, hover and click.
    {
        let a = app.clone();
        ui.on_key(move |k| {
            a.try_borrow_mut()
                .is_ok_and(|mut a| a.command(Command::from(k)))
        });
    }
    {
        let focus = ui.global::<FocusState>();
        let a = app.clone();
        focus.on_hover(move |scope, lane, col| {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.hover(scope, lane.max(0) as usize, col.max(0) as usize);
            }
        });
        let a = app.clone();
        focus.on_activate(move |scope, lane, col| {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.click(scope, lane.max(0) as usize, col.max(0) as usize);
            }
        });
    }
    {
        let hb = ui.global::<HomeBridge>();
        let a = app.clone();
        hb.on_field_key(move |k| {
            a.try_borrow_mut()
                .is_ok_and(|mut a| a.command(Command::from(k)))
        });
        let a = app.clone();
        hb.on_install(move || {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
            {
                a.install(&ui);
            }
        });
    }
    {
        let a = app.clone();
        let steps = RefCell::new(home::WheelSteps::default());
        ui.global::<HomeBridge>().on_wheel(move |delta| {
            let dir = steps.borrow_mut().push(delta, Instant::now());
            if dir != 0
                && let Ok(mut a) = a.try_borrow_mut()
            {
                a.command(if dir > 0 { Command::Down } else { Command::Up });
            }
        });
    }
    {
        let pb = ui.global::<PlayerBridge>();
        let a = app.clone();
        pb.on_activity(move || {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.with_session(|s| {
                    s.activity();
                    Vec::new()
                });
            }
        });
        let a = app.clone();
        pb.on_seek_to(move |t| {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.with_session(|s| s.seek_to(f64::from(t)));
            }
        });
        let a = app.clone();
        pb.on_set_volume(move |v| {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.with_session(|s| s.set_volume(f64::from(v)));
            }
        });
        let a = app.clone();
        pb.on_surface_clicked(move || {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.with_session(Session::surface_click);
            }
        });
        let a = app.clone();
        pb.on_surface_double_clicked(move || {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.with_session(Session::surface_double_click);
            }
        });
        let a = app.clone();
        pb.on_scrubbing(move |on| {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.with_session(|s| {
                    s.set_scrubbing(on);
                    Vec::new()
                });
            }
        });
    }

    // Player clock: polls mpv (or runs the mock clock) and refreshes the overlay.
    let tick_timer = slint::Timer::default();
    {
        let a = app.clone();
        tick_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(100),
            move || {
                if let Ok(mut a) = a.try_borrow_mut() {
                    a.tick();
                }
            },
        );
    }

    // Artwork and catalogs arrive from worker threads.
    let worker_timer = slint::Timer::default();
    {
        let a = app.clone();
        worker_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(40),
            move || {
                let Ok(mut a) = a.try_borrow_mut() else {
                    return;
                };
                let Some(ui) = a.ui() else { return };
                if let Some(rx) = &backdrops {
                    while let Ok((id, buf)) = rx.try_recv() {
                        a.home.add_backdrop(&ui, id, buf);
                    }
                }
                if let Some(rx) = &events {
                    // Bounded per tick so a burst of posters never stalls a frame.
                    for ev in rx.try_iter().take(24) {
                        a.source_event(&ui, ev);
                    }
                }
            },
        );
    }

    let _perf_timer = perf::init();
    ui.run()?;
    Ok(())
}
