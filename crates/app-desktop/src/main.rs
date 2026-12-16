#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Desktop front-end: a TV-style home screen and a player overlay, with libmpv
//! video drawn underneath the Slint scene.
//!
//!   app-desktop [video-url-or-path]

mod accounts;
mod art;
mod catalog;
mod devices;
mod focus;
mod home;
mod input;
mod perf;
mod playback;
mod services;
mod session;
mod settings_page;
mod skipfind;
mod sources;

use home::{Home, HomeAction, Mode};
use input::Command;
use mp_core::player::{GlRenderer, LoadOptions, Player, TrackInfo, TrackKind};
use mp_core::subtitles::Language;
use playback::EpisodePick;
use services::Services;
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
    devices: std::sync::mpsc::Sender<devices::Request>,
    devices_state: devices::State,
    /// The QR code shown in the pairing dialog (its text and image).
    qr: Option<(String, slint::Image)>,
}

impl App {
    fn ui(&self) -> Option<AppWindow> {
        self.ui.upgrade()
    }

    fn command(&mut self, cmd: Command) -> bool {
        let Some(ui) = self.ui() else { return false };
        if let Some(p) = self.settings.as_mut() {
            let (handled, actions) = p.command(cmd);
            self.settings_actions(&ui, actions);
            return handled;
        }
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
        if let Some(p) = self.settings.as_mut() {
            if scope == FocusScopeId::Settings {
                p.hover(lane);
                self.render_settings(&ui);
            }
            return;
        }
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
        if let Some(p) = self.settings.as_mut() {
            if scope == FocusScopeId::Settings {
                let actions = p.click(lane);
                self.settings_actions(&ui, actions);
            }
            return;
        }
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
            HomeAction::Settings => return self.open_settings(ui),
            HomeAction::Play { item, episode } => (item, episode),
        };
        let Some(it) = self.home.item(item).cloned() else {
            return;
        };
        if let Some((type_, id)) = it.source.clone() {
            return self.open_live(ui, item, &it, type_, id, episode);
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
        let mut session = Session::new(
            it.title.to_owned(),
            movie_line,
            episodes,
            index,
            mock_duration,
        );
        session.opts = self.session_options();
        self.session = Some(session);
        self.playing_item = item;
        self.last_tick = Instant::now();
        ui.set_player_open(true);
        self.load_video();
        self.render_player(ui);
        ui.window().request_redraw();
    }

    /// Play an add-on item: the playback worker finds and resolves a source.
    fn open_live(
        &mut self,
        ui: &AppWindow,
        item: u32,
        it: &catalog::Item,
        type_: String,
        id: String,
        episode: Option<(u32, u32)>,
    ) {
        let line = match it.kind {
            catalog::Kind::Movie => it.meta_line(),
            catalog::Kind::Series { .. } => "Series".to_owned(),
        };
        let mut session = Session::new(it.title.to_owned(), line, Vec::new(), None, 0.0);
        session.live = true;
        session.duration = 0.0;
        session.opts = self.session_options();
        session.set_status(Some("Finding sources…".into()), false);
        self.session = Some(session);
        self.playing_item = item;
        self.last_tick = Instant::now();
        self.play_gen += 1;
        let _ = self.play.send(playback::Request::Open {
            seq: self.play_gen,
            item: playback::OpenItem {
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
            },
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
        page.trakt_available = svc.config.trakt().is_some();
        page.persistent = svc.accounts_persistent;
        page.torrent_compiled_in = mp_core::torrent::TorrentEngine::is_compiled_in();
        page.devices = self.devices_state.clone();
        let _ = self.devices.send(devices::Request::Refresh);
        self.settings = Some(page);
        ui.set_settings_open(true);
        self.render_settings(ui);
    }

    fn close_settings(&mut self, ui: &AppWindow) {
        if self.settings.take().is_some_and(|p| p.dialog.is_some()) {
            let _ = self.accounts.send(accounts::Request::Cancel);
        }
        ui.set_settings_open(false);
        ui.set_settings_key(SharedString::new());
        self.home.sync(ui);
    }

    fn settings_actions(&mut self, ui: &AppWindow, actions: Vec<settings_page::Action>) {
        use settings_page::{AccountAction as A, Action};
        for a in actions {
            match a {
                Action::Close => return self.close_settings(ui),
                Action::Save { engine } => {
                    let Some(p) = self.settings.as_ref() else {
                        continue;
                    };
                    let new = p.settings.clone();
                    self.services.update_settings(|s| *s = new.clone());
                    apply_player_settings(&self.player, &new);
                    if engine {
                        let _ = self.play.send(playback::Request::Reconfigure);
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
                Action::Device(r) => {
                    let _ = self.devices.send(r);
                }
            }
        }
        self.render_settings(ui);
    }

    fn device_event(&mut self, ui: &AppWindow, ev: devices::Event) {
        use devices::Event as E;
        let reload = matches!(ev, E::Paired { .. } | E::Synced { .. });
        if reload {
            // Settings and add-ons may have changed on disk.
            self.services.reload_settings();
            apply_player_settings(&self.player, &self.services.settings());
            let _ = self.play.send(playback::Request::Reconfigure);
            if self.session.is_none()
                && let Some(tx) = &self.requests
            {
                let _ = tx.send(Request::LoadHome);
            }
        }
        if let E::State(st) = &ev {
            self.devices_state = st.clone();
        }
        let Some(p) = self.settings.as_mut() else {
            return;
        };
        if reload {
            p.settings = self.services.settings();
        }
        match ev {
            E::State(st) => p.set_devices(st),
            E::Invite { code, link } => p.show_invite(code, link),
            E::InviteClosed(reason) => {
                p.device_done("Pairing code closed".into(), capitalise_first(&reason))
            }
            E::Paired { name, summary } => p.device_done(format!("Paired with {name}"), summary),
            E::Synced {
                name,
                summary,
                incoming,
            } => {
                let waiting = p.dialog.as_ref().is_some_and(|d| d.busy);
                if !incoming || waiting {
                    p.device_done(format!("Synced with {name}"), summary);
                }
            }
            E::Failed(message) => p.device_failed(message),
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
        let Some(p) = self.settings.as_ref() else {
            return;
        };
        let mut sections = 0;
        let rows: Vec<SettingRow> = p
            .views()
            .into_iter()
            .map(|r| SettingRow {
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
        ui.set_setting_rows(ModelRc::new(VecModel::from(rows)));
        ui.set_settings_focus(p.focus as i32);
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
            has_qr: !d.qr_text.is_empty(),
            qr: self.qr_image(&d.qr_text),
            buttons: ModelRc::new(VecModel::from(
                d.buttons.iter().map(SharedString::from).collect::<Vec<_>>(),
            )),
            button: d.button as i32,
        });
        ui.set_settings_persistent(p.persistent);
        set_focus(
            ui,
            FocusScopeId::Settings,
            focus::Focus::new(p.focus, 0),
            p.dialog.is_none(),
        );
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
        }
    }

    fn load_video(&mut self) {
        let url = self.video_url.clone();
        self.load_url(&url, LoadOptions::default());
    }

    fn load_url(&mut self, url: &str, opts: LoadOptions) {
        self.loaded = false;
        self.subs_searched = false;
        self.last_paused = None;
        self.track_sig = (usize::MAX, usize::MAX);
        if self.renderer_ready.get() {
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
            *self.pending_url.borrow_mut() = Some(url.to_owned());
        }
    }

    fn leave_player(&mut self, ui: &AppWindow) {
        if let Some(s) = &self.session
            && s.live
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
        }
        self.session = None;
        self.pending_subs.clear();
        if let Err(e) = self.player.stop() {
            tracing::warn!("stop: {e}");
        }
        self.pending_url.borrow_mut().take();
        ui.set_player_open(false);
        self.home.sync(ui);
    }

    /// Apply one event from the playback worker.
    fn playback_event(&mut self, ui: &AppWindow, ev: playback::Event) {
        use playback::Event as E;
        if let E::LibraryChanged = ev {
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
            E::LibraryChanged => {}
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
        if s.live && !self.subs_searched {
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
                    ui.window().set_fullscreen(f);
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
                Effect::SetAudioTrack(id) => self.player.set_audio_track(id),
                Effect::SetSubtitleTrack(id) => self.player.set_subtitle_track(id),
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
        self.sync_file_info();
        // Save the resume point every 10 s while a real item plays, and
        // right away when it pauses or resumes (for Trakt).
        if let Some(s) = self.session.as_ref()
            && s.live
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
        let audio = s
            .audio_tracks
            .get(s.audio)
            .cloned()
            .unwrap_or_else(session::Track::off);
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
            Panel::Sources => "Sources",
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
            show_skip_intro: skip.is_some(),
            skip_label: skip.map_or("", |b| b.1).into(),
            show_next_card: s.next_card_visible(),
            next_title: next_title.into(),
            next_line: next_line.into(),
            next_art,
            next_remaining: next_remaining as f32,
            next_seconds: next_seconds.ceil() as i32,
            stats_visible: s.stats,
            stats: ModelRc::new(VecModel::from(self.stats(s))),
            overlay_visible: s.overlay,
            fullscreen: s.fullscreen,
            panel: match s.panel {
                Panel::None => 0,
                Panel::Audio => 1,
                Panel::Subtitles => 2,
                Panel::Speed => 3,
                Panel::Sources => 4,
            },
            panel_title: panel_title.into(),
            panel_items: ModelRc::new(VecModel::from(panel_items)),
            subtitle_label: sub.into(),
            audio_label: audio.into(),
            preview_art: thumb,
            has_sources: !s.sources.is_empty(),
            source_label: s
                .sources
                .get(s.source)
                .map_or(String::new(), |x| x.0.clone())
                .into(),
            status: s.status.clone().unwrap_or_default().into(),
            status_error: s.status_error,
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
    let services = Services::open();
    let ui = AppWindow::new()?;
    let player = Player::new()?;
    apply_player_settings(&player, &services.settings());
    let (play_tx, play_rx) = playback::spawn(services.clone());
    let (accounts_tx, accounts_rx) = accounts::spawn(services.clone());
    let (devices_tx, devices_rx) = devices::spawn(services.clone());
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
        let (tx, rx) = sources::spawn(services.library.clone(), || {});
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
        accounts: accounts_tx,
        devices: devices_tx,
        devices_state: devices::State::default(),
        qr: None,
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
        let sb = ui.global::<SettingsBridge>();
        let a = app.clone();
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
            {
                a.close_settings(&ui);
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
                for ev in play_rx.try_iter().take(8) {
                    a.playback_event(&ui, ev);
                }
                for ev in accounts_rx.try_iter() {
                    a.account_event(&ui, ev);
                }
                for ev in devices_rx.try_iter() {
                    a.device_event(&ui, ev);
                }
            },
        );
    }

    let _perf_timer = perf::init();
    ui.run()?;
    Ok(())
}

fn capitalise_first(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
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

/// Subtitle style and language preferences, as mpv options.
fn apply_player_settings(player: &Player, settings: &mp_core::settings::Settings) {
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
    let langs = &settings.languages;
    if !langs.audio.is_empty() {
        opts.push(("alang", langs.audio.join(",")));
    }
    if !langs.subtitles.is_empty() {
        opts.push(("slang", langs.subtitles.join(",")));
    }
    opts.push((
        "sid",
        if settings.subtitles.auto_enable {
            "auto".into()
        } else {
            "no".into()
        },
    ));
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
