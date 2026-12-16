#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Desktop front-end: a TV-style home screen and a player overlay, with libmpv
//! video drawn underneath the Slint scene.
//!
//!   app-desktop [video-url-or-path]

mod art;
mod catalog;
mod detail;
mod focus;
mod gamepad;
mod home;
mod input;
mod menu;
mod perf;
mod search;
mod session;
mod sources;

use detail::{Detail, DetailAction, Load};
use home::{Home, HomeAction, Mode};
use input::Command;
use menu::{Menu, MenuAction, MenuOutcome, MenuState};
use mp_core::player::{GlRenderer, Player};
use search::{Search, SearchAction, Status};
use session::{Effect, Panel, Reported, Session};
use slint::{ModelRc, SharedString, VecModel};
use sources::{Event, Request};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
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
    if scope != FocusScopeId::Menu {
        g.set_base_scope(scope);
        g.set_base_lane(f.lane as i32);
        g.set_base_col(f.col as i32);
    }
}

struct App {
    ui: slint::Weak<AppWindow>,
    home: Home,
    player: Player,
    /// Played when a title has no playable stream yet (test video).
    video_url: String,
    /// What the player is showing now.
    current_url: String,
    /// The URL waiting for mpv's render context (vo=libmpv needs it first).
    pending_url: Rc<RefCell<Option<String>>>,
    renderer_ready: Rc<Cell<bool>>,
    session: Option<Session>,
    /// Item playing, for artwork.
    playing_item: u32,
    last_tick: Instant,
    /// Network worker (none when running on the mock catalog).
    requests: Option<std::sync::mpsc::Sender<Request>>,
    /// The detail page, over the home screen.
    detail: Option<Detail>,
    /// Episode thumbnails for the detail page, by episode index.
    detail_thumbs: HashMap<usize, slint::Image>,
    thumbs_requested: HashSet<usize>,
    /// The context menu, over everything but the player.
    menu: Option<Menu>,
    /// The search screen, over home and under the detail page.
    search: Option<Search>,
    /// Bumped for every search request; older results are dropped.
    search_gen: u64,
    /// Search result posters by URL.
    search_art: HashMap<String, slint::Image>,
    /// Recent searches, kept while the search screen is closed.
    recents: Option<mp_search::RecentSearches>,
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
        if let Some(m) = self.menu.as_mut() {
            let out = m.command(cmd);
            self.menu_outcome(&ui, out);
            return true;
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
        let (handled, action) = self.home.command(&ui, cmd);
        self.home_action(&ui, action);
        handled
    }

    fn hover(&mut self, scope: FocusScopeId, lane: usize, col: usize) {
        let Some(ui) = self.ui() else { return };
        if self.session.is_none() {
            match scope {
                FocusScopeId::Menu => {
                    if let Some(m) = self.menu.as_mut() {
                        m.hover(lane);
                        self.render_menu(&ui);
                    }
                }
                _ if self.menu.is_some() => {}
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
                FocusScopeId::Home if self.detail.is_none() && self.search.is_none() => {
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
                FocusScopeId::Home if self.detail.is_none() && self.search.is_none() => {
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
        if self.session.is_some() {
            return;
        }
        if self.menu.is_some() {
            self.close_menu(&ui);
        }
        if self.detail.is_some() {
            return;
        }
        match (scope, self.search.as_mut()) {
            (FocusScopeId::Search, Some(s)) => {
                let action = s.context(lane, col);
                self.search_action(&ui, action);
            }
            (FocusScopeId::Home, None) => {
                let action = self.home.context(&ui, lane, col);
                self.home_action(&ui, action);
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
        match action {
            HomeAction::None => {}
            HomeAction::Install => self.install(ui),
            HomeAction::Search => {
                self.open_search(ui);
            }
            HomeAction::Play { item, episode } => self.play(ui, item, episode, None, None),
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

    /// Start playback. `url`: a resolved stream; otherwise the test video.
    /// `episodes`: the episode list when the detail page has a real one.
    fn play(
        &mut self,
        ui: &AppWindow,
        item: u32,
        episode: Option<(u8, u8)>,
        url: Option<String>,
        episodes: Option<Vec<catalog::Episode>>,
    ) {
        let Some(it) = self.home.item(item).cloned() else {
            return;
        };
        self.current_url = match url {
            Some(u) => u,
            None => {
                if let Some((type_, id)) = &it.source {
                    tracing::info!(%type_, %id, "no direct stream picked: playing the test video");
                }
                self.video_url.clone()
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
            if let Err(e) = self.player.load(&self.current_url) {
                tracing::error!("load {}: {e}", self.current_url);
            }
        } else {
            *self.pending_url.borrow_mut() = Some(self.current_url.clone());
        }
    }

    fn leave_player(&mut self, ui: &AppWindow) {
        self.session = None;
        if let Err(e) = self.player.stop() {
            tracing::warn!("stop: {e}");
        }
        self.pending_url.borrow_mut().take();
        ui.set_player_open(false);
        self.sync_page(ui);
    }

    // ---- detail page -------------------------------------------------------

    fn open_detail(
        &mut self,
        ui: &AppWindow,
        item: u32,
        episode: Option<(u8, u8)>,
        progress: Option<f32>,
    ) {
        let Some(it) = self.home.item(item).cloned() else {
            return;
        };
        let mut d = Detail::new(&it, episode, progress);
        self.detail_thumbs.clear();
        self.thumbs_requested.clear();
        self.home.request_backdrop(item);
        match (&it.source, &self.requests) {
            (Some((type_, id)), Some(tx)) => {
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
                    });
                }
            }
            _ => {
                // Mock catalog: sample episodes and streams, right away.
                d.set_episodes(detail::sample_episodes(&it));
                let ep = d.selected_episode().map(|e| (e.season, e.number));
                d.set_streams(Ok(detail::sample_streams(item, ep)));
            }
        }
        self.detail = Some(d);
        self.render_detail(ui);
    }

    fn close_detail(&mut self, ui: &AppWindow) {
        self.detail = None;
        let mut v = ui.get_detail();
        v.open = false;
        ui.set_detail(v);
        self.sync_page(ui);
    }

    fn detail_action(&mut self, ui: &AppWindow, action: DetailAction) {
        let Some(d) = self.detail.as_ref() else {
            return;
        };
        let item = d.item;
        match action {
            DetailAction::None => {}
            DetailAction::Close => self.close_detail(ui),
            DetailAction::Play { episode, stream } => {
                let url = stream
                    .and_then(|i| d.streams.get(i))
                    .and_then(|s| s.url.clone());
                let episodes = (!d.episodes.is_empty())
                    .then(|| d.episodes.iter().map(|e| e.as_episode()).collect());
                self.play(ui, item, episode, url, episodes);
            }
            DetailAction::ToggleList => self.home.toggle_list(ui, item),
            DetailAction::ToggleWatched => self.home.toggle_watched(item),
            DetailAction::LoadStreams => self.request_streams(),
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
                let id = key.clone().unwrap_or_else(|| id.clone());
                let _ = tx.send(Request::Streams {
                    item: d.item,
                    key,
                    type_: type_.clone(),
                    id,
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
                    if let Some(desc) = m.description.as_ref().filter(|t| !t.trim().is_empty()) {
                        d.description = desc.clone();
                    }
                    let backdrop = m.background.clone().filter(|u| u.starts_with("http"));
                    d.set_episodes(detail::episodes_from_meta(&m));
                    if d.kind_series {
                        self.request_streams();
                    }
                    if let (Some(url), Some(tx)) = (backdrop, &self.requests)
                        && !self.home.art.backdrop.contains_key(&item)
                    {
                        let _ = tx.send(Request::Backdrop { item, url });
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
                }
            }
            Event::Thumb { item, index, image } if item == d.item => {
                self.detail_thumbs
                    .insert(index, slint::Image::from_rgba8(image));
            }
            _ => return,
        }
        self.render_detail(ui);
    }

    fn render_detail(&mut self, ui: &AppWindow) {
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
                    badge: if selected {
                        "SELECTED".into()
                    } else {
                        SharedString::new()
                    },
                    art: img,
                    progress: if selected {
                        d.progress.unwrap_or(-1.0)
                    } else {
                        -1.0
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
        let streams: Vec<StreamData> = d
            .streams
            .iter()
            .map(|s| StreamData {
                addon: s.addon.as_str().into(),
                name: s.name.as_str().into(),
                detail: s.detail.as_str().into(),
                badges: ModelRc::new(VecModel::from(
                    s.badges.iter().map(SharedString::from).collect::<Vec<_>>(),
                )),
            })
            .collect();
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
        ui.set_detail(DetailView {
            open: true,
            eyebrow: eyebrow.into(),
            title: it.title.as_str().into(),
            meta: meta.into(),
            rating: it.rating.as_str().into(),
            description: d.description.as_str().into(),
            backdrop: art.backdrop.get(&d.item).cloned().unwrap_or_default(),
            play_label: d.play_label().into(),
            in_list: self.home.in_list(d.item),
            watched: self.home.watched(d.item),
            is_series: d.kind_series,
            seasons: ModelRc::new(VecModel::from(seasons)),
            season: d.season as i32,
            episodes: ModelRc::new(VecModel::from(episodes)),
            selected_episode: selected_in_season,
            episode_heading: SharedString::new(),
            episode_overview: overview.into(),
            episodes_loading: d.meta == Load::Loading && d.kind_series,
            streams_heading: streams_heading.into(),
            streams: ModelRc::new(VecModel::from(streams)),
            streams_state,
            streams_message: streams_message.into(),
        });
        if self.menu.is_none() {
            set_focus(ui, FocusScopeId::Detail, d.focused(), true);
        }
    }

    /// Re-push the topmost page (detail, search or home) and its focus.
    fn sync_page(&mut self, ui: &AppWindow) {
        if self.detail.is_some() {
            self.render_detail(ui);
        } else if self.search.is_some() {
            self.render_search(ui);
        } else {
            self.home.sync(ui);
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
        if self.search.is_none() {
            let recents = match (self.recents.take(), &self.requests) {
                (Some(r), _) => r,
                (None, Some(_)) => mp_search::RecentSearches::load(
                    sources::data_dir().join("recent-searches.json"),
                ),
                (None, None) => mp_search::RecentSearches::in_memory(),
            };
            self.search = Some(Search::new(recents));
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
        let mut headings = 0;
        let lines: Vec<SearchLineData> = s
            .lines
            .iter()
            .map(|l| {
                let before = headings;
                if l.first {
                    headings += 1;
                }
                let count = s.hits.iter().filter(|h| h.group() == l.group).count();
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
                    heading: if l.first {
                        l.group.label().into()
                    } else {
                        SharedString::new()
                    },
                    count: if l.first {
                        count.to_string().into()
                    } else {
                        SharedString::new()
                    },
                    items: ModelRc::new(VecModel::from(items)),
                    headings_before: before,
                }
            })
            .collect();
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
            keys: ModelRc::new(VecModel::from(keys)),
            recents: ModelRc::new(VecModel::from(recents)),
            lines: ModelRc::new(VecModel::from(lines)),
            scroll_line: s.focused_line().unwrap_or(0) as i32,
            footnote: footnote.into(),
        });
        if self.menu.is_none() && self.detail.is_none() {
            let (lane, col) = s.focus();
            set_focus(ui, FocusScopeId::Search, focus::Focus::new(lane, col), true);
        }
    }

    // ---- context menu ------------------------------------------------------

    fn open_menu(
        &mut self,
        ui: &AppWindow,
        item: u32,
        episode: Option<(u8, u8)>,
        progress: Option<f32>,
        at_pointer: bool,
    ) {
        let Some(it) = self.home.item(item) else {
            return;
        };
        let state = MenuState {
            resume: progress.is_some(),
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
            items: ModelRc::new(VecModel::from(items)),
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
        self.sync_page(ui);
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
                    MenuAction::Play => self.play(ui, m.item, m.episode, None, None),
                    MenuAction::Details => self.open_detail(ui, m.item, m.episode, progress),
                    MenuAction::ToggleList => self.home.toggle_list(ui, m.item),
                    MenuAction::ToggleWatched => self.home.toggle_watched(m.item),
                }
            }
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
                Effect::Restart => {
                    // Mock "next episode": the same stream again.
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
            Event::Backdrop { item, image } => {
                self.home.add_backdrop(ui, item, image);
                if self.detail.as_ref().is_some_and(|d| d.item == item) {
                    self.render_detail(ui);
                }
            }
            ev @ (Event::Meta { .. } | Event::Streams { .. } | Event::Thumb { .. }) => {
                self.detail_event(ui, ev)
            }
            ev @ (Event::SearchStarted { .. }
            | Event::Search { .. }
            | Event::SearchPoster { .. }) => self.search_event(ui, ev),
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
        current_url: video_url.clone(),
        video_url,
        pending_url: pending_url.clone(),
        renderer_ready: renderer_ready.clone(),
        session: None,
        playing_item: 0,
        last_tick: Instant::now(),
        requests,
        detail: None,
        detail_thumbs: HashMap::new(),
        thumbs_requested: HashSet::new(),
        menu: None,
        search: None,
        search_gen: 0,
        search_art: HashMap::new(),
        recents: None,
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
        let steps = RefCell::new(home::WheelSteps::default());
        sb.on_wheel(move |delta| {
            let dir = steps.borrow_mut().push(delta, Instant::now());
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
        let hb = ui.global::<HomeBridge>();
        let a = app.clone();
        hb.on_field_key(move |k| {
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
                let size = ui.window().size();
                sources::set_art_scale(
                    (size.width as f32 / 1920.0).min(size.height as f32 / 1080.0),
                );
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
    ui.run()?;
    Ok(())
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// "2021 · ★ 7.9" under a search result.
fn hit_subtitle(h: &mp_search::SearchHit) -> String {
    let year = h.year().map(|y| y.to_string());
    let rating = h
        .imdb_rating
        .as_deref()
        .filter(|r| !r.is_empty())
        .map(|r| format!("★ {r}"));
    [year, rating]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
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
