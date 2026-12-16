//! Settings screen state: accounts, playback and subtitle preferences.
//!
//! Pure logic like the player session: commands in, [`Action`]s out. One
//! focus lane per row. Left / Right change a choice, Enter toggles or runs
//! the row's action, Esc closes a dialog, then the screen.

use crate::accounts::Target;
use crate::input::Command;
use mp_core::settings::Settings;
use mp_core::settings::secrets::DebridService;
use mp_core::settings::settings::{SkipMode, SubtitleBorder};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowId {
    Debrid(DebridService),
    Trakt,
    Torrent,
    SkipIntro,
    SkipRecap,
    NextEpisode,
    Autoplay,
    AniSkip,
    DetectIntros,
    SubAuto,
    SubLanguage,
    SubSize,
    SubStyle,
    SubColor,
}

pub const ROWS: &[(RowId, &str)] = &[
    (RowId::Debrid(DebridService::RealDebrid), "Accounts"),
    (RowId::Debrid(DebridService::AllDebrid), ""),
    (RowId::Debrid(DebridService::Premiumize), ""),
    (RowId::Debrid(DebridService::TorBox), ""),
    (RowId::Trakt, ""),
    (RowId::Torrent, "Playback"),
    (RowId::SkipIntro, ""),
    (RowId::SkipRecap, ""),
    (RowId::NextEpisode, ""),
    (RowId::Autoplay, ""),
    (RowId::AniSkip, ""),
    (RowId::DetectIntros, ""),
    (RowId::SubAuto, "Subtitles"),
    (RowId::SubLanguage, ""),
    (RowId::SubSize, ""),
    (RowId::SubStyle, ""),
    (RowId::SubColor, ""),
];

const SUB_SIZES: &[(u32, &str)] = &[(36, "Small"), (46, "Medium"), (56, "Large"), (68, "Huge")];
const SUB_COLORS: &[(&str, &str)] = &[
    ("#FFFFFF", "White"),
    ("#FFE14D", "Yellow"),
    ("#D6F45C", "Lime"),
    ("#9AD8FF", "Sky"),
];
const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("it", "Italian"),
    ("pt", "Portuguese"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("tr", "Turkish"),
    ("ar", "Arabic"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("zh", "Chinese"),
];
const SKIP_MODES: &[(SkipMode, &str)] = &[
    (SkipMode::Ask, "Show a button"),
    (SkipMode::Auto, "Skip automatically"),
    (SkipMode::Off, "Off"),
];

/// What a row looks like.
#[derive(Debug, Clone, PartialEq)]
pub struct RowView {
    pub section: &'static str,
    pub label: String,
    pub value: String,
    pub detail: String,
    /// 0 choice (Left / Right), 1 switch, 2 button.
    pub kind: i32,
    pub on: bool,
}

/// A sign-in dialog.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Dialog {
    pub target: Option<Target>,
    pub title: String,
    pub body: String,
    /// The code to enter on the website.
    pub code: String,
    pub url: String,
    /// Ask for an API key.
    pub key_entry: bool,
    pub busy: bool,
    pub error: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Settings changed: save and apply. `engine` when the torrent switch
    /// moved (the playback worker must rebuild).
    Save {
        engine: bool,
    },
    Account(AccountAction),
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AccountAction {
    Start(Target),
    ApiKey(Target, String),
    SignOut(Target),
    Cancel,
}

pub struct SettingsPage {
    pub settings: Settings,
    /// Signed-in accounts and their user names, if known.
    pub signed_in: HashMap<Target, Option<String>>,
    pub focus: usize,
    pub dialog: Option<Dialog>,
    /// Trakt can be used in this build (an app key is configured).
    pub trakt_available: bool,
    /// Sign-ins are kept in the OS credential store.
    pub persistent: bool,
    pub torrent_compiled_in: bool,
}

impl SettingsPage {
    pub fn new(settings: Settings, signed_in: HashMap<Target, Option<String>>) -> Self {
        Self {
            settings,
            signed_in,
            focus: 0,
            dialog: None,
            trakt_available: true,
            persistent: true,
            torrent_compiled_in: true,
        }
    }

    pub fn row(&self) -> RowId {
        ROWS[self.focus].0
    }

    pub fn views(&self) -> Vec<RowView> {
        ROWS.iter()
            .map(|&(id, section)| self.view(id, section))
            .collect()
    }

    fn account(&self, t: Target) -> (String, String, bool) {
        match self.signed_in.get(&t) {
            Some(who) => {
                let detail = match who {
                    Some(w) => format!("Signed in as {w}"),
                    None => "Signed in".to_owned(),
                };
                ("Sign out".into(), detail, true)
            }
            None => ("Sign in".into(), String::new(), false),
        }
    }

    fn view(&self, id: RowId, section: &'static str) -> RowView {
        let s = &self.settings;
        let choice = |label: &str, value: &str, detail: &str| RowView {
            section,
            label: label.into(),
            value: value.into(),
            detail: detail.into(),
            kind: 0,
            on: false,
        };
        let switch = |label: &str, on: bool, detail: &str| RowView {
            section,
            label: label.into(),
            value: if on { "On".into() } else { "Off".into() },
            detail: detail.into(),
            kind: 1,
            on,
        };
        match id {
            RowId::Debrid(d) => {
                let t = Target::Debrid(d);
                let (value, mut detail, on) = self.account(t);
                if !on {
                    detail = if t.uses_api_key() {
                        "Paste an API key".into()
                    } else {
                        "Enter a code on the website".into()
                    };
                }
                RowView {
                    section,
                    label: t.name().into(),
                    value,
                    detail,
                    kind: 2,
                    on,
                }
            }
            RowId::Trakt => {
                let (value, mut detail, on) = self.account(Target::Trakt);
                if !on {
                    detail = if self.trakt_available {
                        "Sync watched history and progress".into()
                    } else {
                        "Needs a Trakt app key in app-config.toml".into()
                    };
                }
                RowView {
                    section,
                    label: "Trakt".into(),
                    value,
                    detail,
                    kind: 2,
                    on,
                }
            }
            RowId::Torrent => {
                let detail = if !self.torrent_compiled_in {
                    "Not included in this build"
                } else if s.torrent.enabled {
                    "Torrent sources from your add-ons play directly"
                } else {
                    "Torrent sources play only through a debrid service"
                };
                switch(
                    "Built-in torrent streaming",
                    s.torrent.enabled && self.torrent_compiled_in,
                    detail,
                )
            }
            RowId::SkipIntro => choice(
                "Skip intros",
                label_of(SKIP_MODES, &s.playback.skip_intro),
                "Uses chapter markers",
            ),
            RowId::SkipRecap => choice(
                "Skip recaps",
                label_of(SKIP_MODES, &s.playback.skip_recap),
                "",
            ),
            RowId::NextEpisode => switch(
                "Next episode card",
                s.playback.next_episode_prompt,
                "Shown when the credits start",
            ),
            RowId::Autoplay => {
                let detail = format!("After a {} s countdown", s.playback.autoplay_countdown_secs);
                switch(
                    "Play the next episode automatically",
                    s.playback.autoplay_next,
                    &detail,
                )
            }
            RowId::AniSkip => switch(
                "Look up anime skip times",
                s.playback.use_aniskip,
                "Openings and endings from AniSkip",
            ),
            RowId::DetectIntros => switch(
                "Find intros by comparing episodes",
                s.playback.detect_intros_locally,
                "Listens to each episode once, results kept",
            ),
            RowId::SubAuto => switch(
                "Turn subtitles on",
                s.subtitles.auto_enable,
                "When there are subtitles in your language",
            ),
            RowId::SubLanguage => {
                let code = s
                    .languages
                    .subtitles
                    .first()
                    .map(String::as_str)
                    .unwrap_or("en");
                let name = LANGUAGES.iter().find(|l| l.0 == code).map_or(code, |l| l.1);
                choice("Subtitle language", name, "")
            }
            RowId::SubSize => {
                let i = nearest(SUB_SIZES.iter().map(|x| x.0), s.subtitles.style.font_size);
                choice("Size", SUB_SIZES[i].1, "")
            }
            RowId::SubStyle => choice(
                "Style",
                match s.subtitles.style.border {
                    SubtitleBorder::Outline => "Outline",
                    SubtitleBorder::Box => "Box",
                },
                "",
            ),
            RowId::SubColor => {
                let c = s.subtitles.style.color.to_ascii_uppercase();
                let name = SUB_COLORS
                    .iter()
                    .find(|x| x.0 == c)
                    .map_or("Custom", |x| x.1);
                choice("Colour", name, "")
            }
        }
    }

    /// Handle a key. Returns whether it was used, and actions.
    pub fn command(&mut self, cmd: Command) -> (bool, Vec<Action>) {
        if self.dialog.is_some() {
            return (true, self.dialog_command(cmd));
        }
        let mut out = Vec::new();
        match cmd {
            Command::Up | Command::Prev => self.focus = self.focus.saturating_sub(1),
            Command::Down | Command::Next => self.focus = (self.focus + 1).min(ROWS.len() - 1),
            Command::Left => out.extend(self.change(-1)),
            Command::Right => out.extend(self.change(1)),
            Command::Activate | Command::PlayPause => out.extend(self.activate()),
            Command::Back => out.push(Action::Close),
            _ => return (false, out),
        }
        (true, out)
    }

    pub fn hover(&mut self, row: usize) {
        if self.dialog.is_none() && row < ROWS.len() {
            self.focus = row;
        }
    }

    pub fn click(&mut self, row: usize) -> Vec<Action> {
        if self.dialog.is_some() || row >= ROWS.len() {
            return Vec::new();
        }
        self.focus = row;
        self.activate()
    }

    fn dialog_command(&mut self, cmd: Command) -> Vec<Action> {
        match cmd {
            Command::Back => self.cancel_dialog(),
            Command::Activate => {
                let d = self.dialog.as_ref();
                if d.is_some_and(|d| !d.key_entry && !d.busy) {
                    // A finished (or failed) dialog: Enter closes it.
                    self.dialog = None;
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    pub fn cancel_dialog(&mut self) -> Vec<Action> {
        let busy = self
            .dialog
            .take()
            .is_some_and(|d| d.busy || !d.code.is_empty());
        if busy {
            vec![Action::Account(AccountAction::Cancel)]
        } else {
            Vec::new()
        }
    }

    /// The API key typed in the dialog.
    pub fn submit_key(&mut self, key: &str) -> Vec<Action> {
        let Some(d) = self.dialog.as_mut() else {
            return Vec::new();
        };
        let Some(t) = d.target.filter(|_| d.key_entry && !d.busy) else {
            return Vec::new();
        };
        d.busy = true;
        d.error = false;
        d.body = "Checking the key…".into();
        vec![Action::Account(AccountAction::ApiKey(t, key.to_owned()))]
    }

    fn activate(&mut self) -> Vec<Action> {
        match self.row() {
            RowId::Debrid(d) => self.account_action(Target::Debrid(d)),
            RowId::Trakt => {
                if !self.trakt_available && !self.signed_in.contains_key(&Target::Trakt) {
                    return Vec::new();
                }
                self.account_action(Target::Trakt)
            }
            _ => self.change(1),
        }
    }

    fn account_action(&mut self, t: Target) -> Vec<Action> {
        if self.signed_in.contains_key(&t) {
            self.signed_in.remove(&t);
            return vec![Action::Account(AccountAction::SignOut(t))];
        }
        self.dialog = Some(Dialog {
            target: Some(t),
            title: format!("Sign in to {}", t.name()),
            body: "Connecting…".into(),
            busy: true,
            ..Default::default()
        });
        vec![Action::Account(AccountAction::Start(t))]
    }

    /// Step the focused row's value.
    fn change(&mut self, dir: i32) -> Vec<Action> {
        let row = self.row();
        let s = &mut self.settings;
        let mut engine = false;
        match row {
            RowId::Debrid(_) | RowId::Trakt => return Vec::new(),
            RowId::Torrent => {
                if !self.torrent_compiled_in {
                    return Vec::new();
                }
                s.torrent.enabled = !s.torrent.enabled;
                engine = true;
            }
            RowId::SkipIntro => {
                s.playback.skip_intro = step(SKIP_MODES, &s.playback.skip_intro, dir)
            }
            RowId::SkipRecap => {
                s.playback.skip_recap = step(SKIP_MODES, &s.playback.skip_recap, dir)
            }
            RowId::NextEpisode => s.playback.next_episode_prompt = !s.playback.next_episode_prompt,
            RowId::Autoplay => s.playback.autoplay_next = !s.playback.autoplay_next,
            RowId::AniSkip => s.playback.use_aniskip = !s.playback.use_aniskip,
            RowId::DetectIntros => {
                s.playback.detect_intros_locally = !s.playback.detect_intros_locally
            }
            RowId::SubAuto => s.subtitles.auto_enable = !s.subtitles.auto_enable,
            RowId::SubLanguage => {
                let cur = s
                    .languages
                    .subtitles
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "en".into());
                let i = LANGUAGES.iter().position(|l| l.0 == cur).unwrap_or(0);
                let next = LANGUAGES[wrap(i, dir, LANGUAGES.len())].0.to_owned();
                s.languages.subtitles.retain(|l| *l != next);
                s.languages.subtitles.insert(0, next);
                s.languages.subtitles.truncate(3);
            }
            RowId::SubSize => {
                let i = nearest(SUB_SIZES.iter().map(|x| x.0), s.subtitles.style.font_size);
                s.subtitles.style.font_size = SUB_SIZES[wrap(i, dir, SUB_SIZES.len())].0;
            }
            RowId::SubStyle => {
                s.subtitles.style.border = match s.subtitles.style.border {
                    SubtitleBorder::Outline => SubtitleBorder::Box,
                    SubtitleBorder::Box => SubtitleBorder::Outline,
                }
            }
            RowId::SubColor => {
                let c = s.subtitles.style.color.to_ascii_uppercase();
                let i = SUB_COLORS.iter().position(|x| x.0 == c).unwrap_or(0);
                s.subtitles.style.color = SUB_COLORS[wrap(i, dir, SUB_COLORS.len())].0.to_owned();
            }
        }
        vec![Action::Save { engine }]
    }

    // ---- account events -------------------------------------------------

    pub fn show_code(&mut self, t: Target, url: String, code: String) {
        self.dialog = Some(Dialog {
            target: Some(t),
            title: format!("Sign in to {}", t.name()),
            body: "On your phone or computer, go to the address below and enter the code. This screen updates by itself.".into(),
            code,
            url,
            busy: true,
            ..Default::default()
        });
    }

    pub fn ask_key(&mut self, t: Target, url: String) {
        self.dialog = Some(Dialog {
            target: Some(t),
            title: format!("Sign in to {}", t.name()),
            body: "Paste your API key. You'll find it in your account settings:".into(),
            url,
            key_entry: true,
            ..Default::default()
        });
    }

    pub fn signed_in(&mut self, t: Target, who: Option<String>) {
        self.signed_in.insert(t, who.clone());
        let body = match who {
            Some(w) => format!("Signed in to {} as {w}.", t.name()),
            None => format!("Signed in to {}.", t.name()),
        };
        self.dialog = Some(Dialog {
            target: Some(t),
            title: "All set".into(),
            body,
            ..Default::default()
        });
    }

    pub fn failed(&mut self, t: Target, message: String) {
        let key_entry = self.dialog.as_ref().is_some_and(|d| d.key_entry);
        self.dialog = Some(Dialog {
            target: Some(t),
            title: format!("Sign in to {}", t.name()),
            body: message,
            key_entry,
            error: true,
            ..Default::default()
        });
    }
}

fn label_of<T: PartialEq>(list: &[(T, &'static str)], v: &T) -> &'static str {
    list.iter().find(|x| x.0 == *v).map_or("", |x| x.1)
}

fn step<T: PartialEq + Copy>(list: &[(T, &str)], v: &T, dir: i32) -> T {
    let i = list.iter().position(|x| x.0 == *v).unwrap_or(0);
    list[wrap(i, dir, list.len())].0
}

fn wrap(i: usize, dir: i32, n: usize) -> usize {
    (i as i64 + i64::from(dir)).rem_euclid(n as i64) as usize
}

fn nearest(values: impl Iterator<Item = u32>, v: u32) -> usize {
    values
        .enumerate()
        .min_by_key(|(_, x)| x.abs_diff(v))
        .map_or(0, |(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> SettingsPage {
        SettingsPage::new(Settings::default(), HashMap::new())
    }

    fn row(p: &mut SettingsPage, id: RowId) {
        p.focus = ROWS.iter().position(|r| r.0 == id).unwrap();
    }

    #[test]
    fn choices_cycle_and_save() {
        let mut p = page();
        row(&mut p, RowId::SkipIntro);
        assert_eq!(
            p.command(Command::Right).1,
            vec![Action::Save { engine: false }]
        );
        assert_eq!(p.settings.playback.skip_intro, SkipMode::Auto);
        p.command(Command::Left);
        p.command(Command::Left);
        assert_eq!(
            p.settings.playback.skip_intro,
            SkipMode::Off,
            "wraps around"
        );
        row(&mut p, RowId::Torrent);
        assert_eq!(
            p.command(Command::Activate).1,
            vec![Action::Save { engine: true }]
        );
        assert!(!p.settings.torrent.enabled);
        row(&mut p, RowId::SubSize);
        p.command(Command::Right);
        assert_eq!(p.settings.subtitles.style.font_size, 56);
        assert_eq!(p.views()[p.focus].value, "Large");
        row(&mut p, RowId::SubLanguage);
        p.command(Command::Right);
        assert_eq!(p.settings.languages.subtitles, vec!["es", "en"]);
    }

    #[test]
    fn focus_moves_and_back_closes() {
        let mut p = page();
        p.command(Command::Up);
        assert_eq!(p.focus, 0);
        for _ in 0..40 {
            p.command(Command::Down);
        }
        assert_eq!(p.focus, ROWS.len() - 1);
        assert_eq!(p.command(Command::Back).1, vec![Action::Close]);
    }

    #[test]
    fn code_sign_in_flow() {
        let mut p = page();
        let rd = Target::Debrid(DebridService::RealDebrid);
        assert_eq!(
            p.command(Command::Activate).1,
            vec![Action::Account(AccountAction::Start(rd))]
        );
        assert!(p.dialog.as_ref().unwrap().busy);
        p.show_code(rd, "https://real-debrid.com/device".into(), "ABCD".into());
        assert_eq!(p.dialog.as_ref().unwrap().code, "ABCD");
        // Esc cancels the waiting sign-in.
        assert_eq!(
            p.command(Command::Back).1,
            vec![Action::Account(AccountAction::Cancel)]
        );
        assert!(p.dialog.is_none());
        p.signed_in(rd, Some("liam".into()));
        assert_eq!(p.views()[0].detail, "Signed in as liam");
        p.command(Command::Activate); // closes the "All set" dialog
        assert!(p.dialog.is_none());
        assert_eq!(
            p.command(Command::Activate).1,
            vec![Action::Account(AccountAction::SignOut(rd))]
        );
        assert_eq!(p.views()[0].value, "Sign in");
    }

    #[test]
    fn api_key_sign_in_flow() {
        let mut p = page();
        let tb = Target::Debrid(DebridService::TorBox);
        row(&mut p, RowId::Debrid(DebridService::TorBox));
        p.command(Command::Activate);
        p.ask_key(tb, "https://torbox.app/settings".into());
        assert!(p.dialog.as_ref().unwrap().key_entry);
        assert_eq!(
            p.submit_key(" k "),
            vec![Action::Account(AccountAction::ApiKey(tb, " k ".into()))]
        );
        assert!(p.submit_key("again").is_empty(), "one check at a time");
        p.failed(tb, "bad key".into());
        let d = p.dialog.as_ref().unwrap();
        assert!(d.error && d.key_entry && !d.busy, "can try again");
    }
}
