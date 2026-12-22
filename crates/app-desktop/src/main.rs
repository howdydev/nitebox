#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Desktop front-end: a TV-style home screen and a player overlay, with libmpv
//! video drawn underneath the Slint scene.
//!
//!   app-desktop [video-url-or-path]

mod accounts;
mod art;
mod builtin;
mod catalog;
mod cloud;
mod crash;
mod detail;
mod discord;
mod discover;
mod engine;
mod experimental;
mod extras;
mod focus;
mod gamepad;
#[cfg(not(target_os = "android"))]
mod gltex;
mod glyphs;
mod home;
mod input;
mod langs;
mod links;
mod local;
mod menu;
mod modal_tick;
mod models;
mod perf;
mod phone;
mod playback;
mod profiles;
mod reviews;
mod search;
mod seek_preview;
mod sentry;
mod services;
mod session;
mod settings_page;
mod skipfind;
mod sources;
mod subcues;
mod surprise;
#[cfg(windows)]
mod trailer_web;
mod upcoming;
mod update;

// The Android build (crates/app-android) uses this file as its crate root.
#[cfg(target_os = "android")]
#[path = "../../app-android/src/android.rs"]
mod android;

use detail::{Detail, DetailAction, Load};
use discover::{Discover, DiscoverAction, PanelButton};
use home::{Home, HomeAction, Mode};
use input::Command;
use menu::{Menu, MenuAction, MenuOutcome, MenuState};
use mp_core::player::{GlRenderer, LoadOptions, Player, TrackInfo, TrackKind};
use mp_core::subtitles::Language;
use playback::EpisodePick;
use profiles::{ProfilePage, ProfilesAction};
use search::{Search, SearchAction, Status};
use seek_preview::SeekPreviews;
use services::Services;
use session::{Effect, Panel, Reported, Session};
use slint::{Model, ModelRc, SharedString, VecModel};
use sources::{Event, Request};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};
use surprise::{Surprise, SurpriseAction};

slint::include_modules!();

/// `--mock` only: Big Buck Bunny trailer (c) Blender Foundation, CC BY 3.0.
const DEFAULT_VIDEO: &str = "https://download.blender.org/peach/trailer/trailer_1080p.mov";

thread_local! {
    /// "Who's watching?" is open: pages under it keep their focus to
    /// themselves (a late Home load must not take the highlight).
    static PROFILES_OPEN: Cell<bool> = const { Cell::new(false) };
}

/// Push the shared focus state to the window.
pub(crate) fn set_focus(ui: &AppWindow, scope: FocusScopeId, f: focus::Focus, active: bool) {
    if scope != FocusScopeId::Profiles && PROFILES_OPEN.with(Cell::get) {
        return;
    }
    let g = ui.global::<FocusState>();
    g.set_scope(scope);
    g.set_lane(f.lane as i32);
    g.set_col(f.col as i32);
    g.set_active(active);
    if scope != FocusScopeId::Menu {
        g.set_base_scope(scope);
        g.set_base_lane(f.lane as i32);
        g.set_base_col(f.col as i32);
    }
}

/// A detail page to reopen: item, episode, progress.
type DetailReturn = (u32, Option<(u32, u32)>, Option<f32>);

struct App {
    /// The entry dialog last shown in Settings (its field clears on change).
    entry_dialog: Option<String>,
    ui: slint::Weak<AppWindow>,
    home: Home,
    player: engine::Engine,
    /// Development only: the video the `--mock` catalog plays (or a URL
    /// given on the command line). Normal runs have none: every title plays
    /// through its add-on sources.
    video_url: Option<String>,
    /// What the player is showing now.
    current_url: String,
    /// The URL waiting for mpv's render context (vo=libmpv needs it first).
    pending_url: Rc<RefCell<Option<String>>>,
    renderer_ready: Rc<Cell<bool>>,
    /// Why mpv's render context couldn't be made, if it couldn't.
    render_error: Rc<RefCell<Option<String>>>,
    /// When the current URL was handed to mpv; cleared once it reports a
    /// duration. Used to explain a stream that never starts.
    load_started: Option<Instant>,
    session: Option<Session>,
    /// Item playing, for artwork.
    playing_item: u32,
    /// YouTube id of the trailer whose streams are being looked up.
    trailer_pending: Option<String>,
    /// YouTube page of the trailer playing ("Open on YouTube").
    trailer_watch: Option<String>,
    /// Windows: the trailer in YouTube's embedded player.
    #[cfg(windows)]
    trailer_web: Option<trailer_web::TrailerWeb>,
    last_tick: Instant,
    /// Network worker (none when running on the mock catalog).
    requests: Option<std::sync::mpsc::Sender<Request>>,
    services: Services,
    /// Playback worker.
    play: std::sync::mpsc::Sender<playback::Request>,
    /// Current play request; older events are ignored.
    play_gen: u64,
    /// Subtitles to add once the loaded file reports in.
    pending_subs: Vec<playback::SubtitleFile>,
    /// mpv reported the file loaded since the last `load`.
    loaded: bool,
    last_progress: Instant,
    last_tracks: Instant,
    /// Track and chapter counts last seen, to refresh on change.
    track_sig: (usize, usize),
    /// The settings screen, while open.
    settings: Option<settings_page::SettingsPage>,
    /// Online subtitle search already asked for this file.
    subs_searched: bool,
    /// Pause state last reported to the playback worker.
    last_paused: Option<bool>,
    accounts: std::sync::mpsc::Sender<accounts::Request>,
    /// The Nitebox cloud account (idle in Guest mode).
    cloud: std::sync::mpsc::Sender<cloud::Request>,
    /// The QR code shown in the pairing dialog (its text and image).
    qr: Option<(String, slint::Image)>,
    /// Discord Rich Presence, and the application id it uses.
    discord: discord::Discord,
    discord_id: Option<String>,
    /// Settings read on every player tick (copied when they change).
    prefs: Prefs,
    /// The window was minimised at the last tick.
    was_minimized: bool,
    /// Phones: what the phone hooks last asked of Android.
    phone: phone::PhoneState,
    /// Android: closing after a long time in the background.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    closing: bool,
    /// The window was fullscreen at the last tick.
    last_full: Option<bool>,
    /// Window geometry to go back to after picture-in-picture.
    pip_restore: Option<PipRestore>,
    /// The detail page, over the home screen.
    detail: Option<Detail>,
    /// Episode thumbnails for the detail page, by episode index.
    detail_thumbs: HashMap<usize, slint::Image>,
    thumbs_requested: HashSet<usize>,
    /// Logo, cast photos, trailer and similar-title art for the detail page.
    extras_art: HashMap<sources::ArtSlot, slint::Image>,
    /// Detail pages to return to (opened through "More like this").
    detail_back: Vec<DetailReturn>,
    /// The profile whose library is open.
    active_library: String,
    /// Show "Who's watching?" at start (with 2+ profiles).
    ask_profile: bool,
    /// "Who's watching?" and the profile editor, over everything but the
    /// player.
    profiles: Option<ProfilePage>,
    profile_tiles: Rc<VecModel<ProfileTile>>,
    /// The context menu, over everything but the player.
    menu: Option<Menu>,
    /// Discover / See all, over the home screen (under the detail page).
    discover: Option<Discover>,
    discover_cards: Rc<VecModel<CardData>>,
    /// The source picker's rows (SourceList.rows), and which title,
    /// sources version and row count they hold.
    picker_rows: Rc<VecModel<StreamData>>,
    /// The pointer is hidden (playing, controls hidden).
    cursor_hidden: bool,
    picker_key: ((u32, u64), usize),
    /// Full meta for the title selected in Discover (cast, trailer...).
    discover_meta: Option<(u32, Box<mp_core::addons::MetaItem>)>,
    /// The search screen, over home and under the detail page.
    search: Option<Search>,
    /// Bumped for every search request; older results are dropped.
    search_gen: u64,
    /// Search result posters by URL.
    search_art: HashMap<String, slint::Image>,
    /// Recent searches, kept while the search screen is closed.
    recents: Option<mp_search::RecentSearches>,
    /// Seek bar preview frames for the stream playing.
    previews: SeekPreviews,
    /// Update worker, and the last thing it reported.
    updates: std::sync::mpsc::Sender<update::Request>,
    update_status: update::Status,
    /// Crash reports from earlier runs not looked at yet, and their folder.
    crash_dir: std::path::PathBuf,
    crash_new: Vec<crash::Report>,
    /// The notice in the corner (crash report or update), if any.
    notice: Option<Notice>,
    /// The new-episode reminder's text, and when it hides by itself.
    episode_notice: (String, String),
    episode_notice_until: Option<Instant>,
    /// "Surprise me", and whether it is open. Kept while closed so the reel
    /// carries on from where it stopped.
    surprise: Surprise,
    surprise_open: bool,
    surprise_cards: Rc<VecModel<CardData>>,
    /// The pick's trailer (YouTube id), once its details are in.
    surprise_trailer: Option<(u32, String)>,
}

/// A non-blocking notice shown over the home screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Notice {
    Crash,
    Update,
    /// New episodes of followed shows aired (hides by itself).
    Episode,
}

impl App {
    fn ui(&self) -> Option<AppWindow> {
        self.ui.upgrade()
    }

    /// A key, gamepad or remote command. After it is handled, pages scroll
    /// the focused element into view (see `FocusState.key-seq`).
    fn command(&mut self, cmd: Command) -> bool {
        if let (Some(d), Some(ui)) = (self.discover.as_mut(), self.ui.upgrade()) {
            d.cols = ui.get_discover_cols().max(1) as usize;
        }
        #[cfg(target_os = "android")]
        if cmd != Command::Back {
            android::cancel_exit_prompt();
        }
        let handled = self.command_inner(cmd);
        if let Some(ui) = self.ui() {
            let g = ui.global::<FocusState>();
            g.set_pointer_mode(false);
            g.set_key_seq(g.get_key_seq().wrapping_add(1));
        }
        handled
    }

    fn command_inner(&mut self, cmd: Command) -> bool {
        let Some(ui) = self.ui() else { return false };
        if cmd == Command::Back && TRAILER_POPUP && self.session.as_ref().is_some_and(|s| s.trailer)
        {
            self.leave_player(&ui);
            return true;
        }
        // TV: a trailer that can't play here; OK opens the YouTube app.
        if cfg!(target_os = "android")
            && cmd == Command::Activate
            && self.trailer_pending.is_none()
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.trailer && s.status_error && !s.real)
            && let Some(url) = self.trailer_watch.clone()
        {
            self.leave_player(&ui);
            open_url(&url);
            return true;
        }
        if let Some(s) = self.session.as_mut() {
            let (handled, fx) = s.command(cmd);
            self.apply(&ui, fx);
            self.render_player(&ui);
            return handled;
        }
        // F11 (and F) outside the player: the window, like the nav button.
        if cmd == Command::Fullscreen {
            toggle_fullscreen(&ui);
            return true;
        }
        if let Some(p) = self.profiles.as_mut() {
            let ps = self.services.settings().profiles;
            let (handled, action) = p.command(cmd, &ps);
            self.profiles_action(&ui, action);
            return handled;
        }
        if let Some(p) = self.settings.as_mut() {
            let (handled, actions) = p.command(cmd);
            self.settings_actions(&ui, actions);
            return handled;
        }
        if let Some(m) = self.menu.as_mut() {
            let out = m.command(cmd);
            self.menu_outcome(&ui, out);
            return true;
        }
        if self.surprise_open {
            let (handled, action) = self.surprise.command(cmd);
            self.surprise_action(&ui, action);
            return handled;
        }
        if let Some(d) = self.detail.as_mut() {
            let (handled, action) = d.command(cmd);
            self.detail_action(&ui, action);
            self.render_detail(&ui);
            return handled;
        }
        if let Some(s) = self.search.as_mut() {
            let (handled, action) = s.command(cmd);
            self.search_action(&ui, action);
            return handled;
        }
        if let Some(d) = self.discover.as_mut() {
            let (handled, action) = d.command(cmd);
            let more = d.near_end();
            self.discover_action(&ui, action);
            if more {
                self.discover_load(&ui);
            }
            self.render_discover(&ui);
            return handled;
        }
        #[cfg(target_os = "android")]
        if cmd == Command::Back && self.home.at_top() {
            android::back_on_home();
            return true;
        }
        let (handled, action) = self.home.command(&ui, cmd);
        self.home_action(&ui, action);
        handled
    }

    fn hover(&mut self, scope: FocusScopeId, lane: usize, col: usize) {
        let Some(ui) = self.ui() else { return };
        ui.global::<FocusState>().set_pointer_mode(true);
        if let Some(p) = self.profiles.as_mut().filter(|_| self.session.is_none()) {
            if scope == FocusScopeId::Profiles && p.hover(lane, col) {
                self.render_profiles(&ui);
            }
            return;
        }
        if let Some(p) = self.settings.as_mut().filter(|_| self.session.is_none()) {
            if scope == FocusScopeId::Settings {
                p.hover(lane, col);
                self.render_settings(&ui);
            }
            return;
        }
        if self.session.is_none() {
            match scope {
                FocusScopeId::Menu => {
                    if let Some(m) = self.menu.as_mut() {
                        m.hover(lane);
                        self.render_menu(&ui);
                    }
                }
                _ if self.menu.is_some() => {}
                FocusScopeId::Surprise if self.surprise_open => {
                    if self.surprise.hover(lane, col) {
                        self.render_surprise(&ui);
                    }
                }
                _ if self.surprise_open => {}
                FocusScopeId::Detail => {
                    if let Some(d) = self.detail.as_mut() {
                        d.hover(lane, col);
                        self.render_detail(&ui);
                    }
                }
                FocusScopeId::Search if self.detail.is_none() => {
                    if let Some(s) = self.search.as_mut()
                        && s.hover(lane, col)
                    {
                        self.render_search(&ui);
                    }
                }
                FocusScopeId::Discover if self.detail.is_none() => {
                    if let Some(d) = self.discover.as_mut() {
                        d.hover(lane, col);
                        self.render_discover(&ui);
                    }
                }
                FocusScopeId::Home
                    if self.detail.is_none()
                        && self.discover.is_none()
                        && self.search.is_none() =>
                {
                    self.home.hover(&ui, lane, col)
                }
                _ => {}
            }
            return;
        }
        match (scope, self.session.as_mut()) {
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
        if let Some(p) = self.profiles.as_mut().filter(|_| self.session.is_none()) {
            if scope == FocusScopeId::Profiles {
                let ps = self.services.settings().profiles;
                let action = p.click(lane, col, &ps);
                self.profiles_action(&ui, action);
            }
            return;
        }
        if let Some(p) = self.settings.as_mut().filter(|_| self.session.is_none()) {
            if scope == FocusScopeId::Settings {
                let actions = p.click(lane, col);
                self.settings_actions(&ui, actions);
            }
            return;
        }
        if self.session.is_none() {
            match scope {
                FocusScopeId::Menu => {
                    if let Some(m) = self.menu.as_mut() {
                        let out = m.click(lane);
                        self.menu_outcome(&ui, out);
                    }
                }
                // A click outside the menu only closes it.
                _ if self.menu.is_some() => self.close_menu(&ui),
                FocusScopeId::Surprise if self.surprise_open => {
                    let action = self.surprise.click(lane, col);
                    self.surprise_action(&ui, action);
                }
                _ if self.surprise_open => {}
                FocusScopeId::Detail => {
                    if let Some(d) = self.detail.as_mut() {
                        let action = d.click(lane, col);
                        self.detail_action(&ui, action);
                        self.render_detail(&ui);
                    }
                }
                FocusScopeId::Search if self.detail.is_none() => {
                    if let Some(s) = self.search.as_mut() {
                        let action = s.click(lane, col);
                        self.search_action(&ui, action);
                    }
                }
                FocusScopeId::Discover if self.detail.is_none() => {
                    if let Some(d) = self.discover.as_mut() {
                        let action = d.click(lane, col);
                        self.discover_action(&ui, action);
                        self.render_discover(&ui);
                    }
                }
                FocusScopeId::Home
                    if self.detail.is_none()
                        && self.discover.is_none()
                        && self.search.is_none() =>
                {
                    let action = self.home.click(&ui, lane, col);
                    self.home_action(&ui, action);
                }
                _ => {}
            }
            return;
        }
        match (scope, self.session.as_mut()) {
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

    /// Right-click on an element.
    fn context(&mut self, scope: FocusScopeId, lane: usize, col: usize) {
        let Some(ui) = self.ui() else { return };
        if self.session.is_some() || self.surprise_open || self.profiles.is_some() {
            return;
        }
        if self.menu.is_some() {
            self.close_menu(&ui);
        }
        if scope == FocusScopeId::Search && self.detail.is_none() {
            if let Some(s) = self.search.as_mut() {
                let action = s.context(lane, col);
                self.search_action(&ui, action);
            }
            return;
        }
        if scope == FocusScopeId::Detail {
            if let Some(d) = self.detail.as_mut() {
                let action = d.context(lane, col);
                self.detail_action(&ui, action);
                self.render_detail(&ui);
            }
            return;
        }
        if scope == FocusScopeId::Discover && self.detail.is_none() {
            let id = self
                .discover
                .as_ref()
                .and_then(|d| d.items.get(col).copied());
            if let Some(id) = id {
                let progress = self.home.progress_of(id, None);
                self.open_menu(&ui, id, None, progress, true);
            }
            return;
        }
        if scope == FocusScopeId::Home
            && self.detail.is_none()
            && self.discover.is_none()
            && self.search.is_none()
        {
            let action = self.home.context(&ui, lane, col);
            self.home_action(&ui, action);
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
        match action {
            HomeAction::None => {}
            HomeAction::Discover {
                source,
                title,
                genre,
            } => self.open_discover(ui, source, title, genre),
            HomeAction::Search => {
                self.open_search(ui);
            }
            HomeAction::Surprise => self.open_surprise(ui),
            HomeAction::Settings => self.open_settings(ui),
            HomeAction::Profiles => self.open_profiles(ui),
            HomeAction::Fullscreen => toggle_fullscreen(ui),
            HomeAction::Play { item, episode } => self.choose_source(ui, item, episode),
            HomeAction::Details {
                item,
                episode,
                progress,
            } => self.open_detail(ui, item, episode, progress),
            HomeAction::Menu {
                item,
                episode,
                progress,
                at_pointer,
            } => self.open_menu(ui, item, episode, progress, at_pointer),
        }
    }

    /// Start playback. Add-on titles go through the playback worker (sources,
    /// debrid, torrents). `url`: a stream picked directly.
    /// `episodes`: the episode list when the detail page has a real one.
    fn play(
        &mut self,
        ui: &AppWindow,
        item: u32,
        episode: Option<(u32, u32)>,
        url: Option<String>,
        episodes: Option<Vec<catalog::Episode>>,
        prefer: Option<detail::StreamRow>,
    ) {
        let Some(it) = self.home.item(item).cloned() else {
            return;
        };
        if url.is_none() && self.open_collection(ui, &it) {
            return;
        }
        // A series without a chosen episode: pick one on its page first.
        if url.is_none() && episode.is_none() && matches!(it.kind, catalog::Kind::Series { .. }) {
            self.open_detail(ui, item, None, None);
            return;
        }
        if let Some((type_, id)) = it.source.clone() {
            return self.open_live(ui, item, &it, type_, id, episode, prefer);
        }
        self.current_url = match url.or_else(|| self.video_url.clone()) {
            Some(u) => u,
            None => {
                // Never fall back to a sample video in a normal run.
                tracing::warn!(title = %it.title, "title has no add-on source: nothing to play");
                let mut session =
                    Session::new(it.title.to_owned(), String::new(), Vec::new(), None, 0.0);
                session.live = true;
                session.set_options(self.session_options());
                session.set_status(
                    Some(
                        "No source for this title. Install a stream add-on in Settings > Add-ons."
                            .into(),
                    ),
                    true,
                );
                self.session = Some(session);
                self.playing_item = item;
                ui.set_player_open(true);
                self.render_player(ui);
                return;
            }
        };
        let episodes = episodes.unwrap_or_else(|| catalog::episodes(&it));
        let index = episode
            .and_then(|(s, n)| episodes.iter().position(|e| e.season == s && e.number == n))
            .or((!episodes.is_empty()).then_some(0));
        let movie_line = format!(
            "Film · {} · {}",
            it.year,
            catalog::fmt_runtime(it.runtime_min)
        );
        let mock_duration = f64::from(it.runtime_min) * 60.0;
        let mut session = Session::new(
            it.title.to_owned(),
            movie_line,
            episodes,
            index,
            mock_duration,
        );
        session.set_options(self.session_options());
        self.session = Some(session);
        self.playing_item = item;
        self.last_tick = Instant::now();
        ui.set_player_open(true);
        self.load_video();
        // Keyed by URL for now; a stable title + source key would let
        // expiring debrid links share one cache.
        self.previews.open(ui, &self.current_url, &self.current_url);
        self.render_player(ui);
        ui.window().request_redraw();
    }

    /// Play an add-on item: the playback worker finds and resolves a source.
    #[allow(clippy::too_many_arguments)]
    fn open_live(
        &mut self,
        ui: &AppWindow,
        item: u32,
        it: &catalog::Item,
        type_: String,
        id: String,
        episode: Option<(u32, u32)>,
        prefer: Option<detail::StreamRow>,
    ) {
        let line = match it.kind {
            catalog::Kind::Movie => it.meta_line(),
            catalog::Kind::Series { .. } => "Series".to_owned(),
        };
        let mut session = Session::new(it.title.to_owned(), line, Vec::new(), None, 0.0);
        session.live = true;
        session.duration = 0.0;
        session.set_options(self.session_options());
        session.set_status(Some("Finding sources…".into()), false);
        self.session = Some(session);
        self.playing_item = item;
        self.last_tick = Instant::now();
        self.play_gen += 1;
        let _ = self.play.send(playback::Request::Open {
            seq: self.play_gen,
            item: Box::new(playback::OpenItem {
                type_,
                id,
                name: it.title.clone(),
                poster: it.poster_url.clone(),
                background: it.backdrop_url.clone(),
                year: (it.year > 0).then(|| it.year.to_string()),
                episode: match episode {
                    Some((s, e)) => EpisodePick::Exact(s, e),
                    None => EpisodePick::Resume,
                },
                prefer: prefer.map(|r| playback::PreferStream {
                    addon: r.addon,
                    name: r.name,
                    detail: r.detail,
                }),
            }),
        });
        ui.set_player_open(true);
        self.render_player(ui);
        ui.window().request_redraw();
    }

    fn open_settings(&mut self, ui: &AppWindow) {
        use mp_core::settings::secrets::DebridService;
        let svc = &self.services;
        let mut signed_in = std::collections::HashMap::new();
        let targets = DebridService::ALL
            .into_iter()
            .map(accounts::Target::Debrid)
            .chain([accounts::Target::Trakt]);
        for t in targets {
            if svc.accounts.is_signed_in(t.account()).unwrap_or(false) {
                signed_in.insert(t, None);
            }
        }
        let mut page = settings_page::SettingsPage::new(svc.settings(), signed_in);
        page.trakt_available = svc.app_config().trakt().is_some();
        page.discord_available = self.discord_id.is_some();
        page.data_dir = svc.paths.data_dir.display().to_string();
        page.update = self.update_status.clone();
        page.crash_count = crash::count(&self.crash_dir);
        page.crash_new = self.crash_new.len();
        page.crash_text = crash_text(&self.crash_dir, &self.crash_new);
        page.persistent = svc.accounts_persistent;
        page.account = svc.account();
        page.torrent_compiled_in = mp_core::torrent::TorrentEngine::is_compiled_in();
        page.addons = Self::addon_views();
        page.keys_set = settings_page::ApiKey::ALL
            .into_iter()
            .filter(|&k| {
                use settings_page::ApiKey as K;
                let stored = svc
                    .store
                    .get(&k.store_key())
                    .ok()
                    .flatten()
                    .is_some_and(|v| !v.trim().is_empty());
                stored
                    || match k {
                        K::TraktId => svc.config.trakt.client_id.is_some(),
                        K::TraktSecret => svc.config.trakt.client_secret.is_some(),
                        K::OpenSubtitles => svc.config.opensubtitles_api_key().is_some(),
                        K::Tmdb => std::env::var("MP_TMDB_KEY").is_ok(),
                        K::Omdb => std::env::var("MP_OMDB_KEY").is_ok(),
                        K::MdbList => std::env::var("MP_MDBLIST_KEY").is_ok(),
                        K::Fanart => std::env::var("MP_FANART_KEY").is_ok(),
                        K::DiscordApp => svc.discord_client_id().is_some(),
                    }
            })
            .collect();
        page.debrid_name = svc
            .debrid_service()
            .map(|d| services::kind_of(d).display_name().to_owned());
        self.settings = Some(page);
        ui.set_settings_open(true);
        self.render_settings(ui);
    }

    fn close_settings(&mut self, ui: &AppWindow) {
        if self.settings.take().is_some_and(|p| p.dialog.is_some()) {
            let _ = self.accounts.send(accounts::Request::Cancel);
        }
        if self.entry_dialog.take().is_some() {
            hide_keyboard();
        }
        ui.set_settings_open(false);
        ui.set_settings_key(SharedString::new());
        self.home.sync(ui);
    }

    fn settings_actions(&mut self, ui: &AppWindow, actions: Vec<settings_page::Action>) {
        use settings_page::{AccountAction as A, Action};
        let mut queue: std::collections::VecDeque<Action> = actions.into();
        while let Some(a) = queue.pop_front() {
            match a {
                Action::Close => return self.close_settings(ui),
                Action::Save { engine } => {
                    let Some(p) = self.settings.as_ref() else {
                        continue;
                    };
                    let new = p.settings.clone();
                    self.services.update_settings(|s| *s = new.clone());
                    apply_player_settings(&self.player, &new);
                    self.prefs = Prefs::of(&new);
                    if let Some(s) = self.session.as_mut()
                        && (s.adjust.night != new.playback.night_mode
                            || s.adjust.dialogue != new.playback.dialogue_boost)
                    {
                        s.adjust.night = new.playback.night_mode;
                        s.adjust.dialogue = new.playback.dialogue_boost;
                        let _ = self.player.set_string(
                            "af",
                            &session::audio_filters(
                                new.playback.night_mode,
                                new.playback.dialogue_boost,
                            ),
                        );
                    }
                    if engine {
                        let _ = self.play.send(playback::Request::Reconfigure);
                    }
                    // The look (Settings > Appearance) changes at once.
                    render_profile_badge(ui, &self.services);
                }
                Action::Profile(a) => {
                    use settings_page::ProfileAction as P;
                    match a {
                        P::Switch(id) => self.switch_profile(ui, &id),
                        P::Refresh => self.profile_changed(ui),
                        P::Delete(id) => {
                            use mp_core::settings::settings::MAIN_PROFILE;
                            if self.services.library.is_some()
                                && self.active_library != MAIN_PROFILE
                                && self.active_library == id
                            {
                                self.switch_profile(ui, MAIN_PROFILE);
                            }
                            self.delete_profile_files(&id);
                            render_profile_badge(ui, &self.services);
                        }
                    }
                }
                Action::Account(a) => {
                    let r = match a {
                        A::Start(t) => accounts::Request::Start(t),
                        A::ApiKey(t, k) => accounts::Request::ApiKey(t, k),
                        A::SignOut(t) => accounts::Request::SignOut(t),
                        A::Cancel => accounts::Request::Cancel,
                    };
                    let _ = self.accounts.send(r);
                }
                Action::CloudAccount(r) => {
                    let _ = self.cloud.send(r);
                }
                Action::SaveKey(k, value) => {
                    let store = &self.services.store;
                    // A new Trakt app: the old one's secret doesn't fit it.
                    if k == settings_page::ApiKey::TraktId
                        && store.get(&k.store_key()).ok().flatten().as_deref() != Some(&value)
                    {
                        let secret = settings_page::ApiKey::TraktSecret;
                        let _ = store.delete(&secret.store_key());
                        if let Some(p) = self.settings.as_mut() {
                            p.keys_set.remove(&secret);
                        }
                    }
                    let r = if value.is_empty() {
                        store.delete(&k.store_key())
                    } else {
                        store.set(&k.store_key(), &value)
                    };
                    if let Some(p) = self.settings.as_mut() {
                        queue.extend(p.key_saved(
                            k,
                            !value.is_empty(),
                            r.err().map(|e| e.to_string()),
                        ));
                    }
                    // Keys apply without a restart: Trakt and OpenSubtitles
                    // through the playback worker, metadata on the next
                    // detail page, Discord here.
                    self.discord_id = self.services.discord_client_id();
                    let _ = self.play.send(playback::Request::Reconfigure);
                }
                Action::Addon(a) => self.addon_action(a),
                Action::Local(a) => self.local_action(a),
                Action::Update(u) => self.update_action(u),
                Action::Crash(c) => self.crash_action(c),
                Action::OpenUrl(url) => open_url(&url),
                Action::Cloud(c) => {
                    use settings_page::CloudAction as C;
                    match c {
                        C::List => {
                            let _ = self.play.send(playback::Request::CloudList);
                        }
                        C::Files(item) => {
                            let _ = self
                                .play
                                .send(playback::Request::CloudFiles(Box::new(item)));
                        }
                        C::Play(item, file) => {
                            let title = file
                                .name
                                .rsplit('/')
                                .next()
                                .unwrap_or(&file.name)
                                .to_owned();
                            self.open_link(ui, title, playback::LinkSource::Cloud { item, file });
                        }
                        C::Link(link) => {
                            let title = link.title();
                            self.open_link(ui, title, playback::LinkSource::Link(link));
                        }
                    }
                }
            }
        }
        self.render_settings(ui);
    }

    fn update_action(&mut self, a: settings_page::UpdateAction) {
        use settings_page::UpdateAction as U;
        match a {
            U::Check => {
                self.update_status = update::Status::Checking;
                let _ = self.updates.send(update::Request::Check { quiet: false });
            }
            U::Install => {
                if let update::Status::Available(r) = &self.update_status {
                    let _ = self.updates.send(update::Request::Install(r.clone()));
                    self.update_status = update::Status::Downloading(0, r.size);
                }
            }
            U::OpenPage => {
                if let update::Status::Available(r) = &self.update_status
                    && r.page.starts_with("https://")
                {
                    open_url(&r.page);
                }
            }
        }
        if let Some(p) = self.settings.as_mut() {
            p.update = self.update_status.clone();
        }
    }

    fn crash_action(&mut self, a: settings_page::CrashAction) {
        use settings_page::CrashAction as C;
        match a {
            C::Report => {
                if let Some(r) = self.crash_new.first() {
                    open_url(&crash::issue_url(r));
                }
            }
            C::OpenFolder => {
                let _ = std::fs::create_dir_all(&self.crash_dir);
                open_folder(&self.crash_dir);
            }
            C::Send => {
                if let Some(r) = crash::latest(&self.crash_dir) {
                    crash::send(r.text);
                }
                return;
            }
            C::Dismiss => {
                crash::mark_seen(&self.crash_new);
                self.crash_new.clear();
                if self.notice == Some(Notice::Crash) {
                    self.notice = None;
                }
            }
        }
        if let Some(p) = self.settings.as_mut() {
            p.crash_new = self.crash_new.len();
            p.crash_text = crash_text(&self.crash_dir, &self.crash_new);
            p.crash_count = crash::count(&self.crash_dir);
        }
        if let Some(ui) = self.ui() {
            self.render_notice(&ui);
        }
    }

    /// The update worker reported in.
    fn update_event(&mut self, ui: &AppWindow, status: update::Status) {
        if matches!(status, update::Status::Available(_))
            && self.notice.is_none()
            && !cfg!(target_os = "android")
        {
            self.notice = Some(Notice::Update);
        }
        let installing = status == update::Status::Installing;
        self.update_status = status;
        if let Some(p) = self.settings.as_mut() {
            p.update = self.update_status.clone();
            self.render_settings(ui);
        }
        self.render_notice(ui);
        // Android shows its own installer over the app instead.
        if installing && !cfg!(target_os = "android") {
            // The installer replaces the files and starts Nitebox again.
            tracing::info!("closing for the update");
            let _ = slint::quit_event_loop();
        }
    }

    /// The mpv `af` list for the session's (else the saved) night mode and
    /// dialogue boost.
    fn audio_filters(&self) -> String {
        match &self.session {
            Some(s) => session::audio_filters(s.adjust.night, s.adjust.dialogue),
            None => {
                let p = &self.services.settings().playback;
                session::audio_filters(p.night_mode, p.dialogue_boost)
            }
        }
    }

    /// The series playing now (its add-on id), not for trailers or films.
    fn playing_show(&self) -> Option<String> {
        let s = self.session.as_ref()?;
        if s.trailer {
            return None;
        }
        let item = self.home.item(self.playing_item)?;
        match (&item.kind, &item.source) {
            (catalog::Kind::Series { .. }, Some((_, id))) => Some(id.clone()),
            _ => None,
        }
    }

    /// Before a file loads: the languages remembered for this show, else the
    /// ones from Settings (undoing the last show's).
    fn apply_show_languages(&self) {
        let remembered = self.playing_show().and_then(|id| {
            let lib = self.services.library.as_ref()?;
            let (a, s) = show_languages_kv(&id);
            let prefs = ShowLanguages {
                audio: lib.kv_get(&a).ok().flatten(),
                subtitles: lib.kv_get(&s).ok().flatten(),
            };
            (prefs != ShowLanguages::default()).then_some(prefs)
        });
        for (k, v) in language_opts(&self.services.settings(), remembered.as_ref()) {
            if let Err(e) = self.player.set_string(k, &v) {
                tracing::debug!("mpv {k}={v}: {e}");
            }
        }
    }

    /// The user picked an audio (`audio`) or subtitle track while watching a
    /// series: remember its language for the show's next episodes.
    fn remember_show_language(&self, audio: bool, track: Option<i64>) {
        let Some(id) = self.playing_show() else {
            return;
        };
        let Some(lib) = self.services.library.as_ref() else {
            return;
        };
        let lang = match track {
            None if !audio => Some("off".to_owned()),
            None => None,
            Some(t) => self
                .player
                .tracks()
                .into_iter()
                .find(|x| {
                    x.id == t
                        && x.kind
                            == if audio {
                                TrackKind::Audio
                            } else {
                                TrackKind::Subtitle
                            }
                })
                .and_then(|x| x.lang)
                .map(|l| l.trim().to_lowercase())
                .filter(|l| !l.is_empty() && l != "und"),
        };
        let Some(lang) = lang else { return };
        let (a, s) = show_languages_kv(&id);
        if let Err(e) = lib.kv_set(if audio { &a } else { &s }, &lang) {
            tracing::warn!("show languages: {e}");
        }
    }

    /// After the calendar loads: a corner notice when episodes of followed
    /// shows aired since the last reminder (once per day's episodes).
    fn episode_reminder(&mut self, ui: &AppWindow, entries: &[upcoming::CalendarEntry]) {
        let Some(lib) = self.services.library.as_ref() else {
            return;
        };
        let today = upcoming::today();
        let last = lib
            .kv_get(upcoming::REMINDED_KV)
            .ok()
            .flatten()
            .and_then(|v| v.parse::<i64>().ok());
        // First run: only what aired today, not the whole past week.
        let last = last.unwrap_or(today - 1);
        if last >= today {
            return;
        }
        let reminder = upcoming::reminder(entries, last, today);
        if let Err(e) = lib.kv_set(upcoming::REMINDED_KV, &today.to_string()) {
            tracing::warn!("calendar reminder: {e}");
        }
        let Some((title, body)) = reminder else {
            return;
        };
        if !self.services.settings().playback.new_episode_reminders
            || self.notice.is_some()
            || self.session.is_some()
        {
            return;
        }
        self.episode_notice = (title, body);
        self.episode_notice_until = Some(Instant::now() + Duration::from_secs(15));
        self.notice = Some(Notice::Episode);
        self.render_notice(ui);
    }

    /// Show (or hide) the corner notice.
    fn render_notice(&self, ui: &AppWindow) {
        let (title, body, buttons): (String, String, &[&str]) = match self.notice {
            Some(Notice::Crash) => (
                "Nitebox closed unexpectedly".into(),
                "A crash report was saved on this computer. Nothing is sent unless you choose to."
                    .into(),
                &["Report", "Details", "Dismiss"],
            ),
            Some(Notice::Update) => match &self.update_status {
                update::Status::Available(r) => (
                    format!("Nitebox {} is available", r.version),
                    "Update now, or later from Settings > About.".into(),
                    &["Update now", "What's new", "Later"],
                ),
                s @ (update::Status::Downloading(..) | update::Status::Installing) => {
                    ("Updating Nitebox".into(), s.describe(), &["Hide"])
                }
                update::Status::Failed(e) => ("Update failed".into(), e.clone(), &["Close"]),
                _ => (String::new(), String::new(), &[]),
            },
            Some(Notice::Episode) => (
                self.episode_notice.0.clone(),
                self.episode_notice.1.clone(),
                &["Calendar", "Dismiss"],
            ),
            None => (String::new(), String::new(), &[]),
        };
        ui.set_notice_open(!title.is_empty());
        ui.set_notice_title(title.into());
        ui.set_notice_body(body.into());
        ui.set_notice_buttons(models::keep(
            &ui.get_notice_buttons(),
            ModelRc::new(VecModel::from(
                buttons
                    .iter()
                    .map(|b| SharedString::from(*b))
                    .collect::<Vec<_>>(),
            )),
        ));
    }

    /// A button on the corner notice was clicked.
    fn notice_button(&mut self, ui: &AppWindow, i: usize) {
        use settings_page::{CrashAction as C, UpdateAction as U};
        let was = self.notice;
        match (was, i) {
            (Some(Notice::Crash), 0) => {
                self.crash_action(C::Report);
                self.crash_action(C::Dismiss);
            }
            (Some(Notice::Crash), 1) => {
                self.notice = None;
                self.open_about(ui, settings_page::AboutDialog::Crash);
            }
            (Some(Notice::Crash), _) => self.crash_action(C::Dismiss),
            (Some(Notice::Episode), 0) => {
                self.notice = None;
                self.episode_notice_until = None;
                if self.session.is_none() && self.settings.is_none() {
                    self.home.show_tab(ui, home::TAB_CALENDAR, false);
                }
            }
            (Some(Notice::Update), 0)
                if matches!(self.update_status, update::Status::Available(_)) =>
            {
                self.update_action(U::Install);
            }
            (Some(Notice::Update), 1)
                if matches!(self.update_status, update::Status::Available(_)) =>
            {
                self.update_action(U::OpenPage);
            }
            _ => self.notice = None,
        }
        // An update found while the crash notice was up comes next.
        if was == Some(Notice::Crash)
            && self.notice.is_none()
            && matches!(self.update_status, update::Status::Available(_))
        {
            self.notice = Some(Notice::Update);
        }
        self.render_notice(ui);
    }

    /// First launch: Settings > Accounts with the server setup.
    fn open_welcome(&mut self, ui: &AppWindow) {
        if self.settings.is_none() {
            self.open_settings(ui);
        }
        if let Some(p) = self.settings.as_mut() {
            let accounts = settings_page::Section::shown()
                .iter()
                .position(|&s| s == settings_page::Section::Accounts)
                .unwrap_or(0);
            p.select_section(accounts);
            p.sidebar = false;
            p.welcome_dialog();
        }
        self.render_settings(ui);
    }

    /// Open Settings > About with a prompt.
    fn open_about(&mut self, ui: &AppWindow, dialog: settings_page::AboutDialog) {
        if self.settings.is_none() {
            self.open_settings(ui);
        }
        if let Some(p) = self.settings.as_mut() {
            let about = settings_page::Section::shown()
                .iter()
                .position(|&s| s == settings_page::Section::About)
                .unwrap_or(0);
            p.select_section(about);
            p.sidebar = false;
            match dialog {
                settings_page::AboutDialog::Crash | settings_page::AboutDialog::CrashSent => {
                    p.show_crash_dialog()
                }
                settings_page::AboutDialog::Update => p.show_update_dialog(),
            }
        }
        self.render_settings(ui);
    }

    /// Play a YouTube trailer in the app's own player: find its streams
    /// first ("Loading trailer…" meanwhile). On PC it plays in a pop-up
    /// over the page; on TV full screen. Other screens (Surprise me) call
    /// this too.
    pub fn play_trailer(&mut self, ui: &AppWindow, title: String, youtube: String) {
        if self.session.is_some() {
            return;
        }
        let line = if title.is_empty() {
            String::new()
        } else {
            "Trailer".to_owned()
        };
        let name = if title.is_empty() {
            "Trailer".to_owned()
        } else {
            title
        };
        let mut session = Session::new(name, line, Vec::new(), None, 0.0);
        session.live = true;
        session.trailer = true;
        session.duration = 0.0;
        session.set_options(self.session_options());
        session.set_status(Some("Loading trailer…".into()), false);
        self.session = Some(session);
        self.last_tick = Instant::now();
        self.play_gen += 1;
        self.trailer_watch = Some(format!("https://www.youtube.com/watch?v={youtube}"));
        ui.global::<TrailerBridge>().set_open(TRAILER_POPUP);
        ui.global::<TrailerBridge>().set_web(false);
        // Windows: YouTube's embedded player (always allowed, unlike the
        // app's own lookup), else the lookup below.
        #[cfg(windows)]
        match trailer_web::TrailerWeb::open(ui, &youtube, &self.services.paths.data_dir) {
            Ok(w) => {
                self.trailer_web = Some(w);
                ui.global::<TrailerBridge>().set_web(true);
                ui.set_player_open(true);
                self.render_player(ui);
                return;
            }
            Err(e) => tracing::warn!("trailer web view: {e}"),
        }
        self.trailer_pending = Some(youtube.clone());
        match &self.requests {
            Some(tx) => {
                let _ = tx.send(Request::Trailer { youtube });
            }
            None => {
                self.trailer_pending = None;
                if let Some(s) = self.session.as_mut() {
                    s.set_status(Some("Couldn't play this trailer.".into()), true);
                }
            }
        }
        ui.set_player_open(true);
        self.render_player(ui);
        ui.window().request_redraw();
    }

    /// The trailer's streams are in (or not).
    fn trailer_ready(
        &mut self,
        ui: &AppWindow,
        youtube: String,
        result: Result<mp_meta::youtube::YouTubeStream, String>,
    ) {
        if self.trailer_pending.as_deref() != Some(youtube.as_str())
            || !self.session.as_ref().is_some_and(|s| s.trailer)
        {
            return;
        }
        self.trailer_pending = None;
        match result {
            Ok(st) => {
                if let Some(s) = self.session.as_mut() {
                    s.set_status(None, false);
                    s.new_video();
                }
                self.current_url = st.url.clone();
                self.load_url(
                    &st.url,
                    LoadOptions {
                        start: None,
                        http_headers: st.http_headers,
                        audio_file: st.audio,
                    },
                );
            }
            Err(e) => {
                let url = format!("https://www.youtube.com/watch?v={youtube}");
                // yt-dlp, if the user has it, can still play it in mpv.
                #[cfg(not(target_os = "android"))]
                if let Some(ytdlp) = mp_meta::find_ytdlp()
                    && let Some(mp_meta::TrailerPlan::Player { url, options }) =
                        mp_meta::plan_trailer(
                            &mp_meta::Trailer {
                                name: String::new(),
                                site: mp_meta::VideoSite::YouTube,
                                key: youtube.clone(),
                                kind: String::new(),
                                official: true,
                                language: None,
                            },
                            Some(&ytdlp),
                            1080,
                        )
                {
                    for (k, v) in options {
                        let _ = self.player.set_string(k, &v);
                    }
                    if let Some(s) = self.session.as_mut() {
                        s.set_status(None, false);
                        s.new_video();
                    }
                    self.current_url = url.clone();
                    self.load_url(&url, LoadOptions::default());
                    self.render_player(ui);
                    return;
                }
                // TV: the YouTube app only when the user asks (OK), never
                // on its own.
                if cfg!(target_os = "android") {
                    tracing::warn!("trailer {youtube}: {e}");
                    if let Some(s) = self.session.as_mut() {
                        s.set_status(
                            Some(
                                "This trailer can't play in Nitebox.\nPress OK to watch it in the YouTube app."
                                    .into(),
                            ),
                            true,
                        );
                    }
                    self.render_player(ui);
                    return;
                }
                let _ = &url;
                if let Some(s) = self.session.as_mut() {
                    s.set_status(
                        Some(format!("Couldn't play this trailer here.\n({e})")),
                        true,
                    );
                }
            }
        }
        self.render_player(ui);
    }

    /// A trailer the app can't play: the browser on PC, the YouTube app
    /// on TV.
    fn trailer_fallback(&mut self, ui: &AppWindow, url: &str) {
        if self.session.as_ref().is_some_and(|s| s.trailer) {
            self.leave_player(ui);
        }
        open_url(url);
    }

    /// Play a debrid file or a pasted link (over the settings screen).
    fn open_link(&mut self, ui: &AppWindow, title: String, source: playback::LinkSource) {
        let mut session = Session::new(title.clone(), "Link".into(), Vec::new(), None, 0.0);
        session.live = true;
        session.duration = 0.0;
        session.set_options(self.session_options());
        session.set_status(Some("Opening…".into()), false);
        self.session = Some(session);
        self.last_tick = Instant::now();
        self.play_gen += 1;
        let _ = self.play.send(playback::Request::OpenLink {
            seq: self.play_gen,
            title,
            source: Box::new(source),
        });
        ui.set_player_open(true);
        self.render_player(ui);
        ui.window().request_redraw();
    }

    /// Installed add-ons for the settings list.
    fn addon_views() -> Vec<settings_page::AddonView> {
        let Ok(mgr) =
            mp_core::addons::AddonManager::open(sources::data_dir(), reqwest::Client::new())
        else {
            return Vec::new();
        };
        mgr.addons()
            .iter()
            .map(|a| {
                let m = &a.manifest;
                let what: Vec<&str> = m.resources.iter().map(|r| r.name()).collect();
                settings_page::AddonView {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    detail: format!("v{} · {}", m.version, what.join(", ")),
                    enabled: a.enabled,
                }
            })
            .collect()
    }

    fn local_action(&mut self, a: settings_page::LocalAction) {
        use settings_page::LocalAction as L;
        let scan = |full: bool, requests: &Option<std::sync::mpsc::Sender<Request>>| {
            if let Some(tx) = requests {
                let _ = tx.send(Request::ScanLocal { full });
            }
        };
        match a {
            L::AddFolder(path) => match local::add_folder(&path) {
                Ok(_) => {
                    if let Some(p) = self.settings.as_mut() {
                        p.dialog = None;
                    }
                    scan(false, &self.requests);
                }
                Err(e) => {
                    if let Some(p) = self.settings.as_mut() {
                        p.local_failed(e);
                    }
                }
            },
            L::RemoveFolder(path) => {
                if let Err(e) = local::remove_folder(&path) {
                    tracing::warn!("local library: {e}");
                }
                scan(false, &self.requests);
            }
            L::Scan => scan(true, &self.requests),
        }
    }

    fn addon_action(&mut self, a: settings_page::AddonAction) {
        use settings_page::AddonAction as A;
        if let A::Install(url) = &a {
            if let Some(tx) = &self.requests {
                let _ = tx.send(Request::Install(url.clone()));
            }
            return;
        }
        let result = (|| {
            let mut mgr =
                mp_core::addons::AddonManager::open(sources::data_dir(), reqwest::Client::new())?;
            match &a {
                A::SetEnabled(id, on) => mgr.set_enabled(id, *on)?,
                A::Move(id, dir) => {
                    if let Some(i) = mgr.addons().iter().position(|x| x.id() == id) {
                        let to =
                            (i as i64 + i64::from(*dir)).clamp(0, mgr.addons().len() as i64 - 1);
                        mgr.move_to(id, to as usize)?;
                    }
                }
                A::Remove(id) => {
                    mgr.uninstall(id)?;
                }
                A::Install(_) => {}
            }
            Ok::<_, mp_core::addons::ManagerError>(())
        })();
        if let Err(e) = result {
            tracing::warn!("add-on change: {e}");
        }
        if let Some(p) = self.settings.as_mut() {
            p.set_addons(Self::addon_views());
            if let A::Move(id, _) = &a {
                p.focus_addon(id);
            }
        }
        if let Some(tx) = &self.requests {
            let _ = tx.send(Request::LoadHome);
        }
    }

    fn cloud_event(&mut self, ui: &AppWindow, ev: cloud::Event) {
        use cloud::Event as E;
        if let E::Synced(_) = ev {
            // Settings and add-ons may have changed on disk.
            self.services.reload_settings();
            let now = self.services.settings();
            apply_player_settings(&self.player, &now);
            self.prefs = Prefs::of(&now);
            let _ = self.play.send(playback::Request::Reconfigure);
            if let Some(p) = self.settings.as_mut() {
                p.settings = now;
                p.addons = Self::addon_views();
            }
            // The profile's look may have changed on another device.
            render_profile_badge(ui, &self.services);
        }
        if matches!(
            ev,
            E::Synced(_) | E::SignedIn | E::ShowRecovery(..) | E::StartedFresh(_) | E::ServerSet(_)
        ) && self.session.is_none()
            && let Some(tx) = &self.requests
        {
            // The library may have changed.
            let _ = tx.send(Request::LoadHome);
        }
        let account = self.services.account();
        let Some(p) = self.settings.as_mut() else {
            if let E::Failed(m) = ev {
                tracing::warn!("cloud: {m}");
            }
            return;
        };
        match ev {
            E::NeedRegister => {
                ui.set_settings_key(SharedString::new());
                p.cloud_need_register();
            }
            E::NeedRecovery => {
                ui.set_settings_key(SharedString::new());
                p.cloud_need_recovery();
            }
            E::ShowRecovery(key, created) => p.cloud_show_recovery(key, created, account),
            E::StartedFresh(key) => p.cloud_started_fresh(key, account),
            E::ResetCodeSent => {
                ui.set_settings_key(SharedString::new());
                p.cloud_reset_code_sent();
            }
            E::ResetBadCode(msg) => {
                ui.set_settings_key(SharedString::new());
                p.cloud_reset_bad_code(msg);
            }
            E::SignedIn => p.cloud_signed_in(account),
            E::Synced(msg) => {
                // "Sync sign-ins" may have turned on by itself.
                p.account = account;
                p.cloud_synced(msg);
            }
            E::SignedOut => p.cloud_signed_out(account),
            E::AccountDeleted => p.cloud_account_deleted(account),
            E::Failed(msg) => p.cloud_failed(msg),
            E::LinkCode(code) => p.cloud_link_code(code),
            E::LinkDone(name) => p.cloud_link_done(name),
            E::ServerSet(msg) => p.cloud_server_set(account, msg),
        }
        self.render_settings(ui);
    }

    fn account_event(&mut self, ui: &AppWindow, ev: accounts::Event) {
        use accounts::Event as E;
        let changed = matches!(ev, E::SignedIn { .. } | E::SignedOut { .. });
        if let Some(p) = self.settings.as_mut() {
            match ev {
                E::Code { target, url, code } => p.show_code(target, url, code),
                E::NeedsKey { target, url } => {
                    ui.set_settings_key(SharedString::new());
                    p.ask_key(target, url);
                }
                E::SignedIn { target, who } => p.signed_in(target, who),
                E::SignedOut { target } => tracing::info!("signed out of {}", target.name()),
                E::Failed { target, message } => p.failed(target, message),
            }
            self.render_settings(ui);
        }
        if changed {
            let _ = self.play.send(playback::Request::Reconfigure);
        }
    }

    /// The pairing QR code as an image (one pixel per module, drawn
    /// pixelated), cached by its text.
    fn qr_image(&self, text: &str) -> slint::Image {
        if text.is_empty() {
            return slint::Image::default();
        }
        if let Some((t, img)) = &self.qr
            && t == text
        {
            return img.clone();
        }
        let m = mp_pairing::QrMatrix::encode(text);
        let quiet = 2;
        let n = m.width + quiet * 2;
        let mut buf = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(n as u32, n as u32);
        for (i, px) in buf.make_mut_slice().iter_mut().enumerate() {
            let (x, y) = (i % n, i / n);
            let dark = x >= quiet
                && y >= quiet
                && x - quiet < m.width
                && y - quiet < m.width
                && m.is_dark(x - quiet, y - quiet);
            let v = if dark { 0 } else { 255 };
            *px = slint::Rgb8Pixel { r: v, g: v, b: v };
        }
        slint::Image::from_rgb8(buf)
    }

    fn render_settings(&mut self, ui: &AppWindow) {
        // A different (or no) entry dialog starts with an empty field, so
        // one step's text (an email) never carries into the next (a password).
        let entry = self
            .settings
            .as_ref()
            .and_then(|p| p.dialog.as_ref())
            .filter(|d| d.key_entry)
            .map(|d| {
                (
                    d.title.clone(),
                    d.cloud,
                    d.api_key,
                    d.link_entry,
                    d.addon.is_some(),
                )
            })
            .map(|k| format!("{k:?}"));
        if entry != self.entry_dialog {
            ui.set_settings_key(SharedString::new());
            // TV: the field (and its focus) went away; the keyboard doesn't
            // go with it on its own.
            if self.entry_dialog.is_some() {
                hide_keyboard();
            }
            self.entry_dialog = entry;
        }
        if let Some(t) = self
            .settings
            .as_ref()
            .and_then(|p| p.dialog.as_ref())
            .map(|d| d.qr_text.clone())
            .filter(|t| !t.is_empty())
            && self.qr.as_ref().is_none_or(|(old, _)| *old != t)
        {
            let img = self.qr_image(&t);
            self.qr = Some((t, img));
        }
        if let Some(p) = self.settings.as_mut() {
            p.local_folders = local::folders();
            p.local_status = local::status();
        }
        let Some(p) = self.settings.as_ref() else {
            return;
        };
        let mut sections = 0;
        let rows: Vec<SettingRow> = p
            .views()
            .into_iter()
            .zip(p.swatches())
            .map(|(r, (swatch_kind, swatch))| SettingRow {
                swatch_kind,
                swatch,
                sections: {
                    sections += i32::from(!r.section.is_empty());
                    sections
                },
                section: r.section.into(),
                label: r.label.into(),
                value: r.value.into(),
                detail: r.detail.into(),
                kind: r.kind,
                on: r.on,
            })
            .collect();
        ui.set_setting_rows(models::keep(
            &ui.get_setting_rows(),
            ModelRc::new(VecModel::from(rows)),
        ));
        ui.set_settings_focus(p.focus as i32);
        let sections: Vec<SettingSection> = settings_page::Section::shown()
            .iter()
            .map(|s| SettingSection {
                label: s.name().into(),
                icon: s.icon().into(),
            })
            .collect();
        ui.set_settings_sections(models::keep(
            &ui.get_settings_sections(),
            ModelRc::new(VecModel::from(sections)),
        ));
        ui.set_settings_section(
            settings_page::Section::shown()
                .iter()
                .position(|&s| s == p.section)
                .unwrap_or(0) as i32,
        );
        ui.set_settings_heading(p.heading().into());
        let d = p.dialog.clone().unwrap_or_default();
        ui.set_settings_dialog(SettingsDialog {
            open: p.dialog.is_some(),
            title: d.title.into(),
            body: d.body.into(),
            code: d.code.into(),
            url: d.url.into(),
            key_entry: d.key_entry,
            busy: d.busy,
            error: d.error,
            plain_entry: d.plain_entry,
            submit_label: if d.link_entry {
                "Play"
            } else if d.addon.is_some() {
                "Install"
            } else if let Some(step) = d.cloud {
                use settings_page::CloudStep as S;
                match step {
                    S::Password => "Sign in",
                    S::ConfirmPassword => "Create account",
                    S::ResetConfirm => "Set password",
                    S::ServerCode => "Connect",
                    _ => "Continue",
                }
            } else {
                "Save"
            }
            .into(),
            has_qr: !d.qr_text.is_empty(),
            qr: self.qr_image(&d.qr_text),
            buttons: models::keep(
                &ui.get_settings_dialog().buttons,
                ModelRc::new(VecModel::from(
                    d.buttons.iter().map(SharedString::from).collect::<Vec<_>>(),
                )),
            ),
            button: d.button as i32,
            welcome: d.welcome,
            notes: ModelRc::new(VecModel::from(
                d.notes.iter().map(SharedString::from).collect::<Vec<_>>(),
            )),
        });
        ui.set_settings_persistent(p.persistent);
        ui.set_settings_title(p.title().into());
        let f = if p.sidebar && p.files.is_none() {
            focus::Focus::new(p.sidebar_focus, 1)
        } else {
            focus::Focus::new(p.focus, 0)
        };
        set_focus(ui, FocusScopeId::Settings, f, p.dialog.is_none());
    }

    /// Session behaviour from the settings.
    fn session_options(&self) -> session::Options {
        use mp_core::settings::settings::SkipMode as S;
        let p = self.services.settings().playback;
        let mode = |m: S| match m {
            S::Ask => session::SkipMode::Ask,
            S::Auto => session::SkipMode::Auto,
            S::Off => session::SkipMode::Off,
        };
        session::Options {
            seek_step: f64::from(p.seek_step_secs),
            skip_intro: mode(p.skip_intro),
            skip_recap: mode(p.skip_recap),
            next_episode_prompt: p.next_episode_prompt,
            autoplay_next: p.autoplay_next,
            countdown: f64::from(p.autoplay_countdown_secs),
            night_mode: p.night_mode,
            dialogue_boost: p.dialogue_boost,
            sub_size_pct: settings_page::sub_size_pct(
                self.services.settings().subtitles.style.font_size,
            ),
        }
    }

    fn load_video(&mut self) {
        let url = self.current_url.clone();
        self.load_url(&url, LoadOptions::default());
    }

    fn load_url(&mut self, url: &str, opts: LoadOptions) {
        // mpv keeps speed, delays, zoom etc. between files: make it match
        // what this session shows (defaults for a new title).
        if let Some(s) = &self.session {
            for e in s.player_props() {
                let r = match e {
                    Effect::SetSpeed(v) => self.player.set_speed(v),
                    Effect::SetProp(k, v) => self.player.set_string(k, &v),
                    _ => Ok(()),
                };
                if let Err(e) = r {
                    tracing::debug!("{e}");
                }
            }
            let af = session::audio_filters(s.adjust.night, s.adjust.dialogue);
            if let Err(e) = self.player.set_string("af", &af) {
                tracing::debug!("{e}");
            }
        }
        self.apply_show_languages();
        self.loaded = false;
        self.load_started = Some(Instant::now());
        self.subs_searched = false;
        self.last_paused = None;
        self.track_sig = (usize::MAX, usize::MAX);
        #[cfg(target_os = "android")]
        self.player.choose(
            self.services.settings().playback.android_player
                == mp_core::settings::settings::AndroidPlayer::Exo,
        );
        if self.renderer_ready.get() || self.player.is_exo() {
            if let Err(e) = self.player.load_with(url, &opts) {
                tracing::error!("load {url}: {e}");
            }
        } else {
            // vo=libmpv needs the render context first; set the options now.
            let _ = self
                .player
                .set_string("start", opts.start.as_deref().unwrap_or("none"));
            let _ = self
                .player
                .set_string("http-header-fields", &opts.http_headers);
            let _ = self.player.set_audio_file(opts.audio_file.as_deref());
            *self.pending_url.borrow_mut() = Some(url.to_owned());
        }
    }

    /// Enter or leave picture-in-picture: a small, frameless, always-on-top
    /// window in the bottom-right corner of the screen. The frame, topmost
    /// flag and minimum size follow `PlayerView.pip` in app.slint; the size
    /// change waits a moment so the smaller minimum size applies first.
    fn set_pip(&mut self, ui: &AppWindow, on: bool) {
        // Android apps fill the screen: no picture-in-picture window.
        #[cfg(target_os = "android")]
        if on {
            return;
        }
        let w = ui.window();
        if on {
            if self.pip_restore.is_none() {
                self.pip_restore = Some(PipRestore {
                    position: w.position(),
                    size: w.size(),
                    maximized: w.is_maximized(),
                    fullscreen: w.is_fullscreen(),
                });
            }
            if w.is_fullscreen() {
                set_fullscreen(ui, false);
            }
            w.set_maximized(false);
        }
        let restore = if on { None } else { self.pip_restore.take() };
        if !on && restore.is_none() {
            return;
        }
        let scale = w.scale_factor();
        modal_tick::set_pip(
            on,
            (PIP_MIN_WIDTH * scale) as i32,
            (PIP_MAX_WIDTH * scale) as i32,
        );
        if !on {
            // Remember where the mini window was, for next time.
            let g = PipGeometry {
                x: w.position().x,
                y: w.position().y,
                width: w.size().width,
            };
            if g.width > 0 {
                g.save();
            }
        }
        let weak = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(120), move || {
            let Some(ui) = weak.upgrade() else { return };
            let w = ui.window();
            match restore {
                // Android has no windows to place: picture-in-picture is a
                // desktop feature.
                #[cfg(target_os = "android")]
                None => {}
                #[cfg(not(target_os = "android"))]
                None => {
                    use slint::winit_030::WinitWindowAccessor;
                    let (min, max) = (PIP_MIN_WIDTH * scale, PIP_MAX_WIDTH * scale);
                    let saved = PipGeometry::load();
                    let width = saved
                        .map_or(PIP_WIDTH * scale, |g| g.width as f32)
                        .clamp(min, max)
                        .round() as u32;
                    let size =
                        slint::PhysicalSize::new(width, (width as f32 * 9.0 / 16.0).round() as u32);
                    let corner = w
                        .with_winit_window(|ww| {
                            // The saved spot, if it is still on a screen.
                            let on_screen = saved.filter(|g| {
                                ww.available_monitors().any(|m| {
                                    let (p, sz) = (m.position(), m.size());
                                    g.x >= p.x
                                        && g.y >= p.y
                                        && g.x < p.x + sz.width as i32 - 40
                                        && g.y < p.y + sz.height as i32 - 40
                                })
                            });
                            if let Some(g) = on_screen {
                                return Some(slint::PhysicalPosition::new(g.x, g.y));
                            }
                            ww.current_monitor().map(|m| {
                                let (p, sz) = (m.position(), m.size());
                                let margin = (24.0 * scale) as i32;
                                // Clear of a bottom taskbar.
                                let taskbar = (56.0 * scale) as i32;
                                slint::PhysicalPosition::new(
                                    p.x + sz.width as i32 - size.width as i32 - margin,
                                    p.y + sz.height as i32 - size.height as i32 - margin - taskbar,
                                )
                            })
                        })
                        .flatten();
                    w.set_size(size);
                    if let Some(p) = corner {
                        w.set_position(p);
                    }
                }
                Some(r) => {
                    if r.fullscreen {
                        set_fullscreen(&ui, true);
                    } else if r.maximized {
                        w.set_maximized(true);
                    } else {
                        w.set_size(r.size);
                        w.set_position(r.position);
                    }
                }
            }
        });
    }

    fn leave_player(&mut self, ui: &AppWindow) {
        let played = self
            .session
            .as_ref()
            .and_then(|s| s.current_episode())
            .map(|e| (e.season, e.number));
        if let Some(s) = &self.session
            && s.live
            && !s.trailer
        {
            if s.real {
                let _ = self.play.send(playback::Request::Progress {
                    position: s.position,
                    duration: s.duration,
                    paused: true,
                });
            }
            let _ = self.play.send(playback::Request::Stop);
            self.play_gen += 1;
            let _ = self.cloud.send(cloud::Request::SyncSoon);
        }
        self.session = None;
        if self.pip_restore.is_some() {
            self.set_pip(ui, false);
        }
        set_awake(false);
        #[cfg(not(target_os = "android"))]
        if std::mem::take(&mut self.cursor_hidden) {
            use slint::winit_030::WinitWindowAccessor;
            ui.window()
                .with_winit_window(|w| w.set_cursor_visible(true));
        }
        self.pending_subs.clear();
        if let Err(e) = self.player.stop() {
            tracing::warn!("stop: {e}");
        }
        self.pending_url.borrow_mut().take();
        self.previews.close(ui);
        self.trailer_watch = None;
        #[cfg(windows)]
        {
            self.trailer_web = None;
        }
        ui.global::<TrailerBridge>().set_open(false);
        ui.set_player_open(false);
        self.home.sync(ui);
        self.sync_top(ui);
        if let Some(d) = self.detail.as_mut() {
            // Refresh the picker: the source just used goes on top.
            d.after_playback(played);
            d.reload_streams();
            self.request_streams();
            self.render_detail(ui);
        }
    }

    // ---- detail page -------------------------------------------------------

    /// Play pressed outside the title page: add-on titles open the title
    /// page, where the episode and then the source are chosen (the source
    /// used last time is on top). The mock catalog plays right away.
    fn choose_source(&mut self, ui: &AppWindow, item: u32, episode: Option<(u32, u32)>) {
        let live = self.home.item(item).is_some_and(|it| it.source.is_some());
        if live {
            let progress = self.home.progress_of(item, episode);
            self.open_detail(ui, item, episode, progress);
        } else {
            self.play(ui, item, episode, None, None, None);
        }
    }

    fn open_detail(
        &mut self,
        ui: &AppWindow,
        item: u32,
        episode: Option<(u32, u32)>,
        progress: Option<f32>,
    ) {
        let Some(it) = self.home.item(item).cloned() else {
            return;
        };
        if self.open_collection(ui, &it) {
            return;
        }
        let mut d = Detail::new(&it, episode, progress);
        self.detail_thumbs.clear();
        self.thumbs_requested.clear();
        self.extras_art.clear();
        self.home.request_backdrop(item);
        match (&it.source, &self.requests) {
            (Some((type_, id)), Some(tx)) => {
                let _ = tx.send(Request::Enrich {
                    item,
                    type_: type_.clone(),
                    id: id.clone(),
                });
                let _ = tx.send(Request::Reviews {
                    item,
                    type_: type_.clone(),
                    id: id.clone(),
                });
                let _ = tx.send(Request::Meta {
                    item,
                    type_: type_.clone(),
                    id: id.clone(),
                });
                if matches!(it.kind, catalog::Kind::Movie) {
                    let _ = tx.send(Request::Streams {
                        item,
                        key: None,
                        type_: type_.clone(),
                        id: id.clone(),
                        meta_id: id.clone(),
                    });
                }
            }
            _ => {
                // Mock catalog: sample episodes and streams, right away.
                d.set_episodes(detail::sample_episodes(&it));
                let ep = d.selected_episode().map(|e| (e.season, e.number));
                d.set_streams(Ok(detail::sample_streams(item, ep)));
                d.set_reviews(reviews::samples());
            }
        }
        self.detail = Some(d);
        self.load_episode_state();
        self.render_detail(ui);
    }

    fn close_detail(&mut self, ui: &AppWindow) {
        if let Some((item, episode, progress)) = self.detail_back.pop() {
            self.open_detail(ui, item, episode, progress);
            return;
        }
        self.detail = None;
        let mut v = ui.get_detail();
        v.open = false;
        ui.set_detail(v);
        self.sync_top(ui);
    }

    /// Re-push the focus of the topmost page (detail, Discover or home).
    fn sync_top(&mut self, ui: &AppWindow) {
        if self.surprise_open {
            self.render_surprise(ui);
        } else if self.detail.is_some() {
            self.render_detail(ui);
        } else if self.search.is_some() {
            self.render_search(ui);
        } else if self.discover.is_some() {
            self.render_discover(ui);
        } else {
            self.home.sync(ui);
        }
    }

    // ---- Discover / See all -------------------------------------------------

    /// A "Collections" card: show that film series in watch order (the
    /// built-in catalog's `collection` list in Discover). False for any
    /// other title.
    fn open_collection(&mut self, ui: &AppWindow, it: &catalog::Item) -> bool {
        let Some(label) = it
            .source
            .as_ref()
            .and_then(|(_, id)| builtin::collection_of(id))
            .map(str::to_owned)
        else {
            return false;
        };
        let src = self
            .home
            .sources
            .iter()
            .position(|s| s.addon_id == builtin::ID && s.id == builtin::COLLECTION_CATALOG);
        if src.is_none() {
            return false;
        }
        if self.discover.is_some() {
            self.close_discover(ui);
        }
        self.open_discover(ui, src, Some(it.title.clone()), Some(label));
        true
    }

    /// A cast member's films and series in Discover (from the built-in
    /// catalog), or a search for their name when that is off.
    fn open_person(&mut self, ui: &AppWindow, name: &str, tmdb_id: Option<u64>) {
        let builtin_on = self.home.sources.iter().any(|s| s.addon_id == builtin::ID);
        let Some(id) = tmdb_id.filter(|_| builtin_on) else {
            if self.open_search(ui)
                && let Some(a) = self.search.as_mut().map(|s| s.set_query(name))
            {
                self.search_action(ui, a);
            }
            return;
        };
        // Discover sits under the title page: close it to show the list.
        if self.detail.is_some() {
            self.detail_back.clear();
            self.close_detail(ui);
        }
        if self.discover.is_some() {
            self.close_discover(ui);
        }
        let id = id.to_string();
        let mut sources = builtin::person_sources();
        for s in &mut sources {
            s.genres = vec![id.clone()];
        }
        let mut d = Discover::new(sources, Some(0), Some(name.to_owned()));
        d.set_genre(Some(id));
        d.genre_label = Some(name.to_owned());
        d.cols = ui.get_discover_cols().max(1) as usize;
        self.discover = Some(d);
        self.discover_cards.set_vec(Vec::new());
        self.discover_meta = None;
        self.discover_load(ui);
        self.render_discover(ui);
    }

    fn open_discover(
        &mut self,
        ui: &AppWindow,
        source: Option<usize>,
        title: Option<String>,
        genre: Option<String>,
    ) {
        let mut d = Discover::new(self.home.sources.clone(), source, title);
        if genre.is_some() {
            d.set_genre(genre);
        }
        d.cols = ui.get_discover_cols().max(1) as usize;
        self.discover = Some(d);
        self.discover_cards.set_vec(Vec::new());
        self.discover_meta = None;
        self.discover_load(ui);
        self.render_discover(ui);
    }

    fn close_discover(&mut self, ui: &AppWindow) {
        self.discover = None;
        self.discover_cards.set_vec(Vec::new());
        self.discover_meta = None;
        let mut v = ui.get_discover();
        v.open = false;
        v.dropdown = -1;
        ui.set_discover(v);
        self.home.sync(ui);
    }

    /// Ask for the next page if the grid wants one.
    fn discover_load(&mut self, ui: &AppWindow) {
        let Some(d) = self.discover.as_mut() else {
            return;
        };
        let Some((query, skip)) = d.next_page() else {
            return;
        };
        let Some(src) = d.current().cloned() else {
            return;
        };
        let genre = d.genre.clone();
        match &self.requests {
            Some(tx) => {
                let _ = tx.send(Request::Browse {
                    query,
                    source: src,
                    genre,
                    skip,
                });
            }
            None => {
                let ids = catalog::mock_page(
                    &self.home.catalog.items,
                    &src,
                    genre.as_deref(),
                    skip,
                    discover::MOCK_PAGE,
                );
                self.discover_page(ui, query, Ok(ids));
            }
        }
    }

    /// A page of titles arrived.
    fn discover_page(&mut self, ui: &AppWindow, query: u64, result: Result<Vec<u32>, String>) {
        let Some(d) = self.discover.as_mut() else {
            return;
        };
        let before = d.items.len();
        if !d.add_page(query, result) {
            return;
        }
        let new: Vec<u32> = d.items[before..].to_vec();
        let first = d.after_first_page();
        let mut posters = Vec::new();
        for &id in &new {
            if let Some(card) = self.home.poster_card(id) {
                self.discover_cards.push(card);
            }
            if !self.home.art.poster.contains_key(&id)
                && let Some(it) = self.home.item(id)
                && let Some(url) = it.poster_url.clone()
            {
                posters.push((id, it.source.clone(), url));
            }
        }
        if let (Some(tx), false) = (&self.requests, posters.is_empty()) {
            let _ = tx.send(Request::Posters(posters));
        }
        if let Some(a) = first {
            self.discover_action(ui, a);
        }
        self.render_discover(ui);
    }

    fn discover_action(&mut self, ui: &AppWindow, action: DiscoverAction) {
        match action {
            DiscoverAction::None => {}
            DiscoverAction::Close => self.close_discover(ui),
            DiscoverAction::Reload => {
                self.discover_cards.set_vec(Vec::new());
                self.discover_meta = None;
                self.discover_load(ui);
            }
            DiscoverAction::Open(id) => {
                let progress = self.home.progress_of(id, None);
                self.open_detail(ui, id, None, progress);
            }
            DiscoverAction::Menu(id) => {
                let progress = self.home.progress_of(id, None);
                self.open_menu(ui, id, None, progress, false);
            }
            DiscoverAction::Trailer(id) => {
                if let Some((_, m)) = self.discover_meta.as_ref().filter(|(i, _)| *i == id)
                    && let Some(yt) = m.trailer_youtube_id()
                {
                    let yt = yt.to_owned();
                    let title = self
                        .home
                        .item(id)
                        .map(|i| i.title.clone())
                        .unwrap_or_default();
                    self.play_trailer(ui, title, yt);
                }
            }
            DiscoverAction::ToggleList(id) => self.toggle_list(ui, id),
            DiscoverAction::ToggleWatched(id) => self.home.toggle_watched(ui, id),
            DiscoverAction::Select(id) => {
                self.discover_meta = None;
                self.home.request_backdrop(id);
                if let (Some(tx), Some((type_, sid))) = (
                    &self.requests,
                    self.home.item(id).and_then(|i| i.source.clone()),
                ) {
                    let _ = tx.send(Request::Meta {
                        item: id,
                        type_,
                        id: sid,
                    });
                }
            }
        }
    }

    fn render_discover(&mut self, ui: &AppWindow) {
        let Some(d) = self.discover.as_ref() else {
            return;
        };
        let (state, message) = match &d.error {
            Some(e) => (3, format!("Couldn't load this catalog. {e}")),
            None if !d.items.is_empty() => (0, String::new()),
            None if d.sources.is_empty() => (
                2,
                "None of your add-ons has a catalog to browse. Install one with catalogs from Settings.".to_owned(),
            ),
            None if d.done => (
                2,
                match &d.genre {
                    Some(g) => format!("Nothing in this catalog for {g}."),
                    None => "Nothing in this catalog.".to_owned(),
                },
            ),
            None => (1, String::new()),
        };
        let filters: Vec<SharedString> = d.filter_labels().iter().map(|l| l.into()).collect();
        let (options, option_selected) = match d.dropdown {
            Some(w) => d.options(w),
            None => (Vec::new(), 0),
        };
        let sel = d.selected_item().and_then(|id| self.home.item(id).cloned());
        let meta = self
            .discover_meta
            .as_ref()
            .filter(|(i, _)| sel.as_ref().is_some_and(|s| s.id == *i))
            .map(|(_, m)| m);
        let mut view = DiscoverView {
            open: true,
            title: d.title.as_str().into(),
            filters: ModelRc::new(VecModel::from(filters)),
            dropdown: d.dropdown.map_or(-1, |w| w as i32),
            options: ModelRc::new(VecModel::from(
                options
                    .into_iter()
                    .map(SharedString::from)
                    .collect::<Vec<_>>(),
            )),
            option_selected: option_selected as i32,
            state,
            message: message.into(),
            loading_more: d.loading && !d.items.is_empty(),
            selected: d.selected.map_or(-1, |i| i as i32),
            panel: sel.is_some(),
            ..Default::default()
        };
        if let Some(it) = &sel {
            let series = matches!(it.kind, catalog::Kind::Series { .. });
            let length = match it.kind {
                catalog::Kind::Movie if it.runtime_min > 0 => catalog::fmt_runtime(it.runtime_min),
                catalog::Kind::Series { seasons } if seasons > 1 => format!("{seasons} seasons"),
                catalog::Kind::Series { seasons: 1 } => "1 season".into(),
                catalog::Kind::Series { .. } => "Series".into(),
                catalog::Kind::Movie => String::new(),
            };
            let runtime = meta
                .and_then(|m| m.runtime.clone())
                .filter(|_| it.runtime_min == 0 && !series);
            view.p_meta = [
                (it.year > 0).then(|| it.year.to_string()),
                runtime.or((!length.is_empty()).then_some(length)),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("   ·   ")
            .into();
            view.p_title = it.title.as_str().into();
            view.p_rating = it.rating.as_str().into();
            let desc = meta
                .and_then(|m| m.description.clone())
                .filter(|t| t.len() > it.description.len())
                .unwrap_or_else(|| it.description.clone());
            view.p_description = desc.into();
            let genres = if it.genres.is_empty() {
                meta.map(|m| m.genres.clone()).unwrap_or_default()
            } else {
                it.genres.clone()
            };
            view.p_genres = genres.join(" · ").into();
            if let Some(m) = meta {
                let mut cast = m.people("Cast", &m.cast);
                cast.truncate(6);
                view.p_cast = cast.join(", ").into();
                let mut dirs = m.people("Directors", &m.director);
                if dirs.is_empty() {
                    dirs = m.people("Director", &m.director);
                }
                dirs.truncate(3);
                view.p_directors = dirs.join(", ").into();
            }
            view.p_backdrop = self
                .home
                .art
                .backdrop
                .get(&it.id)
                .or(self.home.art.poster.get(&it.id))
                .cloned()
                .unwrap_or_default();
            let in_list = self.home.in_list(it.id);
            let watched = self.home.watched(it.id);
            let buttons: Vec<MenuItemData> = d
                .panel_buttons()
                .into_iter()
                .map(|b| {
                    let (label, icon) = match b {
                        PanelButton::Open if series => ("Show", "info"),
                        PanelButton::Open => ("Play", "play"),
                        PanelButton::Trailer => ("", "film"),
                        PanelButton::List if in_list => ("on", "check"),
                        PanelButton::List => ("", "plus"),
                        PanelButton::Watched if watched => ("on", "eye"),
                        PanelButton::Watched => ("", "eye"),
                    };
                    MenuItemData {
                        label: label.into(),
                        icon: icon.into(),
                    }
                })
                .collect();
            view.p_buttons = ModelRc::new(VecModel::from(buttons));
        }
        let old = ui.get_discover();
        view.filters = models::keep(&old.filters, view.filters);
        view.options = models::keep(&old.options, view.options);
        view.p_buttons = models::keep(&old.p_buttons, view.p_buttons);
        ui.set_discover(view);
        if self.menu.is_none() && self.detail.is_none() {
            set_focus(ui, FocusScopeId::Discover, d.ui_focus(), true);
        }
    }

    fn detail_action(&mut self, ui: &AppWindow, action: DetailAction) {
        let Some(d) = self.detail.as_ref() else {
            return;
        };
        let item = d.item;
        match action {
            // An episode whose sources were already in: play the last-used one.
            DetailAction::None => self.auto_pick_source(ui),
            DetailAction::Close => self.close_detail(ui),
            DetailAction::Play { episode, stream } => {
                let url = stream
                    .and_then(|i| d.streams.get(i))
                    .and_then(|s| s.url.clone());
                let episodes = (!d.episodes.is_empty())
                    .then(|| d.episodes.iter().map(|e| e.as_episode()).collect());
                let prefer = stream.and_then(|i| d.streams.get(i)).cloned();
                if let Some(d) = self.detail.as_mut() {
                    d.close_picker();
                }
                self.play(ui, item, episode, url, episodes, prefer);
            }
            DetailAction::ToggleList => self.toggle_list(ui, item),
            DetailAction::ToggleWatched => self.home.toggle_watched(ui, item),
            DetailAction::ToggleEpisodeWatched => {
                let Some(e) = d.selected_episode() else {
                    return;
                };
                let on = !d.ep_watched.contains(&(e.season, e.number));
                let eps = vec![e.clone()];
                self.set_episodes_watched(ui, eps, on);
            }
            DetailAction::SetSeasonWatched(on) => {
                let eps = d
                    .season_episodes()
                    .into_iter()
                    .map(|i| d.episodes[i].clone())
                    .collect();
                self.set_episodes_watched(ui, eps, on);
            }
            DetailAction::LoadStreams => {
                self.request_streams();
                self.auto_pick_source(ui);
            }
            DetailAction::PlayTrailer(n) => {
                let Some(t) = d.extras.as_deref().and_then(|e| e.trailers.get(n)).cloned() else {
                    return;
                };
                let title = self
                    .home
                    .item(item)
                    .map(|i| i.title.clone())
                    .unwrap_or_default();
                if t.site == mp_meta::VideoSite::YouTube {
                    self.play_trailer(ui, title, t.key);
                } else if let Some(url) = t.watch_url() {
                    // Vimeo and the like: no in-app player for those yet.
                    self.trailer_fallback(ui, &url);
                }
            }
            DetailAction::EpisodeMenu { index, at_pointer } => {
                let Some(e) = d.episodes.get(index) else {
                    return;
                };
                let ep = (e.season, e.number);
                let title = if e.title.trim().is_empty() {
                    format!("Episode {}", e.number)
                } else {
                    format!("{}. {}", e.number, e.title)
                };
                let series = self
                    .home
                    .item(item)
                    .map(|i| i.title.clone())
                    .unwrap_or_default();
                let subtitle = format!("{series} · S{} E{}", e.season, e.number);
                let watched = d.ep_watched.contains(&ep);
                let has_progress = d.ep_progress.contains_key(&ep);
                self.menu = Some(Menu::episode(
                    item,
                    ep,
                    title,
                    subtitle,
                    watched,
                    has_progress,
                    at_pointer,
                ));
                self.render_menu(ui);
            }
            DetailAction::OpenPerson(n) => {
                let Some(p) = d.extras.as_deref().and_then(|e| e.cast.get(n)).cloned() else {
                    return;
                };
                self.open_person(ui, &p.name, p.tmdb_id);
            }
            DetailAction::OpenSimilar(n) => {
                let Some(t) = d.extras.as_deref().and_then(|e| e.similar.get(n)).cloned() else {
                    return;
                };
                if let Some(tx) = &self.requests {
                    let _ = tx.send(Request::OpenSimilar(t));
                }
            }
        }
    }

    /// A series episode was picked: play the source used last for the
    /// series straight away when its sources are in and one matches.
    fn auto_pick_source(&mut self, ui: &AppWindow) {
        if let Some(a) = self.detail.as_mut().and_then(|d| d.take_auto_pick()) {
            self.detail_action(ui, a);
        }
    }

    /// Ask for the streams of the detail page's current selection.
    fn request_streams(&mut self) {
        let Some(d) = self.detail.as_mut() else {
            return;
        };
        let ep = d.selected_episode().cloned();
        match (&d.source, &self.requests) {
            (Some((type_, id)), Some(tx)) => {
                let key = ep.as_ref().and_then(|e| e.video_id.clone());
                let meta_id = id.clone();
                let id = key.clone().unwrap_or_else(|| id.clone());
                let _ = tx.send(Request::Streams {
                    item: d.item,
                    key,
                    type_: type_.clone(),
                    id,
                    meta_id,
                });
            }
            _ => {
                let item = d.item;
                d.set_streams(Ok(detail::sample_streams(
                    item,
                    ep.map(|e| (e.season, e.number)),
                )));
            }
        }
    }

    fn detail_event(&mut self, ui: &AppWindow, ev: Event) {
        let Some(d) = self.detail.as_mut() else {
            return;
        };
        match ev {
            Event::Meta { item, result } if item == d.item => match result {
                Ok(m) => {
                    if let Some(desc) = m.description.as_deref() {
                        d.set_addon_description(desc);
                    }
                    let backdrop = m.background.clone().filter(|u| u.starts_with("http"));
                    if backdrop.is_some() {
                        d.backdrop_expected = true;
                    }
                    d.set_episodes(detail::episodes_from_meta(&m));
                    if d.kind_series {
                        self.request_streams();
                    }
                    if let (Some(url), Some(tx)) = (backdrop, &self.requests)
                        && !self.home.art.backdrop.contains_key(&item)
                    {
                        let key = self.home.item(item).and_then(|i| i.source.clone());
                        let _ = tx.send(Request::Backdrop { item, key, url });
                    }
                }
                Err(e) => {
                    tracing::warn!("meta: {e}");
                    d.meta_failed(e);
                    if d.kind_series {
                        d.set_streams(Err("This add-on didn't list the episodes.".into()));
                    }
                }
            },
            Event::Streams { item, key, result } if item == d.item => {
                let current = d.selected_episode().and_then(|e| e.video_id.clone());
                if key == current {
                    d.set_streams(result);
                    self.auto_pick_source(ui);
                }
            }
            Event::Thumb { item, index, image } if item == d.item => {
                self.detail_thumbs
                    .insert(index, slint::Image::from_rgba8(image));
            }
            Event::Enriched { item, extras } if item == d.item => {
                if let Some(tx) = &self.requests {
                    for (slot, url) in extras::art_jobs(&extras) {
                        let _ = tx.send(Request::ExtraArt { item, slot, url });
                    }
                }
                d.set_extras(*extras);
            }
            Event::EnrichNone { item } if item == d.item => {
                d.extras_done = true;
            }
            Event::Reviews { item, reviews } if item == d.item => d.set_reviews(reviews),
            Event::ExtraArt { item, slot, image } if item == d.item => {
                self.extras_art
                    .insert(slot, slint::Image::from_rgba8(image));
            }
            _ => return,
        }
        self.render_detail(ui);
    }

    fn render_detail(&mut self, ui: &AppWindow) {
        let has_logo = self.extras_art.contains_key(&sources::ArtSlot::Logo);
        if let Some(d) = self.detail.as_mut() {
            let has_backdrop = self.home.art.backdrop.contains_key(&d.item);
            d.check_ready(has_backdrop, has_logo);
        }
        let Some(d) = self.detail.as_ref() else {
            return;
        };
        let Some(it) = self.home.item(d.item) else {
            return;
        };
        let art = &self.home.art;
        let eyebrow = match (d.progress, d.kind_series) {
            (Some(p), false) => format!("CONTINUE  ·  {}% WATCHED", (p * 100.0).round()),
            (Some(_), true) => "CONTINUE WATCHING".to_owned(),
            (None, true) => "SERIES".to_owned(),
            (None, false) => "FILM".to_owned(),
        };
        let mut meta = it.meta_line();
        if matches!(it.kind, catalog::Kind::Series { seasons: 0 }) && !d.seasons.is_empty() {
            let n = d.seasons.iter().filter(|&&s| s > 0).count();
            meta = format!("{meta} · {n} season{}", if n == 1 { "" } else { "s" });
        }
        let season_eps = d.season_episodes();
        // Ask for this season's thumbnails.
        if let Some(tx) = &self.requests {
            for &i in &season_eps {
                if let Some(url) = d.episodes[i].thumb_url.clone()
                    && self.thumbs_requested.insert(i)
                {
                    let _ = tx.send(Request::Thumb {
                        item: d.item,
                        index: i,
                        url,
                    });
                }
            }
        }
        let fallback = art
            .backdrop
            .get(&d.item)
            .or_else(|| art.thumb.get(&d.item))
            .cloned()
            .unwrap_or_default();
        let episodes: Vec<CardData> = season_eps
            .iter()
            .map(|&i| {
                let e = &d.episodes[i];
                let img = self
                    .detail_thumbs
                    .get(&i)
                    .cloned()
                    .or_else(|| {
                        (d.source.is_none())
                            .then(|| art.thumb.get(&((d.item * 7 + i as u32) % 36 + 1)).cloned())
                            .flatten()
                    })
                    .unwrap_or_else(|| fallback.clone());
                let selected = d.selected == Some(i);
                let key = (e.season, e.number);
                let watched = d.ep_watched.contains(&key);
                CardData {
                    title: format!("{}. {}", e.number, e.title).into(),
                    subtitle: e
                        .released
                        .clone()
                        .unwrap_or_else(|| {
                            if it.runtime_min > 0 {
                                catalog::fmt_runtime(it.runtime_min)
                            } else {
                                String::new()
                            }
                        })
                        .into(),
                    badge: if watched {
                        glyphs::safe("✓ WATCHED").as_ref().into()
                    } else if selected {
                        "SELECTED".into()
                    } else {
                        SharedString::new()
                    },
                    art: img,
                    progress: match d.ep_progress.get(&key) {
                        Some(&p) if !watched && p > 0.0 => p,
                        _ if selected && !watched => d.progress.unwrap_or(-1.0),
                        _ => -1.0,
                    },
                }
            })
            .collect();
        let selected_in_season = d
            .selected
            .and_then(|s| season_eps.iter().position(|&i| i == s))
            .map_or(-1, |p| p as i32);
        let (streams_heading, overview) = match d.selected_episode() {
            Some(e) => (
                format!("Streams  ·  S{} E{}  ·  {}", e.season, e.number, e.title),
                e.overview.clone(),
            ),
            None => ("Streams".to_owned(), String::new()),
        };
        let (streams_state, streams_message) = match &d.streams_load {
            Load::Loading => (1, String::new()),
            Load::Ready if d.streams.is_empty() => (
                2,
                "No streams found. Add-ons that provide streams will list them here.".to_owned(),
            ),
            Load::Ready => (0, String::new()),
            Load::Failed(e) => (2, format!("Couldn't load streams: {e}")),
        };
        // Picker rows: only when the sources (or how many are shown)
        // changed, and only the new ones when more are shown.
        let key = (d.item, d.streams_version);
        let shown: Vec<&detail::StreamRow> = d.picker_rows().collect();
        if self.picker_key.0 != key || self.picker_key.1 > shown.len() {
            self.picker_rows
                .set_vec(shown.iter().map(|r| stream_data(r)).collect::<Vec<_>>());
        } else {
            for r in &shown[self.picker_key.1..] {
                self.picker_rows.push(stream_data(r));
            }
        }
        self.picker_key = (key, shown.len());
        let sl = ui.global::<SourceList>();
        sl.set_total(d.picker_count() as i32);
        sl.set_all(d.streams.len() as i32);
        let chips: Vec<ChipData> = d
            .chips
            .iter()
            .map(|&c| ChipData {
                label: d.chip_label(c).into(),
                on: d.chips_on.contains(&c),
            })
            .collect();
        sl.set_chips(models::keep(
            &sl.get_chips(),
            ModelRc::new(VecModel::from(chips)),
        ));
        let seasons: Vec<SharedString> = d
            .seasons
            .iter()
            .map(|&s| {
                if s == 0 {
                    "Specials".into()
                } else {
                    format!("Season {s}").into()
                }
            })
            .collect();
        let mut view = DetailView {
            open: true,
            ready: d.revealed,
            eyebrow: eyebrow.into(),
            title: it.title.as_str().into(),
            meta: meta.into(),
            rating: it.rating.as_str().into(),
            description: d.description.as_str().into(),
            backdrop: art.backdrop.get(&d.item).cloned().unwrap_or_default(),
            play_label: d.play_label().into(),
            in_list: self.home.in_list(d.item),
            watched: d
                .episode_watched()
                .unwrap_or_else(|| self.home.watched(d.item)),
            season_action: if d.seasons.is_empty() {
                SharedString::new()
            } else if d.season_all_watched() {
                "Mark season unwatched".into()
            } else {
                "Mark season watched".into()
            },
            is_series: d.kind_series,
            seasons: ModelRc::new(VecModel::from(seasons)),
            season: d.season as i32,
            episodes: ModelRc::new(VecModel::from(episodes)),
            selected_episode: selected_in_season,
            episode_heading: SharedString::new(),
            episode_overview: overview.into(),
            episodes_loading: d.meta == Load::Loading && d.kind_series,
            meta_loading: d.meta == Load::Loading,
            streams_heading: streams_heading.into(),
            streams_state,
            streams_message: streams_message.into(),
            picker_open: d.picker_open,
            picker_title: "Choose a source".into(),
            picker_subtitle: match d.selected_episode() {
                Some(e) => format!(
                    "{}  ·  S{} E{}  ·  {}",
                    it.title, e.season, e.number, e.title
                ),
                None => it.title.clone(),
            }
            .into(),
            ..Default::default()
        };
        extras::apply(&mut view, d, &self.extras_art, it);
        let old = ui.get_detail();
        view.seasons = models::keep(&old.seasons, view.seasons);
        view.episodes = models::keep(&old.episodes, view.episodes);
        view.ratings = models::keep(&old.ratings, view.ratings);
        view.cast = models::keep(&old.cast, view.cast);
        view.trailers = models::keep(&old.trailers, view.trailers);
        view.similar = models::keep(&old.similar, view.similar);
        view.reviews = models::keep(&old.reviews, view.reviews);
        ui.set_detail(view);
        if self.menu.is_none() {
            set_focus(ui, FocusScopeId::Detail, d.focused(), true);
        }
    }

    // ---- search ------------------------------------------------------------

    /// Open the search screen ("/", Ctrl+F or the search button). Returns
    /// whether it is open now.
    fn open_search(&mut self, ui: &AppWindow) -> bool {
        if self.session.is_some() {
            return false;
        }
        if self.menu.is_some() {
            self.close_menu(ui);
        }
        if self.detail.is_some() {
            self.close_detail(ui);
        }
        if self.discover.is_some() {
            self.close_discover(ui);
        }
        if self.search.is_none() {
            let recents = match (self.recents.take(), &self.requests) {
                (Some(r), _) => r,
                (None, Some(_)) => mp_search::RecentSearches::load(
                    sources::data_dir().join("recent-searches.json"),
                ),
                (None, None) => mp_search::RecentSearches::in_memory(),
            };
            let mut search = Search::new(recents);
            search.set_columns(search_columns(ui));
            self.search = Some(search);
        }
        self.render_search(ui);
        true
    }

    fn close_search(&mut self, ui: &AppWindow) {
        let Some(s) = self.search.take() else {
            return;
        };
        self.recents = Some(s.recents);
        self.search_gen += 1;
        let mut v = ui.get_search();
        v.open = false;
        ui.set_search(v);
        self.home.sync(ui);
    }

    fn type_text(&mut self, text: &str) -> bool {
        let Some(ui) = self.ui() else { return false };
        let Some(s) = self.search.as_mut() else {
            return false;
        };
        let (used, action) = s.type_text(text);
        if used {
            self.search_action(&ui, action);
        }
        used
    }

    fn search_action(&mut self, ui: &AppWindow, action: SearchAction) {
        match action {
            SearchAction::None => {}
            SearchAction::QueryChanged => self.request_search(false),
            SearchAction::SearchNow => self.request_search(true),
            SearchAction::Close => {
                self.close_search(ui);
                return;
            }
            SearchAction::Open(hit) => {
                if let Some(item) = self.hit_item(&hit) {
                    self.open_detail(ui, item, None, None);
                    return;
                }
            }
            SearchAction::Menu { hit, at_pointer } => {
                if let Some(item) = self.hit_item(&hit) {
                    self.open_menu(ui, item, None, None, at_pointer);
                    return;
                }
            }
        }
        self.render_search(ui);
    }

    /// The home item for a search hit, created on first use.
    fn hit_item(&mut self, hit: &mp_search::SearchHit) -> Option<u32> {
        if let Some(id) = hit.id.strip_prefix("mock:") {
            return id.parse().ok();
        }
        let item = catalog::item_from_preview(
            0,
            mp_core::addons::MetaPreview {
                id: hit.id.clone(),
                type_: hit.type_.clone(),
                name: hit.name.clone(),
                poster: hit.poster.clone(),
                poster_shape: None,
                description: hit.description.clone(),
                release_info: hit.release_info.clone(),
                imdb_rating: hit.imdb_rating.clone(),
                genres: Vec::new(),
                background: hit.background.clone(),
                logo: None,
                runtime: None,
            },
        );
        let id = self.home.add_extra(item);
        if let Some(img) = hit.poster.as_ref().and_then(|u| self.search_art.get(u)) {
            self.home
                .art
                .poster
                .entry(id)
                .or_insert_with(|| img.clone());
            self.home.art.thumb.entry(id).or_insert_with(|| img.clone());
        }
        Some(id)
    }

    /// Search for the current query (after the debounce unless `now`).
    fn request_search(&mut self, now: bool) {
        let Some(s) = self.search.as_mut() else {
            return;
        };
        self.search_gen += 1;
        let query = s.query.trim().to_owned();
        if mp_search::Query::parse(&query).is_none() {
            return;
        }
        match &self.requests {
            Some(tx) => {
                let _ = tx.send(Request::Search {
                    generation: self.search_gen,
                    query,
                    now,
                });
            }
            None => {
                // Mock catalog: search its titles locally, right away.
                let results = mock_search(&self.home.catalog, &query);
                s.set_results(&query, &results);
            }
        }
    }

    fn search_event(&mut self, ui: &AppWindow, ev: Event) {
        match ev {
            Event::SearchStarted { generation, query } if generation == self.search_gen => {
                if let Some(s) = self.search.as_mut() {
                    s.started(&query);
                }
            }
            Event::Search {
                generation,
                query,
                results,
            } if generation == self.search_gen => {
                if let Some(s) = self.search.as_mut() {
                    // Catch up on a resize the columns callback missed.
                    s.set_columns(search_columns(ui));
                    s.set_results(&query, &results);
                }
            }
            Event::SearchPoster { url, image } => {
                self.search_art.insert(url, slint::Image::from_rgba8(image));
                // Bounded: a long session of searching keeps the newest.
                if self.search_art.len() > 600 {
                    self.search_art.clear();
                }
            }
            _ => return,
        }
        if self.detail.is_none() {
            self.render_search(ui);
        }
    }

    fn render_search(&self, ui: &AppWindow) {
        let Some(s) = self.search.as_ref() else {
            return;
        };
        let art = |hit: &mp_search::SearchHit| -> slint::Image {
            if let Some(id) = hit
                .id
                .strip_prefix("mock:")
                .and_then(|i| i.parse::<u32>().ok())
            {
                return self.home.art.poster.get(&id).cloned().unwrap_or_default();
            }
            hit.poster
                .as_ref()
                .and_then(|u| self.search_art.get(u))
                .cloned()
                .unwrap_or_default()
        };
        let mut keys = Vec::new();
        for (row, letters) in search::KEY_ROWS.iter().enumerate() {
            for (col, k) in letters.iter().enumerate() {
                keys.push(SearchKeyData {
                    label: (*k).into(),
                    icon: SharedString::new(),
                    row: row as i32,
                    col: col as i32,
                    x: col as i32,
                    span: 1,
                });
            }
        }
        for (col, k) in search::WIDE_KEYS.iter().enumerate() {
            let (label, icon) = match k {
                search::WideKey::Space => ("Space", "space"),
                search::WideKey::Delete => ("", "backspace"),
                search::WideKey::Clear => ("Clear", ""),
            };
            keys.push(SearchKeyData {
                label: label.into(),
                icon: icon.into(),
                row: search::WIDE_ROW as i32,
                col: col as i32,
                x: col as i32 * 2,
                span: 2,
            });
        }
        let lines: Vec<SearchLineData> = s
            .lines
            .iter()
            .map(|l| {
                let items: Vec<CardData> = s.hits[l.start..l.start + l.len]
                    .iter()
                    .map(|h| CardData {
                        title: h.name.as_str().into(),
                        subtitle: hit_subtitle(h).into(),
                        badge: SharedString::new(),
                        art: art(h),
                        progress: -1.0,
                    })
                    .collect();
                SearchLineData {
                    heading: SharedString::new(),
                    count: SharedString::new(),
                    items: ModelRc::new(VecModel::from(items)),
                    headings_before: 0,
                }
            })
            .collect();
        let filters: Vec<ChipData> = if s.has_filters() {
            search::FILTERS
                .iter()
                .map(|&f| ChipData {
                    label: format!("{}  {}", f.label(), s.filter_count(f)).into(),
                    on: s.filter == f,
                })
                .collect()
        } else {
            Vec::new()
        };
        let status = s.status();
        let q = s.query.trim();
        let (message, detail) = match status {
            Status::Idle => (
                "Find movies and series".to_owned(),
                "Searches every add-on you've installed that supports search.".to_owned(),
            ),
            Status::TooShort => ("Keep typing…".to_owned(), String::new()),
            Status::Searching => (
                "Searching…".to_owned(),
                if s.sources > 0 {
                    format!("Asking {} source{}", s.sources, plural(s.sources))
                } else {
                    String::new()
                },
            ),
            Status::Results if s.hits.is_empty() => (
                format!("No {} for “{q}”", s.filter.label().to_lowercase()),
                "Try All to see every result.".to_owned(),
            ),
            Status::Results => (String::new(), String::new()),
            Status::NoResults => (
                format!("No results for “{q}”"),
                "Check the spelling, or try fewer words.".to_owned(),
            ),
            Status::NoSources => (
                "Nothing can search yet".to_owned(),
                "None of your add-ons supports search. Install one that does (most catalog add-ons do), or add a TMDB key."
                    .to_owned(),
            ),
        };
        let field_status = match status {
            Status::Results => format!("{} result{}", s.hits.len(), plural(s.hits.len())),
            _ => String::new(),
        };
        let footnote = if s.errors.is_empty() || s.searching {
            String::new()
        } else {
            let names: Vec<&str> = s
                .errors
                .iter()
                .map(|e| e.split(": ").next().unwrap_or(e))
                .collect();
            format!("No answer from {}", names.join(", "))
        };
        let recents: Vec<SharedString> = s.recents.items().iter().map(SharedString::from).collect();
        let old = ui.get_search();
        ui.set_search(SearchView {
            open: true,
            query: s.query.as_str().into(),
            state: match status {
                Status::Idle => 0,
                Status::TooShort => 1,
                Status::Searching => 2,
                Status::Results => 3,
                Status::NoResults => 4,
                Status::NoSources => 5,
            },
            status: field_status.into(),
            busy: s.searching && status == Status::Results,
            message: message.into(),
            detail: detail.into(),
            keys: models::keep(&old.keys, ModelRc::new(VecModel::from(keys))),
            recents: models::keep(&old.recents, ModelRc::new(VecModel::from(recents))),
            lines: models::keep_nested(&old.lines, ModelRc::new(VecModel::from(lines)), |l| {
                &mut l.items
            }),
            filters: models::keep(&old.filters, ModelRc::new(VecModel::from(filters))),
            scroll_line: s.scroll as i32,
            footnote: footnote.into(),
        });
        if self.menu.is_none() && self.detail.is_none() {
            let (lane, col) = s.focus();
            set_focus(ui, FocusScopeId::Search, focus::Focus::new(lane, col), true);
        }
    }

    // ---- Surprise me ---------------------------------------------------------

    fn open_surprise(&mut self, ui: &AppWindow) {
        self.surprise_open = true;
        ui.set_surprise_backdrop(slint::Image::default());
        self.spin_surprise(ui);
    }

    fn close_surprise(&mut self, ui: &AppWindow) {
        if !std::mem::take(&mut self.surprise_open) {
            return;
        }
        self.surprise.stop();
        let mut v = ui.get_surprise();
        v.open = false;
        ui.set_surprise(v);
        self.sync_top(ui);
    }

    fn surprise_action(&mut self, ui: &AppWindow, action: SurpriseAction) {
        match action {
            SurpriseAction::None => self.render_surprise(ui),
            SurpriseAction::Spin => {
                ui.set_surprise_backdrop(slint::Image::default());
                self.spin_surprise(ui);
            }
            SurpriseAction::Close => self.close_surprise(ui),
            SurpriseAction::Watch(it) => {
                self.close_surprise(ui);
                let id = self.home.resolve(&it);
                self.choose_source(ui, id, None);
            }
            SurpriseAction::Trailer(it) => {
                if let Some((_, yt)) = self.surprise_trailer.clone().filter(|(id, _)| *id == it.id)
                {
                    self.play_trailer(ui, it.title.clone(), yt);
                }
            }
            SurpriseAction::ToggleList(it) => {
                let id = self.home.resolve(&it);
                self.toggle_list(ui, id);
                self.render_surprise(ui);
            }
        }
    }

    /// What the profile likes, from its library: watched titles, ones in
    /// progress and My List, matched to titles on Home for their genres.
    fn surprise_taste(&self) -> surprise::Taste {
        let mut taste = surprise::Taste::default();
        let by_source: HashMap<&str, &catalog::Item> = self
            .home
            .catalog
            .items
            .iter()
            .filter_map(|it| it.source.as_ref().map(|(_, id)| (id.as_str(), it)))
            .collect();
        for it in self.home.row_titles() {
            if self.home.watched(it.id) || self.home.in_continue(it.id) {
                taste.skip.insert(it.id);
            }
            if self.home.in_list(it.id) {
                taste.listed.insert(it.id);
            }
        }
        let Some(lib) = self.services.library.as_ref() else {
            return taste;
        };
        let mut counted = HashSet::new();
        let mut count = |taste: &mut surprise::Taste, id: &str, weight: f32, skip: bool| {
            let Some(it) = by_source.get(id) else { return };
            if skip {
                taste.skip.insert(it.id);
            }
            if counted.insert(id.to_owned()) {
                taste.add(&it.title, &it.genres, weight);
            }
        };
        match lib.continue_watching(50) {
            Ok(list) => {
                for c in &list {
                    count(&mut taste, &c.item.id, 1.0, true);
                }
            }
            Err(e) => tracing::warn!("surprise: continue watching: {e}"),
        }
        match lib.watched_since(0) {
            Ok(mut list) => {
                list.sort_by_key(|w| std::cmp::Reverse(w.watched_at));
                for w in &list {
                    // A film seen is done; a series stays in (more episodes).
                    let skip = by_source
                        .get(w.item_id.as_str())
                        .is_some_and(|it| matches!(it.kind, catalog::Kind::Movie));
                    count(&mut taste, &w.item_id, 1.0, skip);
                }
            }
            Err(e) => tracing::warn!("surprise: watched: {e}"),
        }
        match lib.library(None, mp_core::library::LibrarySort::LastWatched) {
            Ok(list) => {
                for i in &list {
                    count(&mut taste, &i.meta.id, 0.5, false);
                }
            }
            Err(e) => tracing::warn!("surprise: my list: {e}"),
        }
        taste
    }

    /// Draw a title and start the reel.
    fn spin_surprise(&mut self, ui: &AppWindow) {
        let taste = self.surprise_taste();
        let items: Vec<&catalog::Item> = self
            .home
            .row_titles()
            .into_iter()
            .filter(|it| {
                // Collection cards open a list, not a title.
                it.source
                    .as_ref()
                    .is_none_or(|(_, id)| builtin::collection_of(id).is_none())
            })
            .collect();
        let posters = &self.home.art.poster;
        self.surprise
            .spin(&items, &taste, |id| posters.contains_key(&id));
        drop(items);

        let cards: Vec<CardData> = self
            .surprise
            .reel
            .iter()
            .map(|&id| self.surprise_card(id))
            .collect();
        self.surprise_cards.set_vec(cards);
        let mut missing = Vec::new();
        for &id in &self.surprise.reel {
            if !self.home.art.poster.contains_key(&id)
                && let Some(it) = self.home.item(id)
                && let Some(url) = it.poster_url.clone()
                && !missing.iter().any(|(m, _, _)| *m == id)
            {
                missing.push((id, it.source.clone(), url));
            }
        }
        if let (Some(tx), false) = (&self.requests, missing.is_empty()) {
            let _ = tx.send(Request::Posters(missing));
        }
        self.surprise_trailer = None;
        if let Some(p) = self.surprise.pick.as_ref() {
            let id = p.item.id;
            self.home.request_backdrop(id);
            // Its full details, for the Trailer button.
            if let (Some((type_, sid)), Some(tx)) = (p.item.source.clone(), &self.requests) {
                let _ = tx.send(Request::Meta {
                    item: id,
                    type_,
                    id: sid,
                });
            }
        }
        self.render_surprise(ui);
    }

    fn surprise_card(&self, id: u32) -> CardData {
        CardData {
            title: self
                .home
                .item(id)
                .map(|i| i.title.as_str())
                .unwrap_or_default()
                .into(),
            art: self.home.art.poster.get(&id).cloned().unwrap_or_default(),
            progress: -1.0,
            ..Default::default()
        }
    }

    /// A poster arrived: put it on the reel wherever that title is.
    fn surprise_poster(&mut self, item: u32) {
        if !self.surprise_open {
            return;
        }
        for (i, _) in self
            .surprise
            .reel
            .iter()
            .enumerate()
            .filter(|(_, id)| **id == item)
        {
            self.surprise_cards
                .set_row_data(i, self.surprise_card(item));
        }
    }

    /// The landed pick's backdrop, once it is there.
    fn surprise_backdrop(&self, ui: &AppWindow) {
        let Some(p) = self.surprise.pick.as_ref() else {
            return;
        };
        if let Some(img) = self.home.art.backdrop.get(&p.item.id) {
            ui.set_surprise_backdrop(img.clone());
        }
    }

    fn render_surprise(&self, ui: &AppWindow) {
        let s = &self.surprise;
        let chips: Vec<ChipData> = surprise::CHIPS
            .iter()
            .enumerate()
            .map(|(i, label)| ChipData {
                label: (*label).into(),
                on: i == s.chip,
            })
            .collect();
        let mut v = SurpriseView {
            open: self.surprise_open,
            spinning: s.spinning(),
            base: s.base as i32,
            target: s.target() as i32,
            pick: s.pick_at as i32,
            has_trailer: s.has_trailer,
            spin_ms: surprise::SPIN.as_millis() as i32,
            chips: models::keep(
                &ui.get_surprise().chips,
                ModelRc::new(VecModel::from(chips)),
            ),
            ..Default::default()
        };
        match s.pick.as_ref() {
            Some(p) => {
                let it = &p.item;
                v.title = it.title.as_str().into();
                v.meta = it.meta_line().into();
                v.reason = p.reason.as_str().into();
                v.overview = it.description.as_str().into();
                v.rating = it.rating.as_str().into();
                v.series = matches!(it.kind, catalog::Kind::Series { .. });
                v.in_list = self.home.in_list(it.id);
            }
            None if s.empty => {
                v.message = if self.home.row_titles().is_empty() {
                    "Nothing to pick from yet. Add a catalog add-on in Settings."
                } else {
                    "Nothing new fits that. Try another filter."
                }
                .into();
            }
            None => {}
        }
        ui.set_surprise(v);
        if self.surprise_open {
            let (lane, col) = s.focus();
            set_focus(
                ui,
                FocusScopeId::Surprise,
                focus::Focus::new(lane, col),
                true,
            );
        }
    }

    // ---- context menu ------------------------------------------------------

    fn open_menu(
        &mut self,
        ui: &AppWindow,
        item: u32,
        episode: Option<(u32, u32)>,
        progress: Option<f32>,
        at_pointer: bool,
    ) {
        let Some(it) = self.home.item(item) else {
            return;
        };
        let state = MenuState {
            resume: progress.is_some(),
            in_continue: self.home.in_continue(item),
            in_list: self.home.in_list(item),
            watched: self.home.watched(item),
        };
        self.menu = Some(Menu::new(
            item,
            episode,
            it.title.clone(),
            it.meta_line(),
            state,
            at_pointer,
        ));
        self.render_menu(ui);
    }

    // ---- Who's watching? -----------------------------------------------------

    /// The full-screen profile picker (at start, and from the nav bar).
    fn open_profiles(&mut self, ui: &AppWindow) {
        self.close_menu(ui);
        let ps = self.services.settings().profiles;
        self.profiles = Some(ProfilePage::new(&ps));
        PROFILES_OPEN.with(|o| o.set(true));
        self.render_profiles(ui);
    }

    fn close_profiles(&mut self, ui: &AppWindow) {
        if self.profiles.take().is_none() {
            return;
        }
        PROFILES_OPEN.with(|o| o.set(false));
        ui.set_profiles_view(ProfilesView::default());
        self.sync_top(ui);
    }

    fn render_profiles(&self, ui: &AppWindow) {
        let Some(p) = self.profiles.as_ref() else {
            return;
        };
        let ps = self.services.settings().profiles;
        let tiles: Vec<ProfileTile> = ps
            .list
            .iter()
            .enumerate()
            .map(|(i, q)| ProfileTile {
                name: q.name.as_str().into(),
                initial: profiles::initial(&q.name).into(),
                icon: profiles::icon_of(q),
                color: i32::from(profiles::color_of(q, i)),
                kids: q.kids,
                current: q.id == ps.active,
            })
            .collect();
        // Rows change in place, so the tiles keep their animations.
        if self.profile_tiles.row_count() != tiles.len() {
            self.profile_tiles.set_vec(tiles);
        } else {
            for (i, t) in tiles.into_iter().enumerate() {
                if self.profile_tiles.row_data(i).as_ref() != Some(&t) {
                    self.profile_tiles.set_row_data(i, t);
                }
            }
        }
        let mut v = ProfilesView {
            open: true,
            manage: p.manage,
            can_add: p.can_add(&ps),
            ..Default::default()
        };
        if let Some(e) = p.editor.as_ref() {
            v.editing = true;
            v.edit_new = e.edit.id.is_none();
            v.edit_main = e.main;
            v.edit_icon = e.edit.icon.map_or(-1, i32::from);
            v.edit_color = i32::from(e.edit.color);
            v.edit_kids = e.edit.kids;
            v.name_editing = e.name_editing;
            v.confirm_delete = e.confirm_delete;
        }
        ui.set_profiles_view(v);
        let (lane, col) = p.focus();
        set_focus(
            ui,
            FocusScopeId::Profiles,
            focus::Focus::new(lane, col),
            true,
        );
    }

    fn profiles_action(&mut self, ui: &AppWindow, action: ProfilesAction) {
        match action {
            ProfilesAction::None => self.render_profiles(ui),
            ProfilesAction::Close => self.close_profiles(ui),
            ProfilesAction::Switch(id) => {
                self.close_profiles(ui);
                if id != self.active_library {
                    self.switch_profile(ui, &id);
                }
            }
            ProfilesAction::EditName(name) => {
                ui.global::<ProfilesBridge>().set_name(name.into());
                self.render_profiles(ui);
            }
            ProfilesAction::Save(edit) => self.save_profile(ui, edit),
            ProfilesAction::Delete(id) => {
                use mp_core::settings::settings::MAIN_PROFILE;
                if id == MAIN_PROFILE {
                    return;
                }
                if self.active_library == id {
                    self.switch_profile(ui, MAIN_PROFILE);
                }
                self.services.update_settings(|s| {
                    s.remove_profile(&id);
                });
                self.delete_profile_files(&id);
                render_profile_badge(ui, &self.services);
                let ps = self.services.settings().profiles;
                if let Some(p) = self.profiles.as_mut() {
                    p.saved(&ps, None);
                }
                self.render_profiles(ui);
                let _ = self.cloud.send(cloud::Request::SyncSoon);
            }
        }
    }

    /// Save the profile editor: a new profile, or changes to one.
    fn save_profile(&mut self, ui: &AppWindow, edit: profiles::Edit) {
        use mp_core::settings::settings::MAIN_PROFILE;
        let name = ui.global::<ProfilesBridge>().get_name().to_string();
        let before = self.services.profile();
        let mut saved_id = edit.id.clone();
        self.services.update_settings(|s| match &edit.id {
            Some(id) => {
                if let Some(p) = s.profiles.list.iter_mut().find(|p| p.id == *id) {
                    p.name = name.clone();
                    p.icon = edit.icon;
                    p.color = Some(edit.color);
                    if p.id != MAIN_PROFILE {
                        p.kids = edit.kids;
                    }
                }
            }
            None => {
                saved_id = s
                    .profiles
                    .add_with(&name, edit.kids, edit.icon, Some(edit.color));
            }
        });
        let after = self.services.profile();
        if after.kids != before.kids {
            // The profile in use became (or stopped being) a kids profile.
            self.profile_changed(ui);
        } else {
            render_profile_badge(ui, &self.services);
        }
        let ps = self.services.settings().profiles;
        if let Some(p) = self.profiles.as_mut() {
            p.saved(&ps, saved_id.as_deref());
        }
        self.render_profiles(ui);
        let _ = self.cloud.send(cloud::Request::SyncSoon);
    }

    /// Delete a removed profile's library folder.
    fn delete_profile_files(&self, id: &str) {
        let lib = services::library_path(&self.services.paths, id);
        if let Some(dir) = lib.parent()
            && let Err(e) = std::fs::remove_dir_all(dir)
        {
            tracing::warn!("delete profile {id}: {e}");
        }
    }

    /// Use another profile: its own library, and the family catalog for a
    /// kids profile. Pages showing the old profile's state close.
    fn switch_profile(&mut self, ui: &AppWindow, id: &str) {
        if let Err(e) = self.services.switch_profile(id) {
            tracing::warn!("switch profile: {e}");
            return;
        }
        self.active_library = id.to_owned();
        self.profile_changed(ui);
        let _ = self.cloud.send(cloud::Request::SyncSoon);
    }

    /// The profile in use (or its kids setting) changed: start Home over.
    fn profile_changed(&mut self, ui: &AppWindow) {
        render_profile_badge(ui, &self.services);
        self.close_surprise(ui);
        self.detail_back.clear();
        if self.detail.is_some() {
            self.close_detail(ui);
        }
        if self.discover.is_some() {
            self.close_discover(ui);
        }
        if let Some(tx) = &self.requests {
            let _ = tx.send(Request::LoadHome);
        }
    }

    fn render_menu(&self, ui: &AppWindow) {
        let Some(m) = self.menu.as_ref() else { return };
        let items: Vec<MenuItemData> = m
            .entries
            .iter()
            .map(|e| MenuItemData {
                label: e.label.as_str().into(),
                icon: e.icon.into(),
            })
            .collect();
        ui.set_menu(MenuView {
            open: true,
            at_pointer: m.at_pointer,
            title: m.title.as_str().into(),
            subtitle: m.subtitle.as_str().into(),
            items: models::keep(&ui.get_menu().items, ModelRc::new(VecModel::from(items))),
        });
        set_focus(
            ui,
            FocusScopeId::Menu,
            focus::Focus::new(m.focused(), 0),
            true,
        );
    }

    fn close_menu(&mut self, ui: &AppWindow) {
        if self.menu.take().is_none() {
            return;
        }
        let mut v = ui.get_menu();
        v.open = false;
        ui.set_menu(v);
        self.sync_top(ui);
    }

    fn menu_outcome(&mut self, ui: &AppWindow, out: MenuOutcome) {
        match out {
            MenuOutcome::Stay => self.render_menu(ui),
            MenuOutcome::Close => self.close_menu(ui),
            MenuOutcome::Pick(action) => {
                let Some(m) = self.menu.clone() else { return };
                self.close_menu(ui);
                let progress = self.home.progress_of(m.item, m.episode);
                match action {
                    MenuAction::Play => self.choose_source(ui, m.item, m.episode),
                    MenuAction::Details => self.open_detail(ui, m.item, m.episode, progress),
                    MenuAction::ToggleList => {
                        self.toggle_list(ui, m.item);
                        self.sync_top(ui);
                    }
                    MenuAction::ToggleWatched => {
                        self.home.toggle_watched(ui, m.item);
                        self.sync_top(ui);
                    }
                    MenuAction::RemoveFromContinue => self.forget_continue(ui, m.item, false),
                    MenuAction::ResetProgress => self.forget_continue(ui, m.item, true),
                    MenuAction::EpisodePlay
                    | MenuAction::EpisodeChooseSource
                    | MenuAction::EpisodeToggleWatched
                    | MenuAction::EpisodeRemoveProgress
                    | MenuAction::EpisodeWatchedUpTo => {
                        if let Some(ep) = m.episode {
                            self.episode_menu_pick(ui, m.item, ep, action);
                        }
                    }
                }
            }
        }
    }

    /// The episode ⋯ menu (title page) picked `action` for episode `ep`.
    fn episode_menu_pick(&mut self, ui: &AppWindow, item: u32, ep: (u32, u32), action: MenuAction) {
        let Some(d) = self.detail.as_mut().filter(|d| d.item == item) else {
            return;
        };
        let Some(index) = d.episodes.iter().position(|e| (e.season, e.number) == ep) else {
            return;
        };
        match action {
            MenuAction::EpisodePlay => {
                let a = d.play_episode_at(index);
                self.detail_action(ui, a);
            }
            MenuAction::EpisodeChooseSource => {
                let a = d.choose_source_at(index);
                self.detail_action(ui, a);
            }
            MenuAction::EpisodeToggleWatched => {
                let on = !d.ep_watched.contains(&ep);
                let eps = vec![d.episodes[index].clone()];
                self.set_episodes_watched(ui, eps, on);
            }
            MenuAction::EpisodeWatchedUpTo => {
                let eps = d.episodes_up_to(index);
                self.set_episodes_watched(ui, eps, true);
            }
            MenuAction::EpisodeRemoveProgress => {
                let e = d.episodes[index].clone();
                d.ep_progress.remove(&ep);
                if let (Some(lib), Some((_, id))) =
                    (self.services.library.as_ref(), d.source.clone())
                {
                    let video_id = e
                        .video_id
                        .clone()
                        .unwrap_or_else(|| format!("{id}:{}:{}", e.season, e.number));
                    if let Err(err) = lib.clear_progress(&id, &video_id) {
                        tracing::warn!("remove progress {video_id}: {err}");
                    }
                    let _ = self.cloud.send(cloud::Request::SyncSoon);
                    self.load_episode_state();
                    if let Some(tx) = &self.requests {
                        let _ = tx.send(Request::LoadHome);
                    }
                }
            }
            _ => {}
        }
        self.render_detail(ui);
    }

    /// Mark episodes of the open title watched or unwatched, in the library
    /// (shared with paired devices). Watched episodes lose their resume point.
    fn set_episodes_watched(&mut self, ui: &AppWindow, eps: Vec<detail::DetailEpisode>, on: bool) {
        let Some(d) = self.detail.as_mut() else {
            return;
        };
        let Some((kind, id)) = d.source.clone() else {
            // Mock titles: only in memory.
            for e in &eps {
                let k = (e.season, e.number);
                if on {
                    d.ep_watched.insert(k);
                } else {
                    d.ep_watched.remove(&k);
                }
            }
            self.render_detail(ui);
            return;
        };
        if let Some(lib) = self.services.library.as_ref() {
            let it = self.home.item(d.item);
            let mut meta = mp_core::library::ItemMeta::new(
                id.clone(),
                kind,
                it.map(|i| i.title.clone()).unwrap_or_default(),
            );
            meta.poster = it.and_then(|i| i.poster_url.clone());
            meta.background = it.and_then(|i| i.backdrop_url.clone());
            let now = mp_core::library::now_ms();
            for e in &eps {
                let video_id = e
                    .video_id
                    .clone()
                    .unwrap_or_else(|| format!("{id}:{}:{}", e.season, e.number));
                let r = if on {
                    let video = mp_core::library::VideoRef {
                        video_id: video_id.clone(),
                        season: Some(e.season),
                        episode: Some(e.number),
                    };
                    let _ = lib.clear_progress(&id, &video_id);
                    lib.mark_watched(&meta, &video, now)
                } else {
                    lib.mark_unwatched_at(&id, &video_id, now)
                };
                if let Err(err) = r {
                    tracing::warn!("mark watched {video_id}: {err}");
                }
            }
            let _ = self.cloud.send(cloud::Request::SyncSoon);
        }
        self.load_episode_state();
        self.render_detail(ui);
        if let Some(tx) = &self.requests {
            let _ = tx.send(Request::LoadHome);
        }
    }

    /// Watched marks and resume points of the open title's episodes.
    fn load_episode_state(&mut self) {
        let (Some(d), Some(lib)) = (self.detail.as_mut(), self.services.library.as_ref()) else {
            return;
        };
        let Some((_, id)) = d.source.clone() else {
            return;
        };
        d.ep_watched = lib
            .watched_for_item(&id)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|w| Some((w.video.season?, w.video.episode?)))
            .collect();
        d.ep_progress = lib
            .item_progress(&id)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| Some(((p.video.season?, p.video.episode?), p.fraction() as f32)))
            .collect();
    }

    /// Add to or remove from My List, saved in the library (and shared
    /// with paired devices).
    fn toggle_list(&mut self, ui: &AppWindow, item: u32) {
        // Show the change at once; the library write (which can wait on a
        // sync or progress save holding the database) runs off the UI thread.
        self.home.toggle_list(ui, item);
        let (Some(lib), Some(it)) = (self.services.library.clone(), self.home.item(item)) else {
            return;
        };
        let Some((kind, id)) = it.source.clone() else {
            return;
        };
        let now = mp_core::library::now_ms();
        let add = self.home.in_list(item).then(|| {
            let mut meta = mp_core::library::ItemMeta::new(id.clone(), kind, it.title.clone());
            meta.poster = it.poster_url.clone();
            meta.background = it.backdrop_url.clone();
            meta.year = (it.year > 0).then(|| it.year.to_string());
            meta
        });
        let cloud = self.cloud.clone();
        std::thread::spawn(move || {
            let r = match &add {
                Some(meta) => lib.add_to_library(meta, now),
                None => lib.remove_from_library(&id, now),
            };
            if let Err(e) = r {
                tracing::warn!("my list: {e}");
            }
            let _ = cloud.send(cloud::Request::SyncSoon);
        });
    }

    /// Remove a title from Continue watching, in the library too so it
    /// stays gone after a restart and on paired devices (until it is played
    /// again). `reset` also forgets its resume points.
    fn forget_continue(&mut self, ui: &AppWindow, item: u32, reset: bool) {
        self.home.remove_from_continue(ui, item, reset);
        self.sync_top(ui);
        let (Some(lib), Some((_, id))) = (
            self.services.library.as_ref(),
            self.home.item(item).and_then(|i| i.source.clone()),
        ) else {
            return;
        };
        if reset {
            for p in lib.item_progress(&id).unwrap_or_default() {
                if let Err(e) = lib.clear_progress(&id, &p.video.video_id) {
                    tracing::warn!("reset progress {id}: {e}");
                }
            }
        }
        if let Err(e) = lib.dismiss_continue_watching(&id, mp_core::library::now_ms()) {
            tracing::warn!("remove from continue watching {id}: {e}");
        }
        let _ = self.cloud.send(cloud::Request::SyncSoon);
    }

    /// Apply one event from the playback worker.
    fn playback_event(&mut self, ui: &AppWindow, ev: playback::Event) {
        use playback::Event as E;
        if let E::LibraryChanged = ev {
            // Episode marks and progress on an open title page.
            if self.detail.is_some() {
                self.load_episode_state();
                if self.session.is_none() {
                    self.render_detail(ui);
                }
            }
            // Rebuild the home rows so "continue watching" is current.
            if self.session.is_none()
                && let Some(tx) = &self.requests
            {
                let _ = tx.send(Request::LoadHome);
            }
            return;
        }
        let seq = match &ev {
            E::Episodes { seq, .. }
            | E::Status { seq, .. }
            | E::Sources { seq, .. }
            | E::Ready { seq, .. }
            | E::Failed { seq, .. }
            | E::Subtitles { seq, .. }
            | E::Segments { seq, .. } => *seq,
            E::LibraryChanged => return,
            E::CloudList(result) => {
                if let Some(p) = self.settings.as_mut() {
                    p.cloud_list(result.clone());
                    self.render_settings(ui);
                }
                return;
            }
            E::CloudFiles { item, result } => {
                if let Some(p) = self.settings.as_mut() {
                    p.cloud_files(item, result.clone());
                    self.render_settings(ui);
                }
                return;
            }
        };
        if seq != self.play_gen {
            return;
        }
        let Some(s) = self.session.as_mut() else {
            return;
        };
        match ev {
            E::Episodes {
                episodes, index, ..
            } => s.set_episodes(episodes, index),
            E::Status { text, .. } => s.set_status(Some(text), false),
            E::Sources { list, .. } => {
                s.set_sources(list.into_iter().map(|r| (r.label, r.detail)).collect(), 0)
            }
            E::Failed { message, .. } => s.set_status(Some(message), true),
            E::Ready {
                url,
                headers,
                start,
                subtitles,
                source,
                ..
            } => {
                s.source = source;
                s.set_status(None, false);
                s.new_video();
                self.pending_subs = subtitles;
                self.load_url(
                    &url,
                    LoadOptions {
                        start,
                        http_headers: headers,
                        audio_file: None,
                    },
                );
            }
            E::Segments { list, .. } => {
                tracing::info!(?list, "skip segments found");
                s.set_found_segments(list);
            }
            E::Subtitles { list, .. } => {
                if self.loaded {
                    for sub in &list {
                        let _ = self.player.add_subtitle(&sub.url, &sub.title, &sub.lang);
                    }
                    self.track_sig = (usize::MAX, usize::MAX);
                } else {
                    self.pending_subs.extend(list);
                }
            }
            E::LibraryChanged | E::CloudList(_) | E::CloudFiles { .. } => {}
        }
        self.render_player(ui);
    }

    /// Once a file is loaded: add external subtitles, read tracks and
    /// chapters (again whenever their count changes).
    fn sync_file_info(&mut self) {
        let Some(s) = self.session.as_mut() else {
            return;
        };
        if !s.real {
            return;
        }
        if !self.loaded {
            self.loaded = true;
            for sub in self.pending_subs.drain(..) {
                if let Err(e) = self.player.add_subtitle(&sub.url, &sub.title, &sub.lang) {
                    tracing::debug!("sub-add {}: {e}", sub.url);
                }
            }
        }
        if self.last_tracks.elapsed() < Duration::from_millis(900) {
            return;
        }
        self.last_tracks = Instant::now();
        let tracks = self.player.tracks();
        let chapters = self.player.chapters();
        let sig = (tracks.len(), chapters.len());
        if sig == self.track_sig {
            // Same lists; only the selection may have changed.
            let a = tracks
                .iter()
                .filter(|t| t.kind == TrackKind::Audio)
                .position(|t| t.selected);
            let sub = tracks
                .iter()
                .filter(|t| t.kind == TrackKind::Subtitle)
                .position(|t| t.selected)
                .map_or(0, |i| i + 1);
            if let Some(a) = a {
                s.audio = a;
            }
            s.subtitles = sub;
            return;
        }
        self.track_sig = sig;
        let audio: Vec<&TrackInfo> = tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Audio)
            .collect();
        let subs: Vec<&TrackInfo> = tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Subtitle)
            .collect();
        let audio_sel = audio.iter().position(|t| t.selected).unwrap_or(0);
        let sub_sel = subs.iter().position(|t| t.selected).map_or(0, |i| i + 1);
        let audio_list = audio.iter().map(|t| track_choice(t)).collect();
        let mut sub_list = vec![session::Track::off()];
        sub_list.extend(subs.iter().map(|t| track_choice(t)));
        s.set_tracks(audio_list, audio_sel, sub_list, sub_sel);
        // No subtitles in the preferred language: look online, once.
        if s.live && !s.trailer && !self.subs_searched {
            self.subs_searched = true;
            let settings = self.services.settings();
            let want = settings
                .languages
                .subtitles
                .first()
                .map(|l| Language::parse(l).code);
            if let Some(want) = want
                && settings.subtitles.search_online
                && !subs.iter().any(|t| {
                    t.lang
                        .as_deref()
                        .is_some_and(|l| Language::parse(l).code == want)
                })
            {
                let _ = self
                    .play
                    .send(playback::Request::FindSubtitles { lang: want });
            }
        }
        if !chapters.is_empty() {
            s.set_chapters(&chapters);
        }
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
                    set_fullscreen(ui, f);
                    Ok(())
                }
                Effect::PlayEpisode(i) => {
                    let live = self.session.as_ref().is_some_and(|s| s.live);
                    if live {
                        let ep = self
                            .session
                            .as_ref()
                            .and_then(|s| s.episodes.get(i))
                            .map(|e| (e.season, e.number));
                        if let (Some((season, number)), Some(s)) = (ep, self.session.as_mut()) {
                            if s.real {
                                let _ = self.play.send(playback::Request::Progress {
                                    position: s.position,
                                    duration: s.duration,
                                    paused: true,
                                });
                            }
                            s.set_status(Some("Loading the next episode…".into()), false);
                            s.set_sources(Vec::new(), 0);
                            self.pending_subs.clear();
                            self.play_gen += 1;
                            let _ = self.play.send(playback::Request::Episode {
                                seq: self.play_gen,
                                season,
                                number,
                            });
                        }
                        self.player.stop()
                    } else {
                        // Mock "next episode": the same trailer again.
                        self.load_video();
                        Ok(())
                    }
                }
                Effect::SetAudioTrack(id) => {
                    self.remember_show_language(true, id);
                    self.player.set_audio_track(id)
                }
                Effect::SetSubtitleTrack(id) => {
                    self.remember_show_language(false, id);
                    self.player.set_subtitle_track(id)
                }
                Effect::SetProp(k, v) => self.player.set_string(k, &v),
                Effect::SetNightMode(on) => {
                    // Remember it for next time (Settings > Audio & subtitles).
                    if self.services.settings().playback.night_mode != on {
                        self.services
                            .update_settings(|s| s.playback.night_mode = on);
                    }
                    self.player.set_string("af", &self.audio_filters())
                }
                Effect::SetDialogueBoost(on) => {
                    if self.services.settings().playback.dialogue_boost != on {
                        self.services
                            .update_settings(|s| s.playback.dialogue_boost = on);
                    }
                    self.player.set_string("af", &self.audio_filters())
                }
                Effect::SetPip(on) => {
                    self.set_pip(ui, on);
                    Ok(())
                }
                Effect::PickSource(i) => {
                    if let Some(s) = self.session.as_mut() {
                        let position = s.position;
                        s.set_status(Some("Switching source…".into()), false);
                        self.play_gen += 1;
                        let _ = self.play.send(playback::Request::Pick {
                            seq: self.play_gen,
                            index: i,
                            position,
                        });
                    }
                    self.player.stop()
                }
                Effect::Leave => {
                    self.leave_player(ui);
                    Ok(())
                }
                Effect::ChangeSource => {
                    self.leave_player(ui);
                    if let Some(d) = self.detail.as_mut() {
                        d.change_source();
                        self.render_detail(ui);
                    }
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
        if let Some(r) = crash::take_send_result()
            && let Some(p) = self.settings.as_mut()
        {
            p.crash_sent(r);
            if let Some(ui) = self.ui() {
                self.render_settings(&ui);
            }
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64();
        self.last_tick = now;
        let Some(ui) = self.ui() else { return };
        // Android: a long time in the background (Home button) closes the
        // app, so it hands its memory back to the TV (Fire TV slowed down
        // while it sat there). Progress is saved first.
        #[cfg(target_os = "android")]
        if !self.closing
            && android::background_for().is_some_and(|d| d >= android::BACKGROUND_EXIT_AFTER)
            && !(phone::phone()
                && self.prefs.background_audio
                && self.session.as_ref().is_some_and(|s| !s.paused))
        {
            tracing::info!("closing after a long time in the background");
            self.closing = true;
            if self.session.is_some() {
                self.leave_player(&ui);
            }
            slint::Timer::single_shot(Duration::from_secs(3), android::leave);
            return;
        }
        #[cfg(windows)]
        let web_msgs = match self.trailer_web.as_mut() {
            Some(w) => {
                w.place(&ui);
                let mut m = w.messages();
                // A web view that never loads (WebView2 missing or
                // broken) must not leave a frozen box on screen.
                if w.timed_out() {
                    m.push(trailer_web::WebMsg::Error("timeout".into()));
                }
                m
            }
            None => Vec::new(),
        };
        #[cfg(windows)]
        {
            for m in web_msgs {
                match m {
                    trailer_web::WebMsg::Ready => {
                        if let Some(s) = self.session.as_mut() {
                            s.set_status(None, false);
                        }
                    }
                    trailer_web::WebMsg::Ended | trailer_web::WebMsg::Close => {
                        self.leave_player(&ui);
                        break;
                    }
                    trailer_web::WebMsg::Error(code) => {
                        // Hide the web view so the message and button show.
                        self.trailer_web = None;
                        ui.global::<TrailerBridge>().set_web(false);
                        let why = if code == "timeout" {
                            "The trailer didn't load.".to_owned()
                        } else {
                            format!("This trailer can't be played here.\n(YouTube error {code})")
                        };
                        if let Some(s) = self.session.as_mut() {
                            s.set_status(Some(why), true);
                        }
                        break;
                    }
                }
            }
        }
        if self.episode_notice_until.is_some_and(|t| now >= t) {
            self.episode_notice_until = None;
            if self.notice == Some(Notice::Episode) {
                self.notice = None;
                self.render_notice(&ui);
            }
        }
        if self.surprise_open && self.surprise.release() {
            self.render_surprise(&ui);
        }
        if self.surprise_open && self.surprise.settle() {
            let id = self.surprise.pick.as_ref().map(|p| p.item.id);
            if id.is_some() && self.surprise_trailer.as_ref().map(|t| t.0) == id {
                self.surprise.set_trailer(true);
            }
            self.render_surprise(&ui);
            self.surprise_backdrop(&ui);
        }
        // Show a detail page still waiting on slow art once its wait is up.
        if self
            .detail
            .as_ref()
            .is_some_and(|d| !d.revealed && d.opened.elapsed() >= detail::REVEAL_TIMEOUT)
        {
            self.render_detail(&ui);
        }
        self.update_discord();
        // Fullscreen can also change outside the app's buttons (the OS).
        let full = ui.window().is_fullscreen();
        if full != ui.global::<HomeBridge>().get_fullscreen() {
            ui.global::<HomeBridge>().set_fullscreen(full);
        }
        if let Some(s) = self.session.as_mut()
            && s.fullscreen != full
            && Some(full) != self.last_full
        {
            s.fullscreen = full;
        }
        self.last_full = Some(full);
        // Hide the pointer with the controls while playing (Slint's own
        // cursor only changes on the next move, which shows them again).
        let hide_cursor = self.session.as_ref().is_some_and(|s| {
            !s.overlay
                && !s.paused
                && s.panel == session::Panel::None
                && !(s.trailer && TRAILER_POPUP)
        });
        if hide_cursor != self.cursor_hidden {
            self.cursor_hidden = hide_cursor;
            #[cfg(not(target_os = "android"))]
            {
                use slint::winit_030::WinitWindowAccessor;
                ui.window()
                    .with_winit_window(|w| w.set_cursor_visible(!hide_cursor));
            }
        }
        self.phone_tick(&ui);
        // Keep the screen on while something plays.
        set_awake(
            self.session
                .as_ref()
                .is_some_and(|s| !s.paused && self.loaded),
        );
        if self.session.is_none() {
            self.was_minimized = false;
            return;
        }
        // Pause when the window is minimised (only on the way down, so
        // pressing play from the taskbar preview still works).
        let minimized = ui.window().is_minimized();
        // Android: the Home button (or another app) always pauses, like
        // other TV apps; nothing should keep playing out of sight.
        // Phones may keep playing out of sight (Settings > Playback), but
        // closing the floating video window pauses.
        #[cfg(target_os = "android")]
        let minimized = minimized
            || (android::background_for().is_some()
                && !(phone::phone() && self.prefs.background_audio && !self.phone.was_pip));
        let pause_on_minimize = self.prefs.pause_on_minimize || cfg!(target_os = "android");
        if minimized && !self.was_minimized && pause_on_minimize {
            let fx = self
                .session
                .as_mut()
                .map(Session::pause)
                .unwrap_or_default();
            self.apply(&ui, fx);
        }
        self.was_minimized = minimized;
        let p = &self.player;
        let reported = p.property_f64("duration").map(|duration| Reported {
            position: p.property_f64("time-pos").unwrap_or(0.0),
            duration,
            paused: p.is_paused(),
            buffered: p.property_f64("demuxer-cache-time"),
            eof: p.property_string("eof-reached").is_some_and(|v| v == "yes"),
        });
        // Previews hold off while the player waits for data.
        self.previews.set_buffering(
            p.property_string("paused-for-cache")
                .is_some_and(|v| v == "yes"),
        );
        if reported.is_some() {
            self.load_started = None;
        } else if self
            .load_started
            .is_some_and(|t| t.elapsed() >= LOAD_TIMEOUT)
        {
            self.load_started = None;
            let why = self.why_not_playing();
            tracing::warn!("stream didn't start: {why}");
            if let Some(s) = self.session.as_mut() {
                s.set_status(Some(why), true);
            }
        }
        if let Some(s) = self.session.as_mut() {
            let fx = s.tick(dt, reported);
            self.apply(&ui, fx);
        }
        self.sync_file_info();
        // Save the resume point every 10 s while a real item plays, and
        // right away when it pauses or resumes (for Trakt).
        if let Some(s) = self.session.as_ref()
            && s.live
            && !s.trailer
            && s.real
            && (self.last_progress.elapsed() >= Duration::from_secs(10)
                || self.last_paused != Some(s.paused))
        {
            self.last_progress = Instant::now();
            self.last_paused = Some(s.paused);
            let _ = self.play.send(playback::Request::Progress {
                position: s.position,
                duration: s.duration,
                paused: s.paused,
            });
        }
        self.render_player(&ui);
    }

    /// A stream that never started: the render context's error, or the
    /// last errors in mpv's log.
    fn why_not_playing(&self) -> String {
        if self.player.is_exo() {
            return match self.player.exo_error() {
                Some(e) => format!("The video couldn't play: {e}"),
                None => "The video didn't start in time.".into(),
            };
        }
        if !self.renderer_ready.get() {
            let detail = self
                .render_error
                .borrow()
                .clone()
                .unwrap_or_else(|| "the video surface was never set up".into());
            return format!("The video player couldn't start: {detail}");
        }
        let log = std::fs::read_to_string(mpv_log_file()).unwrap_or_default();
        let errors: Vec<&str> = log
            .lines()
            .filter(|l| l.contains("][e][") || l.contains("][f]["))
            .filter(|l| !l.contains("ytdl") && !l.contains("youtube-dl"))
            .map(|l| l.splitn(2, "][e][").last().unwrap_or(l))
            .map(|l| l.splitn(2, "][f][").last().unwrap_or(l))
            .collect();
        match errors.len() {
            0 => "The stream didn't start. The server didn't send any video".into(),
            n => {
                let mut msg = errors[n.saturating_sub(2)..].join(" · ");
                if msg.len() > 220 {
                    let mut cut = 220;
                    while !msg.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    msg.truncate(cut);
                }
                format!("The stream didn't start: {msg}")
            }
        }
    }

    /// Show (or clear) what is playing on Discord.
    fn update_discord(&mut self) {
        let presence = self
            .session
            .as_ref()
            .filter(|s| s.live && !s.trailer)
            .map(|s| {
                let line = s
                    .episode
                    .and_then(|i| s.episodes.get(i))
                    .map(|e| {
                        if e.title.is_empty() {
                            format!("S{} E{}", e.season, e.number)
                        } else {
                            format!("S{} E{} · {}", e.season, e.number, e.title)
                        }
                    })
                    .unwrap_or_default();
                discord::Presence {
                    title: s.title.clone(),
                    line,
                    paused: s.paused,
                    position: s.position,
                    duration: s.duration,
                }
            });
        self.discord.update(
            self.prefs.discord && experimental::enabled(),
            self.discord_id.as_deref(),
            presence,
        );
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

    /// Titles that open pages refer to by card id, with the title itself.
    fn open_items(&self) -> Vec<(u32, catalog::Item)> {
        let mut ids = vec![self.playing_item];
        ids.extend(self.detail.as_ref().map(|d| d.item));
        ids.extend(self.detail_back.iter().map(|b| b.0));
        if let Some(d) = self.discover.as_ref() {
            ids.extend(d.items.iter().copied());
        }
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter()
            .filter_map(|id| {
                let it = self.home.item(id)?;
                it.source.is_some().then(|| (id, it.clone()))
            })
            .collect()
    }

    /// After a Home rebuild: give the titles from [`Self::open_items`] their
    /// new ids (or keep them as extra titles when no row has them now).
    fn remap_items(&mut self, open: Vec<(u32, catalog::Item)>) {
        let map: std::collections::HashMap<u32, u32> = open
            .into_iter()
            .map(|(old, it)| (old, self.home.add_extra(it)))
            .collect();
        let new = |id: u32| map.get(&id).copied().unwrap_or(id);
        self.playing_item = new(self.playing_item);
        if let Some(d) = self.detail.as_mut() {
            d.item = new(d.item);
        }
        for b in &mut self.detail_back {
            b.0 = new(b.0);
        }
        if let Some(d) = self.discover.as_mut() {
            for id in &mut d.items {
                *id = new(*id);
            }
        }
    }

    /// Apply one event from the network worker.
    fn source_event(&mut self, ui: &AppWindow, ev: Event) {
        match ev {
            Event::NoAddons => {
                ui.set_install_busy(false);
                self.home.set_mode(ui, Mode::Empty);
            }
            Event::MyList(ids) => self.home.set_my_list(ui, ids),
            Event::Calendar(rows, entries) => {
                self.home.set_calendar(ui, rows);
                self.episode_reminder(ui, &entries);
            }
            Event::Home(catalog, sources) => {
                ui.set_install_busy(false);
                ui.set_install_message(SharedString::new());
                // Card ids are handed out afresh with every rebuild (e.g.
                // Continue watching changed after playback): keep open
                // pages pointing at the same titles.
                let open = self.open_items();
                self.home.set_catalog(ui, catalog, sources);
                self.remap_items(open);
            }
            Event::Browse { query, result, .. } => {
                let ids = result.map(|metas| {
                    metas
                        .into_iter()
                        .map(|m| self.home.catalog.intern(m))
                        .collect()
                });
                self.discover_page(ui, query, ids);
            }
            Event::LoadFailed(why) => {
                tracing::warn!("home: {why}");
                ui.set_install_busy(false);
                ui.set_install_error(true);
                ui.set_install_message(format!("Couldn't load catalogs: {why}").into());
                self.home.set_mode(ui, Mode::Empty);
            }
            Event::Installed { name } => {
                if let Some(p) = self.settings.as_mut() {
                    p.addon_installed(name.clone());
                    p.set_addons(Self::addon_views());
                    self.render_settings(ui);
                }
                ui.set_install_message(format!("Installed {name}. Loading its catalogs…").into());
                ui.set_install_url(SharedString::new());
            }
            Event::InstallFailed(why) => {
                if let Some(p) = self.settings.as_mut() {
                    p.addon_failed(format!("Couldn't install that add-on: {why}"));
                    self.render_settings(ui);
                }
                ui.set_install_busy(false);
                ui.set_install_error(true);
                ui.set_install_message(format!("Couldn't install that add-on: {why}").into());
            }
            // Art fetched for an older set of home rows: the id now
            // belongs to another title, so drop it.
            Event::Poster { item, key, .. }
            | Event::CardThumb { item, key, .. }
            | Event::Backdrop { item, key, .. }
                if !self.home.same_title(item, &key) => {}
            Event::Poster { item, image, .. } => {
                self.home.add_poster(item, image);
                self.surprise_poster(item);
                if let Some(d) = self.discover.as_ref() {
                    let img = self.home.art.poster.get(&item).cloned().unwrap_or_default();
                    for (i, _) in d.items.iter().enumerate().filter(|(_, id)| **id == item) {
                        if let Some(mut c) = self.discover_cards.row_data(i) {
                            c.art = img.clone();
                            self.discover_cards.set_row_data(i, c);
                        }
                    }
                }
            }
            Event::CardThumb { item, image, .. } => self.home.add_thumb(item, image),
            Event::Backdrop { item, image, .. } => {
                self.home.add_backdrop(ui, item, image);
                if self.surprise_open && !self.surprise.spinning() {
                    self.surprise_backdrop(ui);
                }
                if self.detail.as_ref().is_some_and(|d| d.item == item) {
                    self.render_detail(ui);
                }
                if self.discover.as_ref().and_then(Discover::selected_item) == Some(item) {
                    self.render_discover(ui);
                }
            }
            Event::Trailer { youtube, result } => self.trailer_ready(ui, youtube, result),
            Event::OpenTitle(it) => {
                let id = self.home.add_item(*it);
                if let Some(d) = self.detail.as_ref() {
                    self.detail_back.push((d.item, None, d.progress));
                }
                self.open_detail(ui, id, None, None);
            }
            Event::Meta { item, result } => {
                if let Ok(m) = result.as_ref()
                    && self.surprise_open
                    && self
                        .surprise
                        .pick
                        .as_ref()
                        .is_some_and(|p| p.item.id == item)
                    && let Some(yt) = m.trailer_youtube_id()
                {
                    self.surprise_trailer = Some((item, yt.to_owned()));
                    // Shown with the rest of the pick, not mid-spin.
                    if !self.surprise.spinning() {
                        self.surprise.set_trailer(true);
                        self.render_surprise(ui);
                    }
                }
                if let (Some(d), Ok(m)) = (self.discover.as_mut(), result.as_ref())
                    && d.selected_item() == Some(item)
                {
                    d.has_trailer = m.trailer_youtube_id().is_some();
                    self.discover_meta = Some((item, m.clone()));
                    if self.detail.is_none() {
                        self.render_discover(ui);
                    }
                }
                self.detail_event(ui, Event::Meta { item, result })
            }
            ev @ (Event::Streams { .. }
            | Event::Thumb { .. }
            | Event::Enriched { .. }
            | Event::EnrichNone { .. }
            | Event::Reviews { .. }
            | Event::ExtraArt { .. }) => self.detail_event(ui, ev),
            ev @ (Event::SearchStarted { .. }
            | Event::Search { .. }
            | Event::SearchPoster { .. }) => self.search_event(ui, ev),
            Event::LocalProgress => {
                if self.settings.is_some() {
                    self.render_settings(ui);
                }
            }
            Event::LocalScanned { changed } => {
                if changed && let Some(tx) = &self.requests {
                    let _ = tx.send(Request::LoadHome);
                }
                if self.settings.is_some() {
                    self.render_settings(ui);
                }
            }
        }
    }

    fn stats(&self, s: &Session) -> Vec<StatLine> {
        let p = &self.player;
        let real = s.real;
        let get = |name: &str| if real { p.property_string(name) } else { None };
        // Sample values for the mock catalog only; real playback shows a dash.
        let or_mock = |m: &str| if real { "—".to_owned() } else { m.to_owned() };
        let res = match (get("width"), get("height")) {
            (Some(w), Some(h)) => format!("{w}×{h}"),
            _ => or_mock("3840×2160 (mock)"),
        };
        let fps = get("estimated-vf-fps")
            .and_then(|f| f.parse::<f64>().ok())
            .map_or_else(|| or_mock("23.976 (mock)"), |f| format!("{f:.3}"));
        let codec = get("video-codec").unwrap_or_else(|| or_mock("HEVC Main 10 (mock)"));
        let hwdec = get("hwdec-current").unwrap_or_else(|| {
            if real {
                "no".into()
            } else {
                "d3d11va (mock)".into()
            }
        });
        let dropped = get("frame-drop-count").unwrap_or_else(|| or_mock("0 (mock)"));
        let bitrate = get("video-bitrate")
            .and_then(|b| b.parse::<f64>().ok())
            .map_or_else(
                || or_mock("18.4 Mb/s (mock)"),
                |b| format!("{:.1} Mb/s", b / 1e6),
            );
        let audio = s
            .audio_tracks
            .get(s.audio)
            .cloned()
            .unwrap_or_else(session::Track::off);
        // Pixel format and transfer (pq / hlg = HDR).
        let format = match (get("video-params/pixelformat"), get("video-params/gamma")) {
            (Some(f), Some(g)) => {
                let hdr = match g.as_str() {
                    "pq" => " · HDR10 (PQ)",
                    "hlg" => " · HLG",
                    _ => "",
                };
                format!("{f}{hdr}")
            }
            (Some(f), None) => f,
            _ => or_mock("yuv420p10 · HDR10 (mock)"),
        };
        let audio_codec = get("audio-codec-name").unwrap_or_default();
        let buffer = get("demuxer-cache-duration")
            .and_then(|b| b.parse::<f64>().ok())
            .map_or_else(|| "—".into(), |b| format!("{b:.0} s ahead"));
        let source = s
            .sources
            .get(s.source)
            .map(|(l, d)| {
                if d.is_empty() {
                    l.clone()
                } else {
                    format!("{l} · {d}")
                }
            })
            .unwrap_or_else(|| "—".into());
        let mut lines = vec![
            ("Resolution", res),
            ("Frame rate", fps),
            ("Video codec", codec),
            ("Format", format),
            ("Hardware dec.", hwdec),
            ("Dropped", dropped),
            ("Bitrate", bitrate),
            ("Buffer", buffer),
            (
                "Audio",
                if audio_codec.is_empty() {
                    format!("{} · {}", audio.label, audio.detail)
                } else {
                    format!("{} · {audio_codec}", audio.label)
                },
            ),
            ("Source", source),
            ("Speed", session::speed_label(session::SPEEDS[s.speed])),
        ];
        // Adjustments that differ from the defaults.
        for (label, value, changed) in s.adjust.rows() {
            if changed {
                lines.push((
                    match label.as_str() {
                        "Aspect ratio" => "Aspect",
                        "Subtitle size" => "Sub size",
                        "Subtitle position" => "Sub position",
                        "Subtitle delay" => "Sub delay",
                        "Audio delay" => "Audio delay",
                        "Night mode" => "Night mode",
                        "Dialogue boost" => "Dialogue",
                        _ => "Zoom",
                    },
                    value,
                ));
            }
        }
        lines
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
        if s.trailer && TRAILER_POPUP {
            let b = ui.global::<TrailerBridge>();
            b.set_title(s.title.as_str().into());
            b.set_status(s.status.clone().unwrap_or_default().into());
            b.set_error(s.status_error);
            b.set_paused(s.paused);
            let d = s.duration.max(0.0);
            b.set_progress(if d > 0.0 {
                (s.position / d) as f32
            } else {
                0.0
            });
            b.set_time(if d > 0.0 {
                format!("{} / {}", clock(s.position), clock(d)).into()
            } else {
                "".into()
            });
        }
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
            Panel::Sources => "Sources",
            Panel::Adjust => "Picture & subtitles",
            Panel::Sleep => "Sleep timer",
        };
        let panel_items: Vec<PanelItem> = s
            .panel_items()
            .into_iter()
            .map(|(label, detail, selected)| PanelItem {
                label: label.into(),
                detail: detail.into(),
                selected,
                stepper: s.panel == Panel::Adjust,
            })
            .collect();
        let chapters: Vec<f32> = s.chapters().into_iter().map(|c| c as f32).collect();
        // Next-episode art: its still from the title page, else the title's
        // backdrop, else (mock) a sample image.
        let mut next_art = None;
        if let (Some(n), Some(d)) = (s.next_episode(), self.detail.as_ref())
            && d.item == self.playing_item
            && let Some(i) = d
                .episodes
                .iter()
                .position(|e| e.season == n.season && e.number == n.number)
        {
            next_art = self.detail_thumbs.get(&i).cloned();
        }
        let next_art = next_art
            .or_else(|| art.backdrop.get(&self.playing_item).cloned())
            .or_else(|| art.thumb.get(&(self.playing_item % 36 + 1)).cloned())
            .unwrap_or_default();
        let sub = s
            .subtitle_tracks
            .get(s.subtitles)
            .map_or("Off".to_owned(), |t| t.label.clone());
        let audio = s
            .audio_tracks
            .get(s.audio)
            .map_or(String::new(), |t| t.label.clone());
        let (next_remaining, next_seconds) = s.next_countdown();
        let skip = s.skip_button();

        let subtitle_text = glyphs::safe(&self.player.subtitle_text()).into_owned();
        let look = self.player.subtitle_look();
        let rgba = |(r, g, b, a): (u8, u8, u8, u8)| slint::Color::from_argb_u8(a, r, g, b);
        let old = ui.get_player();
        ui.set_player(PlayerView {
            title: s.title.clone().into(),
            episode_line: episode_line.into(),
            has_episodes: s.has_episodes(),
            position: s.position as f32,
            duration: s.duration as f32,
            buffered: s.buffered as f32,
            chapters: models::keep(&old.chapters, ModelRc::new(VecModel::from(chapters))),
            paused: s.paused,
            volume: s.volume as f32,
            muted: s.muted,
            speed: session::SPEEDS[s.speed] as f32,
            show_skip_intro: skip.is_some(),
            skip_label: skip.map_or("", |b| b.1).into(),
            show_next_card: s.next_card_visible() && !s.still_watching,
            next_title: next_title.into(),
            next_line: next_line.into(),
            next_art,
            next_remaining: next_remaining as f32,
            next_seconds: next_seconds.ceil() as i32,
            stats_visible: s.stats,
            stats: models::keep(&old.stats, ModelRc::new(VecModel::from(self.stats(s)))),
            overlay_visible: s.overlay,
            fullscreen: s.fullscreen,
            panel: match s.panel {
                Panel::None => 0,
                Panel::Audio => 1,
                Panel::Subtitles => 2,
                Panel::Speed => 3,
                Panel::Sources => 4,
                Panel::Adjust => 5,
                Panel::Sleep => 6,
            },
            sleep_label: s.sleep_label().into(),
            slept: s.slept,
            still_watching: s.still_watching,
            still_title: s
                .next_episode()
                .map_or(String::new(), |e| {
                    format!("Next: S{} · E{} · {}", e.season, e.number, e.title)
                })
                .into(),
            pip: s.pip,
            window_buttons: !cfg!(target_os = "android"),
            volume_flash: s.volume_flash > 0.0,
            notice: s.notice.clone().into(),
            notice_flash: s.notice_flash > 0.0,
            panel_title: panel_title.into(),
            panel_items: models::keep(&old.panel_items, ModelRc::new(VecModel::from(panel_items))),
            subtitle_label: sub.into(),
            audio_label: audio.into(),
            preview_art: thumb,
            // "Change source" goes back to the title page's picker.
            has_sources: !s.sources.is_empty() && self.detail.is_some(),
            source_label: s
                .sources
                .get(s.source)
                .map_or(String::new(), |x| x.0.clone())
                .into(),
            status: s.status.clone().unwrap_or_default().into(),
            status_error: s.status_error,
            subtitle_text: subtitle_text.into(),
            subtitle_size: look.size,
            subtitle_color: rgba(look.color),
            subtitle_outline: rgba(look.outline),
            subtitle_outline_width: look.outline_width,
            subtitle_box: look.boxed,
            subtitle_lift: look.lift,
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
/// Linux desktop file / Flatpak id.
#[cfg(target_os = "linux")]
const APP_ID: &str = "app.nitebox.Nitebox";

pub(crate) fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        // try_init: on Android a relaunch can run main() again in the
        // same process.
        .try_init()
        .ok();

    // Carry settings, add-ons and library over from the pre-Nitebox folders.
    mp_settings::Paths::migrate_legacy();
    // Panics and native crashes write a report (see crash.rs).
    let crash_dir = crash::dir_in(&mp_settings::Paths::from_env().data_dir);
    crash::install(crash_dir.clone());
    #[cfg(target_os = "android")]
    android::collect_native_crash(&crash_dir);

    // The video is drawn with OpenGL, so require Slint's OpenGL renderer.
    // (On Android the platform is set up by `android_main` instead: Skia on
    // OpenGL ES.)
    #[cfg(not(any(target_os = "android", target_os = "linux")))]
    slint::BackendSelector::new()
        .renderer_name("femtovg".into())
        .require_opengl()
        .select()?;
    // Linux: name the window after the desktop file (app.nitebox.Nitebox) so
    // docks and task bars show the Nitebox icon on Wayland and X11.
    #[cfg(target_os = "linux")]
    slint::BackendSelector::new()
        .renderer_name("femtovg".into())
        .require_opengl()
        .with_winit_window_attributes_hook(|attrs| {
            use slint::winit_030::winit::platform::{
                wayland::WindowAttributesExtWayland, x11::WindowAttributesExtX11,
            };
            let attrs = WindowAttributesExtWayland::with_name(attrs, APP_ID, "nitebox");
            WindowAttributesExtX11::with_name(attrs, APP_ID, "nitebox")
        })
        .select()?;

    let _core = mp_core::Core::new();
    let services = Services::open();
    let ui = AppWindow::new()?;
    // Light effects (no blurred shadows, no always-animating shimmer) on
    // weak GPUs: always on Android TV, opt-in elsewhere with NITEBOX_LITE=1.
    // Some TVs have no font for symbols such as ✓ (see glyphs.rs).
    ui.global::<Theme>()
        .set_symbols(!cfg!(target_os = "android"));
    ui.global::<Theme>().set_lite(
        cfg!(target_os = "android") || std::env::var("NITEBOX_LITE").is_ok_and(|v| v == "1"),
    );
    // Phones and tablets get the touch layout (ui/phone); TVs and PCs keep
    // theirs.
    let is_phone = phone::detect();
    ui.global::<Theme>().set_phone(is_phone);
    ui.global::<Theme>()
        .set_tv(cfg!(target_os = "android") && !is_phone);
    ui.global::<HomeBridge>()
        .set_window_buttons(!cfg!(target_os = "android"));
    render_profile_badge(&ui, &services);
    let player = Player::new()?;
    // Android TV: mpv draws into the native video layer when it exists.
    #[cfg(target_os = "android")]
    android::set_video_player(&player);
    #[cfg(target_os = "android")]
    android::video_layer_use_mpv(
        services.settings().playback.android_player
            == mp_core::settings::settings::AndroidPlayer::Mpv,
    );
    // mpv writes its own log here (rewritten each launch); a stream that
    // never starts is explained from it.
    if let Err(e) = player.set_string("log-file", &mpv_log_file().to_string_lossy()) {
        tracing::debug!("mpv log-file: {e}");
    }
    // FFmpeg on Android has no system CA store: hand mpv the Mozilla roots.
    #[cfg(target_os = "android")]
    if let Some(ca) = android::ca_file() {
        let _ = player.set_string("tls-ca-file", &ca.to_string_lossy());
        let _ = player.set_string("tls-verify", "yes");
    }
    let engine = engine::Engine::new(player.clone());
    apply_player_settings(&engine, &services.settings());
    let (play_tx, play_rx) = playback::spawn(services.clone());
    let (accounts_tx, accounts_rx) = accounts::spawn(services.clone());
    let (cloud_tx, cloud_rx) = cloud::spawn(services.clone());
    let (updates_tx, updates_rx) = update::spawn();
    let renderer: Rc<RefCell<Option<GlRenderer>>> = Rc::default();
    let pending_url: Rc<RefCell<Option<String>>> = Rc::default();
    let renderer_ready: Rc<Cell<bool>> = Rc::default();
    let render_error: Rc<RefCell<Option<String>>> = Rc::default();

    // `--mock` (or MP_MOCK_CATALOG=1) shows the built-in mock catalog with
    // generated art instead of add-on catalogs: a development fallback.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mock = args.iter().any(|a| a == "--mock")
        || std::env::var("MP_MOCK_CATALOG").is_ok_and(|v| v == "1");
    // The sample video is for `--mock` only (or a URL passed by hand).
    let video_url = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .cloned()
        .or_else(|| mock.then(|| DEFAULT_VIDEO.to_owned()));
    tracing::info!(mock, build = env!("CARGO_PKG_VERSION"), "starting");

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
        let mut home = Home::new(catalog, art);
        home.sources = catalog::mock_sources(&home.catalog.items);
        let backdrops = home::ArtSet::spawn_backdrops(home.backdrop_order());
        (home, None, None, Some(backdrops))
    } else {
        tracing::info!(data_dir = %sources::data_dir().display(), "loading add-ons");
        let (tx, rx) = sources::spawn(Some(services.clone()), || {});
        let _ = tx.send(Request::LoadHome);
        // Pick up new or removed files in the local library.
        if !local::folders().is_empty() {
            let _ = tx.send(Request::ScanLocal { full: false });
        }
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

    let discover_cards = Rc::new(VecModel::<CardData>::default());
    let surprise_cards = Rc::new(VecModel::<CardData>::default());
    let profile_tiles = Rc::new(VecModel::<ProfileTile>::default());
    let picker_rows = Rc::new(VecModel::<StreamData>::default());
    ui.global::<SourceList>()
        .set_rows(ModelRc::from(picker_rows.clone()));
    let app = Rc::new(RefCell::new(App {
        ui: ui.as_weak(),
        home,
        player: engine,
        current_url: video_url.clone().unwrap_or_default(),
        video_url,
        pending_url: pending_url.clone(),
        renderer_ready: renderer_ready.clone(),
        render_error: render_error.clone(),
        load_started: None,
        session: None,
        playing_item: 0,
        trailer_pending: None,
        trailer_watch: None,
        #[cfg(windows)]
        trailer_web: None,
        last_tick: Instant::now(),
        requests,
        services: services.clone(),
        play: play_tx,
        play_gen: 0,
        pending_subs: Vec::new(),
        loaded: false,
        last_progress: Instant::now(),
        last_tracks: Instant::now(),
        track_sig: (usize::MAX, usize::MAX),
        settings: None,
        subs_searched: false,
        last_paused: None,
        entry_dialog: None,
        accounts: accounts_tx,
        cloud: cloud_tx,
        qr: None,
        discord: discord::Discord::new(),
        discord_id: services.discord_client_id(),
        prefs: Prefs::of(&services.settings()),
        was_minimized: false,
        phone: phone::PhoneState::default(),
        closing: false,
        last_full: None,
        pip_restore: None,
        detail: None,
        detail_thumbs: HashMap::new(),
        thumbs_requested: HashSet::new(),
        extras_art: HashMap::new(),
        detail_back: Vec::new(),
        active_library: services.profile().id,
        ask_profile: services.settings().profiles.list.len() > 1,
        profiles: None,
        profile_tiles: profile_tiles.clone(),
        menu: None,
        discover: None,
        discover_cards: discover_cards.clone(),
        picker_rows: picker_rows.clone(),
        cursor_hidden: false,
        picker_key: ((u32::MAX, 0), 0),
        discover_meta: None,
        search: None,
        search_gen: 0,
        search_art: HashMap::new(),
        recents: None,
        previews: SeekPreviews::new(sources::data_dir().join("thumbs")),
        updates: updates_tx,
        update_status: update::Status::Idle,
        crash_dir: crash_dir.clone(),
        crash_new: crash::pending(&crash_dir),
        notice: None,
        episode_notice: (String::new(), String::new()),
        episode_notice_until: None,
        surprise: Surprise::new(),
        surprise_open: false,
        surprise_cards: surprise_cards.clone(),
        surprise_trailer: None,
    }));
    {
        let mut a = app.borrow_mut();
        // The corner notice is mouse-only; a TV reads crash reports in
        // Settings > About instead.
        if !a.crash_new.is_empty() && !cfg!(target_os = "android") {
            a.notice = Some(Notice::Crash);
        }
        a.render_notice(&ui);
        if !services.account().welcome_done && services.account().is_guest() && !mock {
            // First launch: choose the sync server once.
            a.ask_profile = false;
            a.open_welcome(&ui);
        } else if std::mem::take(&mut a.ask_profile) {
            a.open_profiles(&ui);
        }
        if update::SUPPORTED && services.settings().updates.check_on_start && !mock {
            let _ = a.updates.send(update::Request::Check { quiet: true });
        }
        // Opt-in: send new crash reports to Sentry (see sentry.rs).
        if !mock {
            let u = services.settings().updates;
            sentry::on_start(
                a.crash_dir.clone(),
                u.send_crash_reports,
                u.send_crash_reports_since,
            );
        }
    }
    {
        let a = app.clone();
        ui.on_notice_button(move |i| {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
            {
                a.notice_button(&ui, i.max(0) as usize);
            }
        });
    }
    ui.set_discover_items(ModelRc::from(discover_cards));
    ui.set_surprise_reel(ModelRc::from(surprise_cards));
    ui.set_profile_tiles(ModelRc::from(profile_tiles));
    {
        let pb = ui.global::<ProfilesBridge>();
        pb.on_initial_of(|name| profiles::initial(&name).into());
        let a = app.clone();
        pb.on_name_done(move || {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && let Some(p) = a.profiles.as_mut()
            {
                p.name_done();
                hide_keyboard();
                a.render_profiles(&ui);
            }
        });
    }
    {
        let db = ui.global::<DiscoverBridge>();
        let a = app.clone();
        db.on_near_end(move || {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && a.discover.is_some()
            {
                a.discover_load(&ui);
                a.render_discover(&ui);
            }
        });
        let a = app.clone();
        db.on_double_clicked(move |i| {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && let Some(d) = a.discover.as_mut()
            {
                let action = d.double_click(i.max(0) as usize);
                a.discover_action(&ui, action);
                a.render_discover(&ui);
            }
        });
    }

    {
        let weak = ui.as_weak();
        let player = player.clone();
        let renderer = renderer.clone();
        #[cfg(not(target_os = "android"))]
        let video_tex: RefCell<Option<gltex::VideoTexture>> = RefCell::new(None);
        ui.window()
            .set_rendering_notifier(move |state, api| match state {
                slint::RenderingState::RenderingSetup => {
                    let slint::GraphicsAPI::NativeOpenGL { get_proc_address } = api else {
                        tracing::error!("renderer is not OpenGL; video disabled");
                        *render_error.borrow_mut() = Some("the UI isn't drawn with OpenGL".into());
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
                    #[cfg(not(target_os = "android"))]
                    {
                        *video_tex.borrow_mut() = gltex::VideoTexture::new(get_proc_address);
                    }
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
                        Err(e) => {
                            tracing::error!("mpv render context: {e}");
                            *render_error.borrow_mut() = Some(format!("mpv render context: {e}"));
                        }
                    }
                }
                slint::RenderingState::BeforeRendering => {
                    perf::frame_begin();
                    // Only draw video while the player is open; the home screen
                    // is opaque and would cover it anyway.
                    // On Android the video may be on its own layer under the
                    // window instead (see app-android's video_layer).
                    #[cfg(target_os = "android")]
                    let on_layer = android::video_layer_active();
                    #[cfg(not(target_os = "android"))]
                    let on_layer = false;
                    if let (Some(r), Some(ui)) = (renderer.borrow().as_ref(), weak.upgrade())
                        && ui.get_player_open()
                        && !on_layer
                    {
                        let size = ui.window().size();
                        // Trailer pop-up: into a texture the pop-up shows.
                        #[cfg(not(target_os = "android"))]
                        if ui.global::<TrailerBridge>().get_open() {
                            if let Some(t) = video_tex.borrow_mut().as_mut() {
                                let w = (size.width as f32 * 0.8) as u32;
                                let h = w * 9 / 16;
                                let img = t.render(w, h, |w, h| {
                                    if let Err(e) = r.render(w, h) {
                                        tracing::warn!("render: {e}");
                                    }
                                });
                                if let Some(img) = img {
                                    ui.global::<TrailerBridge>().set_frame(img);
                                }
                            }
                            return;
                        }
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
                    #[cfg(not(target_os = "android"))]
                    if let Some(ui) = weak.upgrade() {
                        ui.global::<TrailerBridge>()
                            .set_frame(slint::Image::default());
                        video_tex.borrow_mut().take();
                    }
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
        let a = app.clone();
        ui.on_type_text(move |t| a.try_borrow_mut().is_ok_and(|mut a| a.type_text(&t)));
        let a = app.clone();
        ui.on_open_search(move || {
            a.try_borrow_mut()
                .is_ok_and(|mut a| a.ui().is_some_and(|ui| a.open_search(&ui)))
        });
        let sb = ui.global::<SearchBridge>();
        let a = app.clone();
        sb.on_close(move || {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
            {
                a.close_search(&ui);
            }
        });
        let a = app.clone();
        sb.on_columns(move |n| {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && let Some(s) = a.search.as_mut()
                && n > 0
                && s.set_columns(n as usize)
            {
                a.render_search(&ui);
            }
        });
        let a = app.clone();
        sb.on_clear_recents(move || {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && let Some(s) = a.search.as_mut()
            {
                s.clear_recents();
                a.render_search(&ui);
            }
        });
        let a = app.clone();
        sb.on_remove_recent(move |i| {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && let Some(s) = a.search.as_mut()
            {
                s.remove_recent(i.max(0) as usize);
                a.render_search(&ui);
            }
        });
        let a = app.clone();
        // One grid line per ~60 px of wheel travel.
        let acc = Cell::new(0.0f32);
        sb.on_wheel(move |delta| {
            let total = acc.get() + delta;
            let dir = if total.abs() >= 60.0 {
                total.signum() as i32
            } else {
                0
            };
            acc.set(if dir != 0 { 0.0 } else { total });
            if dir != 0
                && let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && let Some(s) = a.search.as_mut()
                && s.wheel(dir > 0)
            {
                a.render_search(&ui);
            }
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
        let a = app.clone();
        focus.on_context(move |scope, lane, col| {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.context(scope, lane.max(0) as usize, col.max(0) as usize);
            }
        });
    }
    {
        let a = app.clone();
        ui.global::<SourceList>().on_more(move || {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && a.detail.as_mut().is_some_and(|d| d.picker_more())
            {
                a.render_detail(&ui);
            }
        });
        let hb = ui.global::<HomeBridge>();
        let a = app.clone();
        hb.on_field_key(move |k| {
            // Leaving the add-on URL field: hide the TV keyboard.
            if matches!(k, NavKey::Back | NavKey::Up | NavKey::Down) {
                hide_keyboard();
            }
            a.try_borrow_mut()
                .is_ok_and(|mut a| a.command(Command::from(k)))
        });
        let a = app.clone();
        hb.on_dismiss_menu(move || {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
            {
                a.close_menu(&ui);
            }
        });
        let a = app.clone();
        hb.on_see_all(move |lane| {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && a.discover.is_none()
                && a.detail.is_none()
            {
                let action = a.home.see_all_at(lane.max(0) as usize);
                a.home_action(&ui, action);
            }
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
        let sb = ui.global::<SettingsBridge>();
        let a = app.clone();
        sb.on_open_url(|url| open_url(&url));
        sb.on_submit_key(move |key| {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && let Some(p) = a.settings.as_mut()
            {
                let actions = p.submit_key(&key);
                a.settings_actions(&ui, actions);
            }
        });
        let a = app.clone();
        sb.on_dialog_button(move |i| {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && let Some(p) = a.settings.as_mut()
            {
                let actions = p.press(i.max(0) as usize);
                a.settings_actions(&ui, actions);
            }
        });
        let a = app.clone();
        sb.on_close_dialog(move || {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && let Some(p) = a.settings.as_mut()
            {
                let actions = p.cancel_dialog();
                a.settings_actions(&ui, actions);
            }
        });
        let a = app.clone();
        sb.on_close_screen(move || {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && let Some(p) = a.settings.as_mut()
            {
                let actions = p.back();
                a.settings_actions(&ui, actions);
            }
        });
    }
    {
        // Picture-in-picture: controls go as soon as the pointer leaves.
        #[cfg(not(target_os = "android"))]
        {
            use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
            let a = app.clone();
            ui.window().on_winit_window_event(move |_, e| {
                if matches!(e, WindowEvent::CursorLeft { .. })
                    && let Ok(mut a) = a.try_borrow_mut()
                {
                    a.with_session(|s| {
                        s.pointer_left();
                        Vec::new()
                    });
                }
                EventResult::Propagate
            });
        }
        // Phone layout (ui/phone): tab bar, touch gestures, search field.
        let ph = ui.global::<PhoneBridge>();
        let a = app.clone();
        ph.on_tab(move |i| {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
            {
                a.phone_tab(&ui, i);
            }
        });
        let a = app.clone();
        ph.on_tap(move || {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.with_session(Session::tap);
            }
        });
        let a = app.clone();
        ph.on_seek_by(move |secs| {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.with_session(|s| s.tap_seek(f64::from(secs)));
            }
        });
        let a = app.clone();
        ph.on_zoom(move |fill| {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.with_session(|s| s.set_zoom(fill));
            }
        });
        let a = app.clone();
        ph.on_close_panel(move || {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.with_session(|s| {
                    s.dismiss_panel();
                    Vec::new()
                });
            }
        });
        ph.on_enter_pip(|| {
            #[cfg(target_os = "android")]
            android::exo::enter_pip(16.0 / 9.0);
        });
        let w = ui.as_weak();
        ph.on_begin_swipe(move || {
            #[cfg(target_os = "android")]
            if let Some(ui) = w.upgrade() {
                let ph = ui.global::<PhoneBridge>();
                ph.set_brightness(android::exo::brightness());
                ph.set_volume(android::exo::media_volume());
            }
            #[cfg(not(target_os = "android"))]
            let _ = &w;
        });
        let a = app.clone();
        ph.on_set_brightness(move |b| {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.phone.brightness_set = true;
            }
            #[cfg(target_os = "android")]
            android::exo::set_brightness(b.clamp(0.0, 1.0));
            #[cfg(not(target_os = "android"))]
            let _ = b;
        });
        ph.on_set_volume(|v| {
            #[cfg(target_os = "android")]
            android::exo::set_media_volume(v.clamp(0.0, 1.0));
            #[cfg(not(target_os = "android"))]
            let _ = v;
        });
        let a = app.clone();
        ph.on_query_edited(move |q| {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && let Some(s) = a.search.as_mut()
            {
                let action = s.edit_query(&q);
                a.search_action(&ui, action);
            }
        });
        let a = app.clone();
        ph.on_search_submit(move || {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
                && let Some(s) = a.search.as_mut()
            {
                let action = s.submit();
                a.search_action(&ui, action);
            }
        });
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
        pb.on_panel_step(move |item, dir| {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.with_session(|s| s.step_panel(item.max(0) as usize, dir.signum()));
            }
        });
        let a = app.clone();
        pb.on_pip_resize(move |dir| {
            #[cfg(target_os = "android")]
            let _ = (&a, dir);
            #[cfg(not(target_os = "android"))]
            if let Ok(a) = a.try_borrow()
                && let Some(ui) = a.ui()
            {
                use slint::winit_030::WinitWindowAccessor;
                use slint::winit_030::winit::window::ResizeDirection as R;
                let d = match dir {
                    0 => R::North,
                    1 => R::NorthEast,
                    2 => R::East,
                    3 => R::SouthEast,
                    4 => R::South,
                    5 => R::SouthWest,
                    6 => R::West,
                    _ => R::NorthWest,
                };
                if let Some(Err(e)) = ui.window().with_winit_window(|w| w.drag_resize_window(d)) {
                    tracing::debug!("resize: {e}");
                }
            }
        });
        let a = app.clone();
        pb.on_wheel(move |d| {
            if let Ok(mut a) = a.try_borrow_mut() {
                a.with_session(|s| s.wheel(f64::from(d)));
            }
        });
        let a = app.clone();
        pb.on_pip_drag(move || {
            #[cfg(target_os = "android")]
            let _ = &a;
            #[cfg(not(target_os = "android"))]
            if let Ok(a) = a.try_borrow()
                && let Some(ui) = a.ui()
            {
                use slint::winit_030::WinitWindowAccessor;
                if let Some(Err(e)) = ui.window().with_winit_window(|w| w.drag_window()) {
                    tracing::debug!("drag: {e}");
                }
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

    {
        let a = app.clone();
        let b = ui.global::<TrailerBridge>();
        let a2 = a.clone();
        b.on_close(move || {
            if let Ok(mut a) = a2.try_borrow_mut()
                && let Some(ui) = a.ui()
                && a.session.as_ref().is_some_and(|s| s.trailer)
            {
                a.leave_player(&ui);
            }
        });
        let a2 = a.clone();
        b.on_toggle_pause(move || {
            if let Ok(mut a) = a2.try_borrow_mut() {
                a.command(Command::PlayPause);
            }
        });
        let a2 = a.clone();
        b.on_seek(move |f| {
            if let Ok(mut a) = a2.try_borrow_mut()
                && let Some(ui) = a.ui()
                && let Some(s) = a.session.as_mut()
                && s.duration > 0.0
            {
                let fx = s.seek_to(f64::from(f) * s.duration);
                a.apply(&ui, fx);
                a.render_player(&ui);
            }
        });
        let a2 = a.clone();
        b.on_open_youtube(move || {
            if let Ok(mut a) = a2.try_borrow_mut()
                && let Some(ui) = a.ui()
            {
                let url = a.trailer_watch.clone();
                a.leave_player(&ui);
                if let Some(u) = url {
                    open_url(&u);
                }
            }
        });
        ui.global::<SeekPreview>().on_wanted(move |t| {
            if let Ok(mut a) = a.try_borrow_mut()
                && let Some(ui) = a.ui()
            {
                a.previews.want(&ui, f64::from(t));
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
                let size = ui.window().size();
                sources::set_art_scale(
                    (size.width as f32 / 1920.0).min(size.height as f32 / 1080.0),
                );
                a.previews.poll(&ui);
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
                for ev in play_rx.try_iter().take(8) {
                    a.playback_event(&ui, ev);
                }
                for ev in accounts_rx.try_iter() {
                    a.account_event(&ui, ev);
                }
                for ev in cloud_rx.try_iter() {
                    a.cloud_event(&ui, ev);
                }
                for ev in updates_rx.try_iter() {
                    a.update_event(&ui, ev);
                }
            },
        );
    }

    // Gamepads: polled every frame-ish; commands go through the same path
    // as keys.
    let pad_timer = slint::Timer::default();
    {
        let a = app.clone();
        let mut pads = gamepad::Gamepads::new();
        if pads.active() {
            pad_timer.start(
                slint::TimerMode::Repeated,
                Duration::from_millis(16),
                move || {
                    let cmds = pads.poll(Instant::now());
                    if cmds.is_empty() {
                        return;
                    }
                    if let Ok(mut a) = a.try_borrow_mut() {
                        for c in cmds {
                            a.command(c);
                        }
                    }
                },
            );
        }
    }

    let _perf_timer = perf::init();
    // Android: keep the window see-through over the native video layer
    // while it is in use (AppWindow.video-layer).
    #[cfg(target_os = "android")]
    let _video_layer_timer = {
        let t = slint::Timer::default();
        let weak = ui.as_weak();
        t.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(250),
            move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_video_layer(android::video_layer_active());
                }
            },
        );
        t
    };
    modal_tick::install(&ui.as_weak());
    ui.run()?;
    Ok(())
}

/// Open a web page in the default browser (trailers).
fn open_url(url: &str) {
    #[cfg(windows)]
    let r = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    // Android: a VIEW intent (YouTube links open the YouTube app on TVs).
    #[cfg(target_os = "android")]
    let r = android_view(url).map_err(|e| e.to_string());
    if let Err(e) = r {
        tracing::warn!("open {url}: {e}");
    }
}

#[cfg(target_os = "android")]
fn android_view(url: &str) -> Result<(), Box<dyn std::error::Error>> {
    use jni::objects::{JObject, JValue};
    let ctx = ndk_context::android_context();
    // SAFETY: the VM and activity pointers come from the NativeActivity glue
    // and stay valid for the life of the process.
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast())? };
    let mut env = vm.attach_current_thread()?;
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let s = env.new_string(url)?;
        let uri = env
            .call_static_method(
                "android/net/Uri",
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&s)],
            )?
            .l()?;
        let action = env.new_string("android.intent.action.VIEW")?;
        let intent = env.new_object(
            "android/content/Intent",
            "(Ljava/lang/String;Landroid/net/Uri;)V",
            &[JValue::Object(&action), JValue::Object(&uri)],
        )?;
        // FLAG_ACTIVITY_NEW_TASK
        env.call_method(
            &intent,
            "addFlags",
            "(I)Landroid/content/Intent;",
            &[JValue::Int(0x1000_0000)],
        )?;
        env.call_method(
            &activity,
            "startActivity",
            "(Landroid/content/Intent;)V",
            &[JValue::Object(&intent)],
        )?;
        Ok(())
    })();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
        return Err("no app can open this link".into());
    }
    result
}

/// Show a folder in the file manager.
fn open_folder(path: &std::path::Path) {
    #[cfg(windows)]
    let r = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(path).spawn();
    if let Err(e) = r {
        tracing::warn!("open {}: {e}", path.display());
    }
}

/// Trailers play in a pop-up over the page (PC). On Android the video can
/// sit on its own layer under the window, so trailers play full screen.
const TRAILER_POPUP: bool = !cfg!(target_os = "android");

/// "1:05" or "1:02:05".
fn clock(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Android: hide the on-screen keyboard. Slint hides it only when a
/// focused text field loses focus, not when the field is removed.
fn hide_keyboard() {
    #[cfg(target_os = "android")]
    android::exo::hide_keyboard();
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// "2021 · ★ 7.9" under a search result.
/// Posters that fit on one line of the search grid, as the screen last laid
/// it out ([`search::COLUMNS`] before the first layout).
fn search_columns(ui: &AppWindow) -> usize {
    match ui.global::<SearchBridge>().get_columns_fit() {
        n if n > 0 => n as usize,
        _ => search::COLUMNS,
    }
}

fn hit_subtitle(h: &mp_search::SearchHit) -> String {
    // Movies and series share one grid, so say which this is.
    let kind = match h.group() {
        mp_search::Group::Series => Some("Series".to_owned()),
        mp_search::Group::Movies => Some("Movie".to_owned()),
        mp_search::Group::Other => None,
    };
    let year = h.year().map(|y| y.to_string());
    let rating = h
        .imdb_rating
        .as_deref()
        .filter(|r| !r.is_empty())
        .map(glyphs::rating);
    [kind, year, rating]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Ask the system not to dim the screen or sleep while video plays (and
/// let it again on pause or stop). Windows, macOS and Android.
fn set_awake(on: bool) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static AWAKE: AtomicBool = AtomicBool::new(false);
    if AWAKE.swap(on, Ordering::Relaxed) == on {
        return;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Power::{
            ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
        };
        let flags = if on {
            ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        // SAFETY: plain Win32 call with valid flags; per thread, and this is
        // always the UI thread.
        unsafe { SetThreadExecutionState(flags) };
    }
    // macOS: the system's `caffeinate` holds a display-and-idle-sleep
    // assertion for as long as it runs (and ends by itself if we exit).
    #[cfg(target_os = "macos")]
    {
        use std::sync::Mutex;
        static CAFFEINATE: Mutex<Option<std::process::Child>> = Mutex::new(None);
        let mut slot = CAFFEINATE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut c) = slot.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if on {
            match std::process::Command::new("/usr/bin/caffeinate")
                .args(["-d", "-i", "-w", &std::process::id().to_string()])
                .spawn()
            {
                Ok(c) => *slot = Some(c),
                Err(e) => tracing::warn!("caffeinate: {e}"),
            }
        }
    }
    // Android TV / Fire TV: the window's keep-screen-on flag.
    #[cfg(target_os = "android")]
    android::exo::keep_screen_on(on);
    tracing::debug!(on, "keep screen awake");
}

/// One source row for the picker.
fn stream_data(s: &detail::StreamRow) -> StreamData {
    let list = |v: &[String]| {
        ModelRc::new(VecModel::from(
            v.iter()
                .map(|t| SharedString::from(glyphs::safe(t).as_ref()))
                .collect::<Vec<_>>(),
        ))
    };
    let i = &s.info;
    StreamData {
        addon: glyphs::safe(&s.addon).as_ref().into(),
        name: glyphs::safe(&s.name).as_ref().into(),
        detail: glyphs::safe(&s.detail).as_ref().into(),
        badges: list(&s.badges),
        resolution: i.resolution.as_str().into(),
        release: glyphs::safe(if i.release.is_empty() {
            s.detail.as_str()
        } else {
            i.release.as_str()
        })
        .as_ref()
        .into(),
        video: list(&i.video),
        audio: list(&i.audio),
        size: i.size.as_str().into(),
        seeders: i.seeders.map(|n| n.to_string()).unwrap_or_default().into(),
        origin: glyphs::safe(&i.origin).as_ref().into(),
        route: i.route.as_str().into(),
        cached: i.cached,
        last_used: i.last_used,
    }
}

/// Search the built-in mock catalog (development mode, no network).
fn mock_search(catalog: &catalog::Catalog, raw: &str) -> mp_search::SearchResults {
    let Some(q) = mp_search::Query::parse(raw) else {
        return Default::default();
    };
    let cands = catalog
        .items
        .iter()
        .filter(|i| q.relevance(&i.title, Some(i.year)) >= 35)
        .enumerate()
        .map(|(position, i)| mp_search::merge::Candidate {
            meta: mp_core::addons::MetaPreview {
                id: format!("mock:{}", i.id),
                type_: match i.kind {
                    catalog::Kind::Movie => "movie".into(),
                    catalog::Kind::Series { .. } => "series".into(),
                },
                name: i.title.clone(),
                poster: None,
                poster_shape: None,
                description: Some(i.description.clone()),
                release_info: (i.year > 0).then(|| i.year.to_string()),
                imdb_rating: None,
                genres: i.genres.clone(),
                background: None,
                logo: None,
                runtime: None,
            },
            imdb_id: None,
            position,
        });
    let mut merger = mp_search::merge::Merger::new();
    merger.add(&q, "Mock", 0, cands);
    mp_search::SearchResults {
        query: q.text.clone(),
        hits: merger.ranked(),
        pending: 0,
        sources: 1,
        errors: Vec::new(),
        cached: false,
    }
}

/// A track for the audio / subtitle panels: language as the label, the
/// rest as detail ("5.1 · EAC3 · Commentary").
fn track_choice(t: &TrackInfo) -> session::Track {
    let lang = t.lang.as_deref().map(|l| Language::parse(l).name());
    let label = lang
        .clone()
        .or_else(|| t.title.clone())
        .unwrap_or_else(|| format!("Track {}", t.id));
    let mut detail = Vec::new();
    if let Some(ch) = t.channels {
        detail.push(match ch {
            1 => "Mono".to_owned(),
            2 => "Stereo".to_owned(),
            6 => "5.1".to_owned(),
            8 => "7.1".to_owned(),
            n => format!("{n} ch"),
        });
    }
    if let Some(c) = &t.codec {
        detail.push(codec_name(c));
    }
    if let Some(title) = &t.title
        && lang.is_some()
    {
        detail.push(title.clone());
    }
    if t.forced {
        detail.push("Forced".into());
    }
    if t.external {
        detail.push("Online".into());
    }
    session::Track::new(Some(t.id), label, detail.join(" · "))
}

fn set_fullscreen(ui: &AppWindow, on: bool) {
    ui.window().set_fullscreen(on);
    ui.global::<HomeBridge>().set_fullscreen(on);
}

fn toggle_fullscreen(ui: &AppWindow) {
    set_fullscreen(ui, !ui.window().is_fullscreen());
}

/// Width of the picture-in-picture window, logical pixels (16:9).
#[cfg_attr(target_os = "android", allow(dead_code))]
const PIP_WIDTH: f32 = 480.0;
/// Picture-in-picture width limits while resizing, logical pixels.
const PIP_MIN_WIDTH: f32 = 256.0;
const PIP_MAX_WIDTH: f32 = 1280.0;

/// Where the picture-in-picture window was last (physical pixels), kept in
/// the data folder so it opens there next time.
#[derive(Debug, Clone, Copy)]
struct PipGeometry {
    x: i32,
    y: i32,
    width: u32,
}

impl PipGeometry {
    fn path() -> std::path::PathBuf {
        sources::data_dir().join("pip.json")
    }

    #[cfg_attr(target_os = "android", allow(dead_code))]
    fn load() -> Option<Self> {
        let v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(Self::path()).ok()?).ok()?;
        Some(Self {
            x: i32::try_from(v.get("x")?.as_i64()?).ok()?,
            y: i32::try_from(v.get("y")?.as_i64()?).ok()?,
            width: u32::try_from(v.get("width")?.as_u64()?).ok()?,
        })
    }

    fn save(&self) {
        let v = serde_json::json!({ "x": self.x, "y": self.y, "width": self.width });
        if let Err(e) = std::fs::write(Self::path(), v.to_string()) {
            tracing::debug!("save pip.json: {e}");
        }
    }
}

/// The nav bar's profile button: the avatar of the profile in use.
fn render_profile_badge(ui: &AppWindow, services: &Services) {
    let ps = services.settings().profiles;
    let i = ps.list.iter().position(|q| q.id == ps.active).unwrap_or(0);
    let p = ps.current();
    let hb = ui.global::<HomeBridge>();
    hb.set_profile_initial(profiles::initial(&p.name).into());
    hb.set_profile_kids(p.kids);
    hb.set_profile_icon(profiles::icon_of(p));
    hb.set_profile_color(i32::from(profiles::color_of(p, i)));
    apply_appearance(ui, &p.appearance);
}

/// The profile in use's look: theme, accent, card size, corners, motion
/// (ui/theme/tokens.slint Palette and Theme).
fn apply_appearance(ui: &AppWindow, a: &mp_core::settings::settings::Appearance) {
    use mp_core::settings::settings::{CardSize, Corners};
    let palette = ui.global::<Palette>();
    palette.set_scheme(a.theme as i32);
    palette.set_accent_id(a.accent as i32);
    let theme = ui.global::<Theme>();
    theme.set_card_size(match a.card_size {
        CardSize::Compact => 0.85,
        CardSize::Normal => 1.0,
        CardSize::Large => 1.18,
    });
    theme.set_roundness(match a.corners {
        Corners::Square => 0.35,
        Corners::Normal => 1.0,
        Corners::Round => 1.6,
    });
    theme.set_reduce_motion(a.reduce_motion);
}

/// The window before picture-in-picture.
#[derive(Debug, Clone, Copy)]
struct PipRestore {
    position: slint::PhysicalPosition,
    size: slint::PhysicalSize,
    maximized: bool,
    fullscreen: bool,
}

/// Settings the player tick needs.
#[derive(Debug, Clone, Copy, Default)]
struct Prefs {
    pause_on_minimize: bool,
    discord: bool,
    /// Phones: keep playing (with a notification) out of sight.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    background_audio: bool,
}

impl Prefs {
    fn of(s: &mp_core::settings::Settings) -> Self {
        Self {
            pause_on_minimize: s.playback.pause_on_minimize,
            discord: s.integrations.discord_presence,
            background_audio: s.playback.background_audio,
        }
    }
}

/// Subtitle style and language preferences, as mpv options.
/// How long a stream may take to report a duration before the player
/// explains why it hasn't started.
/// The start of the newest crash report, for a TV to show on screen.
/// What the crash dialog shows: on Android the newest report (seen or not,
/// as the TV has no folder to open), elsewhere a summary of the new ones.
fn crash_text(dir: &std::path::Path, new: &[crash::Report]) -> String {
    if cfg!(target_os = "android") {
        let Some(r) = crash::latest(dir) else {
            return String::new();
        };
        let mut t = r.text;
        if t.len() > 1200 {
            let mut cut = 1200;
            while !t.is_char_boundary(cut) {
                cut -= 1;
            }
            t.truncate(cut);
            t.push_str("\n...");
        }
        return t;
    }
    crash_summary(new)
}

fn crash_summary(reports: &[crash::Report]) -> String {
    let Some(r) = reports.last() else {
        return String::new();
    };
    let mut t: String = r.text.lines().take(14).collect::<Vec<_>>().join("\n");
    if t.len() > 900 {
        let mut cut = 900;
        while !t.is_char_boundary(cut) {
            cut -= 1;
        }
        t.truncate(cut);
    }
    t
}

const LOAD_TIMEOUT: Duration = Duration::from_secs(20);

fn mpv_log_file() -> std::path::PathBuf {
    sources::data_dir().join("mpv.log")
}

fn apply_player_settings(player: &engine::Engine, settings: &mp_core::settings::Settings) {
    use mp_core::settings::settings::SubtitleBorder;
    let st = &settings.subtitles.style;
    let mut opts: Vec<(&str, String)> = vec![
        ("sub-font-size", st.font_size.to_string()),
        ("sub-color", st.color.clone()),
        ("sub-border-color", st.border_color.clone()),
        ("sub-border-size", st.border_size.to_string()),
        ("sub-margin-y", st.margin_y.to_string()),
        (
            "sub-ass-override",
            if st.override_ass {
                "force".into()
            } else {
                "yes".into()
            },
        ),
        (
            "sub-border-style",
            match st.border {
                SubtitleBorder::Outline => "outline-and-shadow".into(),
                SubtitleBorder::Box => "opaque-box".into(),
            },
        ),
    ];
    if let Some(f) = &st.font {
        opts.push(("sub-font", f.clone()));
    }
    opts.extend(language_opts(settings, None));
    for (k, v) in opts {
        if let Err(e) = player.set_string(k, &v) {
            tracing::debug!("mpv {k}={v}: {e}");
        }
    }
}

/// Friendly names for the codecs mpv reports.
fn codec_name(c: &str) -> String {
    match c {
        "subrip" => "SRT",
        "ass" | "ssa" => "ASS",
        "webvtt" => "WebVTT",
        "hdmv_pgs_subtitle" => "PGS",
        "dvd_subtitle" => "VobSub",
        "mov_text" => "Text",
        "aac" => "AAC",
        "ac3" => "Dolby Digital",
        "eac3" => "Dolby Digital Plus",
        "truehd" => "Dolby TrueHD",
        "dts" => "DTS",
        "opus" => "Opus",
        "flac" => "FLAC",
        "mp3" => "MP3",
        "vorbis" => "Vorbis",
        other => return other.to_uppercase(),
    }
    .to_owned()
}

/// Audio and subtitle language for one show, remembered when the user picks
/// a track while watching it (library key/value, per profile).
#[derive(Debug, Clone, Default, PartialEq)]
struct ShowLanguages {
    /// Audio language code, as the file names it.
    audio: Option<String>,
    /// Subtitle language code, or "off".
    subtitles: Option<String>,
}

/// Library keys for a show's remembered (audio, subtitle) language.
fn show_languages_kv(show_id: &str) -> (String, String) {
    (
        format!("showlang.audio:{show_id}"),
        format!("showlang.subs:{show_id}"),
    )
}

/// mpv `alang` / `slang` / `sid` from Settings, with a show's remembered
/// languages first.
fn language_opts(
    settings: &mp_core::settings::Settings,
    show: Option<&ShowLanguages>,
) -> Vec<(&'static str, String)> {
    let langs = &settings.languages;
    // No audio preference saved (older settings): English, as the
    // Settings screen shows.
    let mut audio = if langs.audio.is_empty() {
        vec!["en".to_owned()]
    } else {
        langs.audio.clone()
    };
    let mut subs = langs.subtitles.clone();
    let mut sid = if settings.subtitles.auto_enable {
        "auto"
    } else {
        "no"
    };
    if let Some(show) = show {
        if let Some(a) = &show.audio {
            audio.retain(|l| l != a);
            audio.insert(0, a.clone());
        }
        match show.subtitles.as_deref() {
            Some("off") => sid = "no",
            Some(l) => {
                subs.retain(|x| x != l);
                subs.insert(0, l.to_owned());
                sid = "auto";
            }
            None => {}
        }
    }
    let mut opts = vec![("alang", settings_page::mpv_langs(&audio))];
    if !subs.is_empty() {
        opts.push(("slang", settings_page::mpv_langs(&subs)));
    }
    opts.push(("sid", sid.to_owned()));
    opts
}
