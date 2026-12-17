//! Settings screen state: accounts, playback and subtitle preferences.
//!
//! Pure logic like the player session: commands in, [`Action`]s out. One
//! focus lane per row. Left / Right change a choice, Enter toggles or runs
//! the row's action, Esc closes a dialog, then the screen.

use crate::accounts::Target;
use crate::input::Command;
use mp_core::debrid::{CloudFile, CloudItem};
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
    /// Show a pairing code for another device.
    ShowCode,
    /// A device on the network that shows a pairing code.
    Nearby(usize),
    /// A paired device.
    Paired(usize),
    ShareSignins,
    /// Play a pasted magnet, hash or URL.
    PlayLink,
    /// Browse the debrid account's files.
    MyFiles,
    /// In the file browser: an item, a file, or a status line.
    CloudItem(usize),
    CloudFile(usize),
    CloudStatus,
    /// Install an add-on from a URL.
    AddAddon,
    /// An installed add-on.
    Addon(usize),
    /// An optional service key (Settings > API keys).
    Key(ApiKey),
}

/// Keys the user can type in Settings > API keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApiKey {
    Tmdb,
    Omdb,
    MdbList,
    Fanart,
    OpenSubtitles,
    TraktId,
    TraktSecret,
}

impl ApiKey {
    pub const ALL: [Self; 7] = [
        Self::Tmdb,
        Self::Omdb,
        Self::MdbList,
        Self::Fanart,
        Self::OpenSubtitles,
        Self::TraktId,
        Self::TraktSecret,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Tmdb => "TMDB",
            Self::Omdb => "OMDb",
            Self::MdbList => "MDBList",
            Self::Fanart => "Fanart.tv",
            Self::OpenSubtitles => "OpenSubtitles",
            Self::TraktId => "Trakt client ID",
            Self::TraktSecret => "Trakt client secret",
        }
    }

    /// What it turns on.
    pub fn what(self) -> &'static str {
        match self {
            Self::Tmdb => "Cast, trailers, more like this, search, better art",
            Self::Omdb => "IMDb, Rotten Tomatoes and Metacritic ratings",
            Self::MdbList => "More ratings (Letterboxd, Trakt…)",
            Self::Fanart => "Title logos and extra artwork",
            Self::OpenSubtitles => "Find subtitles when add-ons have none",
            Self::TraktId | Self::TraktSecret => "Needed to sign in to Trakt",
        }
    }

    /// Where to get one.
    pub fn url(self) -> &'static str {
        match self {
            Self::Tmdb => "https://www.themoviedb.org/settings/api",
            Self::Omdb => "https://www.omdbapi.com/apikey.aspx",
            Self::MdbList => "https://mdblist.com/preferences/",
            Self::Fanart => "https://fanart.tv/get-an-api-key/",
            Self::OpenSubtitles => "https://www.opensubtitles.com/consumers",
            Self::TraktId | Self::TraktSecret => "https://trakt.tv/oauth/applications/new",
        }
    }

    /// Its name in the credential store.
    pub fn store_key(self) -> String {
        use mp_settings::secrets::{
            APP_OPENSUBTITLES_API_KEY, APP_TRAKT_CLIENT_ID, APP_TRAKT_CLIENT_SECRET, Account,
            MetadataService as M,
        };
        match self {
            Self::Tmdb => Account::Metadata(M::Tmdb).key(),
            Self::Omdb => Account::Metadata(M::Omdb).key(),
            Self::MdbList => Account::Metadata(M::MdbList).key(),
            Self::Fanart => Account::Metadata(M::FanartTv).key(),
            Self::OpenSubtitles => APP_OPENSUBTITLES_API_KEY.into(),
            Self::TraktId => APP_TRAKT_CLIENT_ID.into(),
            Self::TraktSecret => APP_TRAKT_CLIENT_SECRET.into(),
        }
    }
}

/// An installed add-on as the list shows it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AddonView {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AddonAction {
    Install(String),
    SetEnabled(String, bool),
    /// Move up (-1) or down (+1).
    Move(String, i32),
    Remove(String),
}

/// The debrid file browser (shown in place of the settings rows).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Files {
    pub provider: String,
    pub items: Vec<CloudItem>,
    /// The item opened, and its playable files.
    pub open: Option<(usize, Vec<CloudFile>)>,
    pub loading: bool,
    pub error: Option<String>,
    /// Focus to go back to.
    back_focus: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CloudAction {
    List,
    Files(CloudItem),
    Play(CloudItem, CloudFile),
    Link(crate::links::Link),
}

#[derive(Debug, Clone, PartialEq)]
pub enum AddonDialog {
    Install,
    Manage(String),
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

/// What a device dialog is about.
#[derive(Debug, Clone, PartialEq)]
pub enum DeviceDialog {
    /// Showing this device's pairing code.
    Invite,
    /// Typing the code another device shows (its id).
    Pair(String),
    /// A paired device: sync now or forget (its id).
    Peer(String),
    /// A result.
    Info,
}

/// A sign-in or device dialog.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Dialog {
    pub target: Option<Target>,
    /// The "Play a link" field.
    pub link_entry: bool,
    pub addon: Option<AddonDialog>,
    pub device: Option<DeviceDialog>,
    /// Text for a QR code under the code.
    pub qr_text: String,
    /// The entry field shows what is typed (a pairing code, not a key).
    pub plain_entry: bool,
    /// Buttons instead of the default Close / Cancel, and the focused one.
    pub buttons: Vec<String>,
    pub button: usize,
    pub title: String,
    pub body: String,
    /// The code to enter on the website.
    pub code: String,
    pub url: String,
    /// Ask for an API key.
    pub key_entry: bool,
    /// The service key being typed (Settings > API keys).
    pub api_key: Option<ApiKey>,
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
    Device(crate::devices::Request),
    Addon(AddonAction),
    Cloud(CloudAction),
    /// Save (or, when empty, remove) a service key.
    SaveKey(ApiKey, String),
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
    pub devices: crate::devices::State,
    pub addons: Vec<AddonView>,
    /// The signed-in debrid service, for "My … files".
    pub debrid_name: Option<String>,
    pub files: Option<Files>,
    /// Service keys that have a value (Settings, file or environment).
    pub keys_set: std::collections::HashSet<ApiKey>,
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
            devices: Default::default(),
            addons: Vec::new(),
            debrid_name: None,
            files: None,
            keys_set: Default::default(),
        }
    }

    /// The fixed rows, then the devices section.
    pub fn rows(&self) -> Vec<(RowId, &'static str)> {
        if let Some(f) = &self.files {
            return match &f.open {
                Some((_, files)) if !f.loading && !files.is_empty() => (0..files.len())
                    .map(|i| (RowId::CloudFile(i), ""))
                    .collect(),
                None if !f.loading && f.error.is_none() && !f.items.is_empty() => {
                    (0..f.items.len())
                        .map(|i| (RowId::CloudItem(i), ""))
                        .collect()
                }
                _ => vec![(RowId::CloudStatus, "")],
            };
        }
        let mut rows = vec![(RowId::PlayLink, "Play")];
        if self.debrid_name.is_some() {
            rows.push((RowId::MyFiles, ""));
        }
        rows.push((RowId::AddAddon, "Add-ons"));
        rows.extend((0..self.addons.len()).map(|i| (RowId::Addon(i), "")));
        rows.extend(ROWS.iter().copied());
        rows.extend(
            ApiKey::ALL
                .iter()
                .enumerate()
                .map(|(i, &k)| (RowId::Key(k), if i == 0 { "API keys" } else { "" })),
        );
        rows.push((RowId::ShowCode, "Devices"));
        rows.extend((0..self.devices.nearby.len()).map(|i| (RowId::Nearby(i), "")));
        rows.extend((0..self.devices.paired.len()).map(|i| (RowId::Paired(i), "")));
        rows.push((RowId::ShareSignins, ""));
        rows
    }

    pub fn row(&self) -> RowId {
        let rows = self.rows();
        rows[self.focus.min(rows.len() - 1)].0
    }

    pub fn views(&self) -> Vec<RowView> {
        self.rows()
            .into_iter()
            .map(|(id, section)| self.view(id, section))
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
        if let RowId::Key(k) = id {
            let set = self.keys_set.contains(&k);
            return RowView {
                section,
                label: k.name().into(),
                value: if set { "Change".into() } else { "Add".into() },
                detail: if set {
                    format!("Key saved · {}", k.what())
                } else {
                    k.what().into()
                },
                kind: 2,
                on: set,
            };
        }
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
            RowId::Key(_) => unreachable!("handled above"),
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
                        "Add the Trakt client ID and secret under API keys first".into()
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
            RowId::ShowCode => {
                let d = &self.devices;
                let detail = if d.available {
                    format!("Pair another device with {}", d.this_name)
                } else {
                    "Not available: the local network can't be used".into()
                };
                RowView {
                    section,
                    label: "Show a pairing code".into(),
                    value: "Show code".into(),
                    detail,
                    kind: 2,
                    on: false,
                }
            }
            RowId::Nearby(i) => {
                let d = self.devices.nearby.get(i).cloned().unwrap_or_default();
                RowView {
                    section,
                    label: format!("Pair with {}", d.name),
                    value: "Pair".into(),
                    detail: d.detail,
                    kind: 2,
                    on: false,
                }
            }
            RowId::Paired(i) => {
                let d = self.devices.paired.get(i).cloned().unwrap_or_default();
                RowView {
                    section,
                    label: d.name,
                    value: "Sync".into(),
                    detail: d.detail,
                    kind: 2,
                    on: true,
                }
            }
            RowId::PlayLink => RowView {
                section,
                label: "Play a link or magnet".into(),
                value: "Paste".into(),
                detail: "A magnet link, an info hash or a video URL".into(),
                kind: 2,
                on: false,
            },
            RowId::MyFiles => {
                let name = self.debrid_name.clone().unwrap_or_default();
                RowView {
                    section,
                    label: format!("My {name} files"),
                    value: "Browse".into(),
                    detail: "Play what's already in your account".into(),
                    kind: 2,
                    on: false,
                }
            }
            RowId::CloudItem(i) => {
                let it = self.files.as_ref().and_then(|f| f.items.get(i)).cloned();
                let Some(it) = it else {
                    return RowView {
                        section,
                        label: String::new(),
                        value: String::new(),
                        detail: String::new(),
                        kind: 2,
                        on: false,
                    };
                };
                let state = if it.ready {
                    size_text(it.size)
                } else {
                    match it.progress {
                        Some(p) => format!("Downloading on the service, {:.0}%", p * 100.0),
                        None => "Not ready yet".into(),
                    }
                };
                RowView {
                    section,
                    label: it.name,
                    value: if it.ready {
                        "Open".into()
                    } else {
                        "Waiting".into()
                    },
                    detail: state,
                    kind: 2,
                    on: it.ready,
                }
            }
            RowId::CloudFile(i) => {
                let f = self
                    .files
                    .as_ref()
                    .and_then(|f| f.open.as_ref())
                    .and_then(|(_, files)| files.get(i))
                    .cloned()
                    .unwrap_or(CloudFile {
                        id: String::new(),
                        name: String::new(),
                        size: 0,
                    });
                let (dir, name) = match f.name.rsplit_once('/') {
                    Some((d, n)) => (d.to_owned(), n.to_owned()),
                    None => (String::new(), f.name.clone()),
                };
                let detail = if dir.is_empty() {
                    size_text(f.size)
                } else {
                    format!("{} · {dir}", size_text(f.size))
                };
                RowView {
                    section,
                    label: name,
                    value: "Play".into(),
                    detail,
                    kind: 2,
                    on: true,
                }
            }
            RowId::CloudStatus => {
                let f = self.files.clone().unwrap_or_default();
                let (label, detail) = if f.loading {
                    ("Loading…".to_owned(), String::new())
                } else if let Some(e) = f.error {
                    ("Couldn't load your files".to_owned(), e)
                } else if f.open.is_some() {
                    ("No video files in here".to_owned(), String::new())
                } else {
                    (
                        "Nothing in your account yet".to_owned(),
                        format!("Torrents you add on {} show up here.", f.provider),
                    )
                };
                RowView {
                    section,
                    label,
                    value: String::new(),
                    detail,
                    kind: 3,
                    on: false,
                }
            }
            RowId::AddAddon => RowView {
                section,
                label: "Install an add-on".into(),
                value: "Add".into(),
                detail: "Paste a manifest URL or a stremio:// link".into(),
                kind: 2,
                on: false,
            },
            RowId::Addon(i) => {
                let a = self.addons.get(i).cloned().unwrap_or_default();
                RowView {
                    section,
                    label: a.name,
                    value: if a.enabled { "On".into() } else { "Off".into() },
                    detail: a.detail,
                    kind: 1,
                    on: a.enabled,
                }
            }
            RowId::ShareSignins => switch(
                "Share debrid sign-ins with paired devices",
                self.devices.share_signins,
                "Trakt is never shared; each device signs in itself",
            ),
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
            Command::Down | Command::Next => {
                self.focus = (self.focus + 1).min(self.rows().len() - 1)
            }
            Command::Left => out.extend(self.change(-1)),
            Command::Right => out.extend(self.change(1)),
            Command::Activate | Command::PlayPause => out.extend(self.activate()),
            Command::Back if self.files.is_some() => self.files_back(),
            Command::Back => out.push(Action::Close),
            _ => return (false, out),
        }
        (true, out)
    }

    pub fn hover(&mut self, row: usize) {
        if self.dialog.is_none() && row < self.rows().len() {
            self.focus = row;
        }
    }

    pub fn click(&mut self, row: usize) -> Vec<Action> {
        if self.dialog.is_some() || row >= self.rows().len() {
            return Vec::new();
        }
        self.focus = row;
        self.activate()
    }

    fn dialog_command(&mut self, cmd: Command) -> Vec<Action> {
        let n = self.dialog.as_ref().map_or(0, |d| d.buttons.len());
        if n > 0 {
            let d = self.dialog.as_mut().expect("dialog");
            match cmd {
                Command::Left | Command::Prev => d.button = d.button.saturating_sub(1),
                Command::Right | Command::Next => d.button = (d.button + 1).min(n - 1),
                Command::Activate => {
                    let b = d.button;
                    return self.press(b);
                }
                Command::Back => return self.cancel_dialog(),
                _ => {}
            }
            return Vec::new();
        }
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
        let Some(d) = self.dialog.take() else {
            return Vec::new();
        };
        if d.device == Some(DeviceDialog::Invite) {
            return vec![Action::Device(crate::devices::Request::CloseInvite)];
        }
        if d.target.is_some() && (d.busy || !d.code.is_empty()) {
            vec![Action::Account(AccountAction::Cancel)]
        } else {
            Vec::new()
        }
    }

    /// A dialog button (device dialogs) was pressed.
    pub fn press(&mut self, button: usize) -> Vec<Action> {
        use crate::devices::Request as R;
        let Some(d) = self.dialog.as_ref() else {
            return Vec::new();
        };
        if let Some(AddonDialog::Manage(id)) = d.addon.clone() {
            self.dialog = None;
            let enabled = self
                .addons
                .iter()
                .find(|a| a.id == id)
                .is_some_and(|a| a.enabled);
            let a = match button {
                0 => AddonAction::SetEnabled(id, !enabled),
                1 => AddonAction::Move(id, -1),
                2 => AddonAction::Move(id, 1),
                3 => AddonAction::Remove(id),
                _ => return Vec::new(),
            };
            return vec![Action::Addon(a)];
        }
        let Some(DeviceDialog::Peer(id)) = d.device.clone() else {
            self.dialog = None;
            return Vec::new();
        };
        let name = self
            .devices
            .paired
            .iter()
            .find(|p| p.id == id)
            .map_or_else(String::new, |p| p.name.clone());
        match button {
            0 => {
                self.dialog = Some(Dialog {
                    device: Some(DeviceDialog::Info),
                    title: format!("Syncing with {name}"),
                    body: "Make sure the app is open on the other device.".into(),
                    busy: true,
                    ..Default::default()
                });
                vec![Action::Device(R::Sync(id))]
            }
            1 => {
                self.dialog = None;
                vec![Action::Device(R::Forget(id))]
            }
            _ => {
                self.dialog = None;
                Vec::new()
            }
        }
    }

    /// The API key (or pairing code) typed in the dialog.
    pub fn submit_key(&mut self, key: &str) -> Vec<Action> {
        let Some(d) = self.dialog.as_mut() else {
            return Vec::new();
        };
        if d.link_entry {
            return match crate::links::parse(key) {
                Ok(link) => {
                    self.dialog = None;
                    vec![Action::Cloud(CloudAction::Link(link))]
                }
                Err(e) => {
                    d.error = true;
                    d.body = e;
                    Vec::new()
                }
            };
        }
        if let Some(k) = d.api_key {
            self.dialog = None;
            return vec![Action::SaveKey(k, key.trim().to_owned())];
        }
        if d.addon == Some(AddonDialog::Install) {
            if d.busy || key.trim().is_empty() {
                return Vec::new();
            }
            d.busy = true;
            d.error = false;
            d.body = "Installing…".into();
            return vec![Action::Addon(AddonAction::Install(key.trim().to_owned()))];
        }
        if let Some(DeviceDialog::Pair(id)) = d.device.clone() {
            if d.busy || key.trim().is_empty() {
                return Vec::new();
            }
            d.busy = true;
            d.error = false;
            d.body = "Pairing…".into();
            return vec![Action::Device(crate::devices::Request::Pair {
                id,
                code: key.to_owned(),
            })];
        }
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
            RowId::Key(k) => {
                let remove = if self.keys_set.contains(&k) {
                    " Leave it empty and press Enter to remove the saved key."
                } else {
                    ""
                };
                self.dialog = Some(Dialog {
                    api_key: Some(k),
                    title: format!("{} key", k.name()),
                    body: format!("Paste your {} key. Get one here:{remove}", k.name()),
                    url: k.url().into(),
                    key_entry: true,
                    plain_entry: true,
                    ..Default::default()
                });
                Vec::new()
            }
            RowId::PlayLink => {
                self.dialog = Some(Dialog {
                    link_entry: true,
                    title: "Play a link or magnet".into(),
                    body: "Paste a magnet link, an info hash or a video URL. Torrents play through your debrid service when you're signed in, otherwise through built-in torrent streaming.".into(),
                    key_entry: true,
                    plain_entry: true,
                    ..Default::default()
                });
                Vec::new()
            }
            RowId::MyFiles => {
                self.files = Some(Files {
                    provider: self.debrid_name.clone().unwrap_or_default(),
                    loading: true,
                    back_focus: vec![self.focus],
                    ..Default::default()
                });
                self.focus = 0;
                vec![Action::Cloud(CloudAction::List)]
            }
            RowId::CloudItem(i) => {
                let Some(f) = self.files.as_mut() else {
                    return Vec::new();
                };
                let Some(item) = f.items.get(i).cloned().filter(|it| it.ready) else {
                    return Vec::new();
                };
                f.back_focus.push(self.focus);
                self.focus = 0;
                if item.files.is_empty() {
                    f.open = Some((i, Vec::new()));
                    f.loading = true;
                    vec![Action::Cloud(CloudAction::Files(item))]
                } else {
                    f.open = Some((i, playable_files(item.files.clone())));
                    Vec::new()
                }
            }
            RowId::CloudFile(j) => {
                let Some(f) = self.files.as_ref() else {
                    return Vec::new();
                };
                let Some((i, files)) = &f.open else {
                    return Vec::new();
                };
                match (f.items.get(*i), files.get(j)) {
                    (Some(item), Some(file)) => {
                        vec![Action::Cloud(CloudAction::Play(item.clone(), file.clone()))]
                    }
                    _ => Vec::new(),
                }
            }
            RowId::CloudStatus => Vec::new(),
            RowId::AddAddon => {
                self.dialog = Some(Dialog {
                    addon: Some(AddonDialog::Install),
                    title: "Install an add-on".into(),
                    body: "Paste the add-on's manifest URL (ending in manifest.json) or its stremio:// link.".into(),
                    key_entry: true,
                    plain_entry: true,
                    ..Default::default()
                });
                Vec::new()
            }
            RowId::Addon(i) => {
                let Some(a) = self.addons.get(i).cloned() else {
                    return Vec::new();
                };
                let mut buttons = vec![if a.enabled { "Turn off" } else { "Turn on" }.to_owned()];
                buttons.extend(["Up", "Down", "Remove", "Close"].map(String::from));
                self.dialog = Some(Dialog {
                    addon: Some(AddonDialog::Manage(a.id)),
                    title: a.name,
                    body: format!(
                        "{}. Add-ons higher in the list come first in catalogs and sources.",
                        a.detail
                    ),
                    buttons,
                    ..Default::default()
                });
                Vec::new()
            }
            RowId::ShowCode => {
                if !self.devices.available {
                    return Vec::new();
                }
                self.dialog = Some(Dialog {
                    device: Some(DeviceDialog::Invite),
                    title: "Pair a device".into(),
                    body: "Getting a code…".into(),
                    busy: true,
                    ..Default::default()
                });
                vec![Action::Device(crate::devices::Request::OpenInvite)]
            }
            RowId::Nearby(i) => {
                let Some(d) = self.devices.nearby.get(i).cloned() else {
                    return Vec::new();
                };
                self.dialog = Some(Dialog {
                    device: Some(DeviceDialog::Pair(d.id)),
                    title: format!("Pair with {}", d.name),
                    body: format!("Type the code that {} shows.", d.name),
                    key_entry: true,
                    plain_entry: true,
                    ..Default::default()
                });
                Vec::new()
            }
            RowId::Paired(i) => {
                let Some(d) = self.devices.paired.get(i).cloned() else {
                    return Vec::new();
                };
                self.dialog = Some(Dialog {
                    device: Some(DeviceDialog::Peer(d.id)),
                    title: d.name,
                    body: format!(
                        "{}. Syncing copies settings and add-ons both ways.",
                        d.detail
                    ),
                    buttons: vec!["Sync now".into(), "Forget".into(), "Close".into()],
                    ..Default::default()
                });
                Vec::new()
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
            RowId::AddAddon
            | RowId::PlayLink
            | RowId::MyFiles
            | RowId::CloudItem(_)
            | RowId::CloudFile(_)
            | RowId::CloudStatus
            | RowId::Key(_) => return Vec::new(),
            RowId::Addon(i) => {
                return match self.addons.get_mut(i) {
                    Some(a) => {
                        a.enabled = !a.enabled;
                        vec![Action::Addon(AddonAction::SetEnabled(
                            a.id.clone(),
                            a.enabled,
                        ))]
                    }
                    None => Vec::new(),
                };
            }
            RowId::Debrid(_)
            | RowId::Trakt
            | RowId::ShowCode
            | RowId::Nearby(_)
            | RowId::Paired(_) => return Vec::new(),
            RowId::ShareSignins => {
                let on = !self.devices.share_signins;
                self.devices.share_signins = on;
                return vec![Action::Device(crate::devices::Request::ShareSignins(on))];
            }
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

    // ---- file browser ---------------------------------------------------

    /// The screen title.
    pub fn title(&self) -> String {
        match &self.files {
            Some(f) => match &f.open {
                Some((i, _)) => f
                    .items
                    .get(*i)
                    .map_or_else(String::new, |it| it.name.clone()),
                None => format!("My {} files", f.provider),
            },
            None => "Settings".into(),
        }
    }

    /// Back out of the browser one level.
    fn files_back(&mut self) {
        let Some(f) = self.files.as_mut() else {
            return;
        };
        let focus = f.back_focus.pop().unwrap_or(0);
        if f.open.take().is_none() {
            self.files = None;
        } else {
            f.loading = false;
            f.error = None;
        }
        self.focus = focus;
        self.focus = self.focus.min(self.rows().len() - 1);
    }

    /// Leave the browser (the back button on the screen header).
    pub fn back(&mut self) -> Vec<Action> {
        if self.dialog.is_some() {
            return self.cancel_dialog();
        }
        if self.files.is_some() {
            self.files_back();
            Vec::new()
        } else {
            vec![Action::Close]
        }
    }

    pub fn cloud_list(&mut self, result: Result<(String, Vec<CloudItem>), String>) {
        let Some(f) = self.files.as_mut() else {
            return;
        };
        f.loading = false;
        match result {
            Ok((provider, items)) => {
                f.provider = provider;
                f.items = items;
                f.error = None;
            }
            Err(e) => f.error = Some(e),
        }
        self.focus = self.focus.min(self.rows().len() - 1);
    }

    pub fn cloud_files(&mut self, item: &str, result: Result<Vec<CloudFile>, String>) {
        let Some(f) = self.files.as_mut() else {
            return;
        };
        let Some((i, files)) = f.open.as_mut() else {
            return;
        };
        if f.items.get(*i).is_none_or(|it| it.id != item) {
            return;
        }
        f.loading = false;
        match result {
            Ok(list) => *files = playable_files(list),
            Err(e) => f.error = Some(e),
        }
        self.focus = self.focus.min(self.rows().len() - 1);
    }

    // ---- add-on events --------------------------------------------------

    pub fn set_addons(&mut self, addons: Vec<AddonView>) {
        self.addons = addons;
        self.focus = self.focus.min(self.rows().len() - 1);
    }

    /// Focus an add-on row by id (after moving it).
    pub fn focus_addon(&mut self, id: &str) {
        if let Some(i) = self.addons.iter().position(|a| a.id == id) {
            self.focus = 1 + i;
        }
    }

    pub fn addon_installed(&mut self, name: String) {
        if self
            .dialog
            .as_ref()
            .is_some_and(|d| d.addon == Some(AddonDialog::Install))
        {
            self.dialog = Some(Dialog {
                title: "Add-on installed".into(),
                body: format!("{name} is ready. Its catalogs are loading on the home screen."),
                ..Default::default()
            });
        }
    }

    pub fn addon_failed(&mut self, message: String) {
        if self
            .dialog
            .as_ref()
            .is_some_and(|d| d.addon == Some(AddonDialog::Install))
        {
            self.dialog = Some(Dialog {
                addon: Some(AddonDialog::Install),
                title: "Install an add-on".into(),
                body: message,
                key_entry: true,
                plain_entry: true,
                error: true,
                ..Default::default()
            });
        }
    }

    // ---- device events --------------------------------------------------

    pub fn set_devices(&mut self, state: crate::devices::State) {
        self.devices = state;
        self.focus = self.focus.min(self.rows().len() - 1);
    }

    pub fn show_invite(&mut self, code: String, link: String) {
        if !matches!(
            self.dialog.as_ref().and_then(|d| d.device.as_ref()),
            Some(DeviceDialog::Invite)
        ) {
            return;
        }
        self.dialog = Some(Dialog {
            device: Some(DeviceDialog::Invite),
            title: "Pair a device".into(),
            body: format!(
                "On the other device open Settings, choose this device ({}) under Devices and type this code, or scan the QR code with the TV app.",
                self.devices.this_name
            ),
            code,
            qr_text: link,
            busy: true,
            ..Default::default()
        });
    }

    /// A device dialog finished (paired, synced, invite closed).
    pub fn device_done(&mut self, title: String, body: String) {
        self.dialog = Some(Dialog {
            device: Some(DeviceDialog::Info),
            title,
            body,
            ..Default::default()
        });
    }

    pub fn device_failed(&mut self, message: String) {
        let pairing = match self.dialog.as_ref().and_then(|d| d.device.clone()) {
            Some(DeviceDialog::Pair(id)) => Some(id),
            _ => None,
        };
        let title = self
            .dialog
            .as_ref()
            .map_or_else(String::new, |d| d.title.clone());
        self.dialog = Some(Dialog {
            key_entry: pairing.is_some(),
            plain_entry: pairing.is_some(),
            device: Some(pairing.map_or(DeviceDialog::Info, DeviceDialog::Pair)),
            title: if title.is_empty() {
                "Devices".into()
            } else {
                title
            },
            body: message,
            error: true,
            ..Default::default()
        });
    }

    // ---- account events -------------------------------------------------

    /// A service key was saved (or removed).
    pub fn key_saved(&mut self, k: ApiKey, set: bool, error: Option<String>) {
        if error.is_none() {
            if set {
                self.keys_set.insert(k);
            } else {
                self.keys_set.remove(&k);
            }
        }
        let (title, body) = match error {
            Some(e) => ("Couldn't save the key".to_owned(), e),
            None if set => (
                format!("{} key saved", k.name()),
                "Restart Ardeo to start using it.".to_owned(),
            ),
            None => (
                format!("{} key removed", k.name()),
                "Restart Ardeo to apply.".to_owned(),
            ),
        };
        self.dialog = Some(Dialog {
            title,
            body,
            ..Default::default()
        });
    }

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

/// Video files only when there are any (else everything), largest first.
fn playable_files(mut files: Vec<CloudFile>) -> Vec<CloudFile> {
    const VIDEO: &[&str] = &[
        "mkv", "mp4", "avi", "mov", "m4v", "webm", "ts", "m2ts", "wmv", "mpg", "mpeg", "flv",
    ];
    let is_video = |f: &CloudFile| {
        f.name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| VIDEO.contains(&ext.to_ascii_lowercase().as_str()))
    };
    if files.iter().any(is_video) {
        files.retain(is_video);
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    files
}

fn size_text(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        format!("{:.0} MB", bytes as f64 / 1e6)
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
        p.focus = p.rows().iter().position(|r| r.0 == id).unwrap();
    }

    #[test]
    fn api_key_rows_save_and_remove() {
        let mut p = page();
        row(&mut p, RowId::Key(ApiKey::Tmdb));
        assert_eq!(p.rows()[p.focus].1, "API keys");
        assert!(p.activate().is_empty());
        let d = p.dialog.as_ref().unwrap();
        assert!(d.key_entry && d.url.contains("themoviedb"));
        assert_eq!(
            p.submit_key("  abc123 "),
            vec![Action::SaveKey(ApiKey::Tmdb, "abc123".into())]
        );
        p.key_saved(ApiKey::Tmdb, true, None);
        assert!(p.keys_set.contains(&ApiKey::Tmdb));
        assert_eq!(p.views()[p.focus].value, "Change");
        p.dialog = None;
        p.activate();
        assert_eq!(
            p.submit_key(""),
            vec![Action::SaveKey(ApiKey::Tmdb, String::new())]
        );
        p.key_saved(ApiKey::Tmdb, false, None);
        assert!(!p.keys_set.contains(&ApiKey::Tmdb));
    }

    fn devices() -> crate::devices::State {
        use crate::devices::Device;
        crate::devices::State {
            available: true,
            this_name: "PC".into(),
            nearby: vec![Device {
                id: "tv".into(),
                name: "Living room TV".into(),
                detail: String::new(),
            }],
            paired: vec![Device {
                id: "pc2".into(),
                name: "Laptop".into(),
                detail: "PC · synced just now".into(),
            }],
            share_signins: false,
        }
    }

    #[test]
    fn browse_debrid_files() {
        let mut p = page();
        p.debrid_name = Some("TorBox".into());
        row(&mut p, RowId::MyFiles);
        let (_, a) = p.command(Command::Activate);
        assert_eq!(a, vec![Action::Cloud(CloudAction::List)]);
        assert_eq!(p.title(), "My TorBox files");
        let file = |n: &str| CloudFile {
            id: n.into(),
            name: n.into(),
            size: 1,
        };
        let item = CloudItem {
            id: "1".into(),
            name: "Sintel".into(),
            size: 1,
            ready: true,
            progress: None,
            files: vec![file("Sintel/sintel.mkv"), file("Sintel/readme.txt")],
        };
        p.cloud_list(Ok(("TorBox".into(), vec![item.clone()])));
        assert_eq!(p.rows(), vec![(RowId::CloudItem(0), "")]);
        p.command(Command::Activate);
        assert_eq!(p.title(), "Sintel");
        assert_eq!(p.rows().len(), 1, "only the video");
        let (_, a) = p.command(Command::Activate);
        assert_eq!(
            a,
            vec![Action::Cloud(CloudAction::Play(
                item,
                file("Sintel/sintel.mkv")
            ))]
        );
        p.command(Command::Back);
        assert_eq!(p.title(), "My TorBox files");
        p.command(Command::Back);
        assert_eq!(p.title(), "Settings");
        assert_eq!(p.row(), RowId::MyFiles);
    }

    #[test]
    fn play_a_link() {
        let mut p = page();
        row(&mut p, RowId::PlayLink);
        p.command(Command::Activate);
        assert!(p.submit_key("nonsense").is_empty());
        assert!(p.dialog.as_ref().unwrap().error);
        let a = p.submit_key("https://example.com/v.mp4");
        assert_eq!(
            a,
            vec![Action::Cloud(CloudAction::Link(crate::links::Link::Url(
                "https://example.com/v.mp4".into()
            )))]
        );
        assert!(p.dialog.is_none());
    }

    #[test]
    fn manage_addons() {
        let mut p = page();
        p.set_addons(vec![AddonView {
            id: "a".into(),
            name: "A".into(),
            detail: String::new(),
            enabled: true,
        }]);
        row(&mut p, RowId::Addon(0));
        let (_, a) = p.command(Command::Left);
        assert_eq!(
            a,
            vec![Action::Addon(AddonAction::SetEnabled("a".into(), false))]
        );
        p.command(Command::Activate);
        assert_eq!(p.dialog.as_ref().unwrap().buttons[0], "Turn on");
        p.command(Command::Right);
        p.command(Command::Right);
        let (_, a) = p.command(Command::Activate);
        assert_eq!(a, vec![Action::Addon(AddonAction::Move("a".into(), 1))]);
        row(&mut p, RowId::AddAddon);
        p.command(Command::Activate);
        let a = p.submit_key(" stremio://x/manifest.json ");
        assert_eq!(
            a,
            vec![Action::Addon(AddonAction::Install(
                "stremio://x/manifest.json".into()
            ))]
        );
        p.addon_failed("nope".into());
        assert!(p.dialog.as_ref().unwrap().error);
    }

    #[test]
    fn pair_with_a_nearby_device() {
        use crate::devices::Request as R;
        let mut p = page();
        p.set_devices(devices());
        row(&mut p, RowId::Nearby(0));
        p.command(Command::Activate);
        let d = p.dialog.clone().unwrap();
        assert!(d.key_entry && d.plain_entry);
        let a = p.submit_key("ABCD-1234");
        assert!(
            matches!(&a[..], [Action::Device(R::Pair { id, code })] if id == "tv" && code == "ABCD-1234")
        );
        p.device_failed("The code is not right.".into());
        assert!(p.dialog.as_ref().unwrap().key_entry);
    }

    #[test]
    fn paired_device_dialog_buttons() {
        use crate::devices::Request as R;
        let mut p = page();
        p.set_devices(devices());
        row(&mut p, RowId::Paired(0));
        p.command(Command::Activate);
        assert_eq!(p.dialog.as_ref().unwrap().buttons.len(), 3);
        p.command(Command::Right);
        let (_, a) = p.command(Command::Activate);
        assert!(matches!(&a[..], [Action::Device(R::Forget(id))] if id == "pc2"));
        assert!(p.dialog.is_none());
        row(&mut p, RowId::ShowCode);
        let (_, a) = p.command(Command::Activate);
        assert!(matches!(&a[..], [Action::Device(R::OpenInvite)]));
        p.show_invite("ABCD-1234".into(), "mpsync://x".into());
        assert_eq!(p.dialog.as_ref().unwrap().qr_text, "mpsync://x");
        let a = p.cancel_dialog();
        assert!(matches!(&a[..], [Action::Device(R::CloseInvite)]));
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
        assert_eq!(p.focus, p.rows().len() - 1);
        assert_eq!(p.command(Command::Back).1, vec![Action::Close]);
    }

    #[test]
    fn code_sign_in_flow() {
        let mut p = page();
        let rd = Target::Debrid(DebridService::RealDebrid);
        row(&mut p, RowId::Debrid(DebridService::RealDebrid));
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
        assert_eq!(p.views()[p.focus].detail, "Signed in as liam");
        p.command(Command::Activate); // closes the "All set" dialog
        assert!(p.dialog.is_none());
        assert_eq!(
            p.command(Command::Activate).1,
            vec![Action::Account(AccountAction::SignOut(rd))]
        );
        assert_eq!(p.views()[p.focus].value, "Sign in");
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
