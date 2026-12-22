//! Settings screen state: accounts, playback and subtitle preferences.
//!
//! Pure logic like the player session: commands in, [`Action`]s out. A
//! sidebar lists the sections (focus column 1, one lane per section) and
//! the selected section's rows fill the rest (column 0, one lane per row).
//! In the sidebar Up / Down pick a section and Right / Enter go into it. In
//! a section Left / Right change a choice (Left on any other row goes back
//! to the sidebar), Enter toggles or runs the row's action, Esc closes a
//! dialog, then goes back to the sidebar, then closes the screen.

use crate::accounts::Target;
use crate::input::Command;
use mp_core::debrid::{CloudFile, CloudItem};
use mp_core::settings::Settings;
use mp_core::settings::secrets::DebridService;
use mp_core::settings::settings::{
    Accent, CardSize, Corners, SkipMode, SubtitleBorder, ThemePreset,
};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowId {
    /// Guest mode or the Nitebox cloud sync account.
    NiteboxAccount,
    /// The sync server: Nitebox's own or a self-hosted one.
    SyncServer,
    /// Sync debrid and other sign-ins through the cloud account.
    CloudSignins,
    Debrid(DebridService),
    Trakt,
    Torrent,
    SkipIntro,
    SkipRecap,
    NextEpisode,
    Autoplay,
    /// How long the "Up next" card counts down.
    Countdown,
    PauseMinimized,
    /// Android: ExoPlayer or mpv.
    AndroidPlayer,
    /// Phones: keep playing in the background.
    BackgroundAudio,
    AniSkip,
    DetectIntros,
    AudioLanguage,
    /// Second choice of audio language, or none.
    AudioLanguage2,
    /// Even out loud and quiet sounds.
    NightMode,
    DialogueBoost,
    EpisodeReminders,
    SubAuto,
    SubLanguage,
    SubSize,
    SubStyle,
    SubColor,
    /// Subtitle height above the bottom edge.
    SubPosition,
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
    /// Show what is playing on Discord.
    Discord,
    /// About: the version, and where data is kept.
    Version,
    DataFolder,
    /// Data sources credited (TMDB asks for it).
    Credits,
    /// What the sync server stores (opens the privacy page).
    Privacy,
    /// Check for (or install) an update.
    CheckUpdates,
    /// Check for updates when the app starts.
    UpdateOnStart,
    /// Saved crash reports: report or open the folder.
    CrashReports,
    /// Send crash reports to Sentry (opt-in; only in builds with a key).
    SendCrashReports,
    /// A profile (Settings > Profiles), and adding one.
    Profile(usize),
    AddProfile,
    AddKidsProfile,
    /// Local library: add a folder, scan, and each folder.
    LocalAdd,
    LocalScan,
    LocalFolder(usize),
    /// Settings > Appearance (the profile in use's look).
    ThemePreset,
    AccentColor,
    CardSize,
    Corners,
    ReduceMotion,
}

/// A sidebar entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    Accounts,
    /// Who watches: each profile has its own watchlist and progress.
    Profiles,
    /// Theme, accent colour, card size (per profile).
    Appearance,
    Addons,
    /// The local library ("My files").
    Library,
    Playback,
    AudioSubtitles,
    Play,
    Keys,
    Integrations,
    About,
}

/// Built for Android (TV): hides desktop-only settings.
const ANDROID: bool = cfg!(target_os = "android");

impl Section {
    pub const ALL: [Self; 11] = [
        Self::Accounts,
        Self::Profiles,
        Self::Appearance,
        Self::Addons,
        Self::Library,
        Self::Playback,
        Self::AudioSubtitles,
        Self::Play,
        Self::Keys,
        Self::Integrations,
        Self::About,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Accounts => "Accounts",
            Self::Profiles => "Profiles",
            Self::Appearance => "Appearance",
            Self::Addons => "Add-ons",
            Self::Library => "My files",
            Self::Playback => "Playback",
            Self::AudioSubtitles => "Audio & subtitles",
            Self::Play => "Links & files",
            Self::Keys => "API keys",
            Self::Integrations => "Integrations",
            Self::About => "About",
        }
    }

    /// Its icon name (ui/components/icons.slint).
    pub fn icon(self) -> &'static str {
        match self {
            Self::Accounts => "user",
            Self::Profiles => "users",
            Self::Appearance => "palette",
            Self::Addons => "puzzle",
            Self::Library => "folder",
            Self::Playback => "play",
            Self::AudioSubtitles => "subtitles",
            Self::Play => "link",
            Self::Keys => "key",
            Self::Integrations => "share",
            Self::About => "info",
        }
    }

    /// Whether the section is ready for release (see `experimental`).
    fn released(self) -> bool {
        !matches!(self, Self::Integrations)
    }

    /// Whether the section means anything on this platform (Discord and
    /// the like are desktop-only).
    fn on_this_platform(self) -> bool {
        // The TV can't read folders yet (needs storage access or SMB).
        !(ANDROID && matches!(self, Self::Integrations | Self::Library))
    }

    /// The sections in the sidebar: unfinished ones only with experimental
    /// features on.
    pub fn shown() -> Vec<Self> {
        let all = crate::experimental::enabled();
        Self::ALL
            .into_iter()
            .filter(|s| (all || s.released()) && s.on_this_platform())
            .collect()
    }

    pub fn index(self) -> usize {
        Self::shown().iter().position(|&s| s == self).unwrap_or(0)
    }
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
    DiscordApp,
}

impl ApiKey {
    pub const ALL: [Self; 8] = [
        Self::Tmdb,
        Self::Omdb,
        Self::MdbList,
        Self::Fanart,
        Self::OpenSubtitles,
        Self::TraktId,
        Self::TraktSecret,
        Self::DiscordApp,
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
            Self::DiscordApp => "Discord application ID",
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
            Self::DiscordApp => "Needed to show what you're watching on Discord",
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
            Self::DiscordApp => "https://discord.com/developers/applications",
        }
    }

    /// Its name in the credential store.
    pub fn store_key(self) -> String {
        use mp_settings::secrets::{
            APP_DISCORD_CLIENT_ID, APP_OPENSUBTITLES_API_KEY, APP_TRAKT_CLIENT_ID,
            APP_TRAKT_CLIENT_SECRET, Account, MetadataService as M,
        };
        match self {
            Self::Tmdb => Account::Metadata(M::Tmdb).key(),
            Self::Omdb => Account::Metadata(M::Omdb).key(),
            Self::MdbList => Account::Metadata(M::MdbList).key(),
            Self::Fanart => Account::Metadata(M::FanartTv).key(),
            Self::OpenSubtitles => APP_OPENSUBTITLES_API_KEY.into(),
            Self::TraktId => APP_TRAKT_CLIENT_ID.into(),
            Self::TraktSecret => APP_TRAKT_CLIENT_SECRET.into(),
            Self::DiscordApp => APP_DISCORD_CLIENT_ID.into(),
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

/// A local library dialog.
#[derive(Debug, Clone, PartialEq)]
pub enum LocalDialog {
    /// Typing a folder's path.
    Add,
    /// One folder: remove it, or close.
    Folder(String),
}

/// A Settings > Profiles dialog.
#[derive(Debug, Clone, PartialEq)]
pub enum ProfileDialog {
    /// Typing a new profile's name.
    Add {
        kids: bool,
    },
    /// One profile, with these buttons.
    Manage(String, Vec<ProfileButton>),
    Rename(String),
    ConfirmDelete(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileButton {
    Switch,
    Rename,
    ToggleKids,
    Delete,
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProfileAction {
    /// Use this profile on this device (after the settings are saved).
    Switch(String),
    /// The profile was removed from the list: delete its library (switching
    /// to the main profile first if it was in use).
    Delete(String),
    /// The profile in use changed (kids on or off): reload Home.
    Refresh,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LocalAction {
    AddFolder(String),
    RemoveFolder(String),
    /// Scan now (also retries titles not found before).
    Scan,
}

const COUNTDOWNS: &[u32] = &[5, 10, 15, 20, 30];

/// Subtitle background: label, border style, mpv colour (`#AARRGGBB`).
const SUB_BACKS: &[(&str, SubtitleBorder, &str)] = &[
    ("Outline", SubtitleBorder::Outline, "#000000"),
    ("See-through box", SubtitleBorder::Box, "#99000000"),
    ("Solid box", SubtitleBorder::Box, "#000000"),
];
/// Subtitle lift from the bottom (mpv `sub-margin-y`).
const SUB_MARGINS: &[(u32, &str)] = &[(34, "Bottom"), (70, "Raised"), (120, "High")];
/// Subtitle sizes in percent of the default (mpv sub-font-size 46 = 100%),
/// the same scale the player's Adjust panel shows.
const SUB_SIZE_PCTS: &[u32] = &[40, 50, 60, 70, 80, 90, 100, 115, 130, 150, 175, 200];
const SUB_SIZE_BASE: f64 = 46.0;

fn sub_font_size(pct: u32) -> u32 {
    (SUB_SIZE_BASE * f64::from(pct) / 100.0).round() as u32
}

/// Settings' subtitle size in percent, from the saved mpv font size.
pub fn sub_size_pct(font_size: u32) -> u32 {
    SUB_SIZE_PCTS[nearest(SUB_SIZE_PCTS.iter().map(|p| sub_font_size(*p)), font_size)]
}
/// Which [`SUB_BACKS`] entry the saved style is.
fn sub_back(s: &Settings) -> usize {
    let st = &s.subtitles.style;
    SUB_BACKS
        .iter()
        .position(|b| b.1 == st.border && b.2.eq_ignore_ascii_case(&st.border_color))
        .unwrap_or(match st.border {
            SubtitleBorder::Outline => 0,
            SubtitleBorder::Box => 2,
        })
}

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
    ("hi", "Hindi"),
    ("ru", "Russian"),
    ("sv", "Swedish"),
    ("da", "Danish"),
    ("no", "Norwegian"),
    ("fi", "Finnish"),
];

/// ISO 639-2 codes (both forms where they differ) for the languages above,
/// so mpv matches tracks tagged either way.
const LANGUAGE_ALIASES: &[(&str, &[&str])] = &[
    ("en", &["eng"]),
    ("es", &["spa"]),
    ("fr", &["fra", "fre"]),
    ("de", &["deu", "ger"]),
    ("it", &["ita"]),
    ("pt", &["por"]),
    ("nl", &["nld", "dut"]),
    ("pl", &["pol"]),
    ("tr", &["tur"]),
    ("ar", &["ara"]),
    ("ja", &["jpn"]),
    ("ko", &["kor"]),
    ("zh", &["zho", "chi"]),
    ("hi", &["hin"]),
    ("ru", &["rus"]),
    ("sv", &["swe"]),
    ("da", &["dan"]),
    ("no", &["nor", "nob", "nno"]),
    ("fi", &["fin"]),
];

/// A language preference list as an mpv `alang` / `slang` value, with the
/// three-letter codes added after each two-letter one.
pub fn mpv_langs(codes: &[String]) -> String {
    let mut out: Vec<&str> = Vec::new();
    for c in codes {
        let c = c.as_str();
        if !out.contains(&c) {
            out.push(c);
        }
        if let Some((_, more)) = LANGUAGE_ALIASES.iter().find(|(k, _)| *k == c) {
            for m in *more {
                if !out.contains(m) {
                    out.push(m);
                }
            }
        }
    }
    out.join(",")
}

fn language_name(code: &str) -> &str {
    LANGUAGES.iter().find(|l| l.0 == code).map_or(code, |l| l.1)
}
const ANDROID_PLAYERS: &[(mp_core::settings::settings::AndroidPlayer, &str)] = &[
    (mp_core::settings::settings::AndroidPlayer::Exo, "ExoPlayer"),
    (mp_core::settings::settings::AndroidPlayer::Mpv, "mpv"),
];

const THEMES: &[(ThemePreset, &str)] = &[
    (ThemePreset::Charcoal, "Charcoal"),
    (ThemePreset::Black, "True black"),
    (ThemePreset::Midnight, "Midnight blue"),
    (ThemePreset::Dim, "Dim grey"),
];

const ACCENTS: &[(Accent, &str)] = &[
    (Accent::Amber, "Amber"),
    (Accent::Red, "Red"),
    (Accent::Pink, "Pink"),
    (Accent::Violet, "Violet"),
    (Accent::Blue, "Blue"),
    (Accent::Teal, "Teal"),
    (Accent::Green, "Green"),
    (Accent::Gold, "Gold"),
];

const CARD_SIZES: &[(CardSize, &str)] = &[
    (CardSize::Compact, "Compact"),
    (CardSize::Normal, "Normal"),
    (CardSize::Large, "Large"),
];

const CORNERS: &[(Corners, &str)] = &[
    (Corners::Square, "Sharp"),
    (Corners::Normal, "Normal"),
    (Corners::Round, "Round"),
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

/// A step of signing in to the Nitebox cloud account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudStep {
    Email,
    Password,
    /// New account: the password again.
    ConfirmPassword,
    Recovery,
    /// Showing a new recovery key.
    ShowRecovery,
    /// Signed in: Sync now / Sign out / Close.
    Manage,
    /// Showing a code for a TV to type.
    LinkTv,
    /// Forgot password: the emailed 6-digit code.
    ResetCode,
    /// Forgot password: the new password.
    ResetPassword,
    /// Forgot password: the new password again.
    ResetConfirm,
    /// No recovery key: confirm erasing the synced data.
    ConfirmFresh,
    /// Signed in: confirm deleting the account from the server.
    ConfirmDelete,
    /// First launch: pick the Nitebox server, your own, or Guest mode.
    Welcome,
    /// A self-hosted sync server's address.
    ServerAddress,
    /// Its access code.
    ServerCode,
}

/// The extra buttons of a cloud sign-in step (beside the entry's own
/// submit button). Dialogs with buttons show no automatic Cancel, so it's
/// listed here.
fn cloud_buttons(step: CloudStep) -> Vec<String> {
    let b = |l: &[&str]| -> Vec<String> { l.iter().map(|s| (*s).to_owned()).collect() };
    match step {
        CloudStep::Password => b(&["Forgot password?", "Cancel"]),
        CloudStep::ResetCode => b(&["Send a new code", "Cancel"]),
        CloudStep::Recovery => b(&["I don't have it", "Cancel"]),
        CloudStep::ConfirmFresh => b(&["Erase and start fresh", "Back"]),
        CloudStep::ConfirmDelete => b(&["Delete my account", "Cancel"]),
        CloudStep::Welcome => b(&["Nitebox server", "My own server", "Guest mode"]),
        CloudStep::ServerAddress => b(&["Use the Nitebox server", "Cancel"]),
        CloudStep::ServerCode => b(&["It has no code", "Cancel"]),
        _ => Vec::new(),
    }
}

/// What an About dialog is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AboutDialog {
    Update,
    Crash,
    /// Android: sending a crash report, then its code.
    CrashSent,
}

/// A sign-in or device dialog.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Dialog {
    pub target: Option<Target>,
    /// The "Play a link" field.
    pub link_entry: bool,
    pub addon: Option<AddonDialog>,
    pub local: Option<LocalDialog>,
    pub profile: Option<ProfileDialog>,
    /// An update or crash report prompt (About).
    pub about: Option<AboutDialog>,
    /// The cloud account sign-in.
    pub cloud: Option<CloudStep>,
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
    /// First-launch server setup: drawn as a full-screen page.
    pub welcome: bool,
    /// A line under each button (the welcome choices).
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Settings changed: save and apply. `engine` when the torrent switch
    /// moved (the playback worker must rebuild).
    Save {
        engine: bool,
    },
    Account(AccountAction),
    Addon(AddonAction),
    Local(LocalAction),
    Profile(ProfileAction),
    Cloud(CloudAction),
    /// The Nitebox cloud account.
    CloudAccount(crate::cloud::Request),
    /// Save (or, when empty, remove) a service key.
    SaveKey(ApiKey, String),
    Update(UpdateAction),
    Crash(CrashAction),
    /// Open a web page in the browser.
    OpenUrl(String),
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UpdateAction {
    Check,
    /// Download and run the installer of the release on offer.
    Install,
    /// Open the release page in the browser.
    OpenPage,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CrashAction {
    /// Open a prefilled GitHub issue for the newest report.
    Report,
    OpenFolder,
    /// Android: send the newest report to the Nitebox server for a code.
    Send,
    /// Don't offer the new reports again.
    Dismiss,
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
    /// Guest mode (default) or the cloud sync account.
    pub account: mp_core::settings::account::Account,
    /// Typed during cloud sign-in, until it finishes.
    cloud_email: String,
    /// The self-hosted server address typed, while asking for its code.
    cloud_server: String,
    /// In the first-launch server setup.
    cloud_welcome: bool,
    cloud_password: String,
    /// The emailed reset code, kept while the new password is typed.
    cloud_reset_code: String,
    /// Signed-in accounts and their user names, if known.
    pub signed_in: HashMap<Target, Option<String>>,
    pub focus: usize,
    pub dialog: Option<Dialog>,
    /// Trakt can be used in this build (an app key is configured).
    pub trakt_available: bool,
    /// Sign-ins are kept in the OS credential store.
    pub persistent: bool,
    pub torrent_compiled_in: bool,
    pub addons: Vec<AddonView>,
    /// Local library folders, and its status line.
    pub local_folders: Vec<String>,
    pub local_status: String,
    /// The signed-in debrid service, for "My … files".
    pub debrid_name: Option<String>,
    pub files: Option<Files>,
    /// Service keys that have a value (Settings, file or environment).
    pub keys_set: std::collections::HashSet<ApiKey>,
    /// The section shown, and whether focus is in the sidebar (and on
    /// which entry: the pointer can hover one that isn't shown).
    pub section: Section,
    pub sidebar: bool,
    pub sidebar_focus: usize,
    /// Walking through the Trakt app key, then signing in.
    trakt_setup: bool,
    /// A Discord application id is known (built in, or under API keys).
    pub discord_available: bool,
    /// Where settings and the library are kept (About).
    pub data_dir: String,
    /// The update check (About).
    pub update: crate::update::Status,
    /// Crash reports kept, and how many are new.
    pub crash_count: usize,
    pub crash_new: usize,
    /// The newest new crash report's first lines (shown on Android).
    pub crash_text: String,
    /// Presses on the version row (see `experimental::TAPS`).
    version_taps: u8,
}

impl SettingsPage {
    pub fn new(settings: Settings, signed_in: HashMap<Target, Option<String>>) -> Self {
        Self {
            settings,
            account: Default::default(),
            cloud_email: String::new(),
            cloud_server: String::new(),
            cloud_welcome: false,
            cloud_password: String::new(),
            cloud_reset_code: String::new(),
            signed_in,
            focus: 0,
            dialog: None,
            trakt_available: true,
            persistent: true,
            torrent_compiled_in: true,
            addons: Vec::new(),
            local_folders: Vec::new(),
            local_status: String::new(),
            debrid_name: None,
            files: None,
            keys_set: Default::default(),
            section: Section::Accounts,
            sidebar: true,
            sidebar_focus: 0,
            trakt_setup: false,
            discord_available: false,
            data_dir: String::new(),
            update: Default::default(),
            crash_count: 0,
            crash_new: 0,
            crash_text: String::new(),
            version_taps: 0,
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
        self.section_rows(self.section)
    }

    /// The rows of a section, with the sub-headings above some of them.
    pub fn section_rows(&self, section: Section) -> Vec<(RowId, &'static str)> {
        use DebridService as D;
        match section {
            Section::Accounts => {
                let mut rows = vec![(RowId::NiteboxAccount, "Nitebox account")];
                if !self.account.is_guest() {
                    rows.push((RowId::CloudSignins, ""));
                }
                rows.push((RowId::SyncServer, ""));
                rows.extend([
                    (RowId::Debrid(D::RealDebrid), "Debrid services"),
                    (RowId::Debrid(D::AllDebrid), ""),
                    (RowId::Debrid(D::Premiumize), ""),
                    (RowId::Debrid(D::TorBox), ""),
                    (RowId::Trakt, "Trakt"),
                ]);
                rows
            }
            Section::Addons => {
                let mut rows = vec![(RowId::AddAddon, "")];
                rows.extend(
                    (0..self.addons.len())
                        .map(|i| (RowId::Addon(i), if i == 0 { "Installed" } else { "" })),
                );
                rows
            }
            Section::Profiles => {
                let n = self.settings.profiles.list.len();
                let mut rows: Vec<(RowId, &'static str)> = (0..n)
                    .map(|i| {
                        (
                            RowId::Profile(i),
                            if i == 0 { "Who's watching" } else { "" },
                        )
                    })
                    .collect();
                if n < mp_core::settings::settings::MAX_PROFILES {
                    rows.push((RowId::AddProfile, "Add"));
                    rows.push((RowId::AddKidsProfile, ""));
                }
                rows
            }
            Section::Appearance => vec![
                (RowId::ThemePreset, "Colours"),
                (RowId::AccentColor, ""),
                (RowId::CardSize, "Layout"),
                (RowId::Corners, ""),
                (RowId::ReduceMotion, ""),
            ],
            Section::Library => {
                let mut rows = vec![(RowId::LocalAdd, ""), (RowId::LocalScan, "")];
                rows.extend(
                    (0..self.local_folders.len())
                        .map(|i| (RowId::LocalFolder(i), if i == 0 { "Folders" } else { "" })),
                );
                rows
            }
            Section::Playback => vec![
                (RowId::Torrent, "Sources"),
                (RowId::SkipIntro, "Skipping"),
                (RowId::SkipRecap, ""),
                (RowId::AniSkip, ""),
                (RowId::DetectIntros, ""),
                (RowId::NextEpisode, "Next episode"),
                (RowId::Autoplay, ""),
                (RowId::Countdown, ""),
                (RowId::EpisodeReminders, "Calendar"),
                (RowId::PauseMinimized, "Window"),
                (RowId::AndroidPlayer, "Player"),
                (RowId::BackgroundAudio, ""),
            ]
            .into_iter()
            .filter(|(r, _)| crate::phone::phone() || *r != RowId::BackgroundAudio)
            .filter(|(r, _)| !ANDROID || *r != RowId::PauseMinimized)
            .filter(|(r, _)| ANDROID || *r != RowId::AndroidPlayer)
            .collect(),
            Section::AudioSubtitles => vec![
                (RowId::AudioLanguage, "Audio"),
                (RowId::AudioLanguage2, ""),
                (RowId::NightMode, ""),
                (RowId::DialogueBoost, ""),
                (RowId::SubAuto, "Subtitles"),
                (RowId::SubLanguage, ""),
                (RowId::SubSize, ""),
                (RowId::SubStyle, ""),
                (RowId::SubColor, ""),
                (RowId::SubPosition, ""),
            ],
            Section::Play => {
                let mut rows = vec![(RowId::PlayLink, "")];
                if self.debrid_name.is_some() {
                    rows.push((RowId::MyFiles, ""));
                }
                rows
            }
            Section::Keys => ApiKey::ALL
                .iter()
                // Discord presence is experimental.
                .filter(|&&k| {
                    k != ApiKey::DiscordApp || (crate::experimental::enabled() && !ANDROID)
                })
                .map(|&k| {
                    let heading = match k {
                        ApiKey::Tmdb => "Metadata",
                        ApiKey::OpenSubtitles => "Subtitles",
                        ApiKey::TraktId => "Trakt",
                        ApiKey::DiscordApp => "Discord",
                        _ => "",
                    };
                    (RowId::Key(k), heading)
                })
                .collect(),
            Section::Integrations => vec![(RowId::Discord, "")],
            Section::About => vec![
                (RowId::Version, ""),
                (RowId::CheckUpdates, "Updates"),
                (RowId::UpdateOnStart, ""),
                (RowId::CrashReports, "Troubleshooting"),
                (RowId::SendCrashReports, ""),
                (RowId::DataFolder, ""),
                (RowId::Credits, "Credits"),
                (RowId::Privacy, "Privacy"),
            ]
            .into_iter()
            // No file browser to open on a TV.
            .filter(|(r, _)| !ANDROID || *r != RowId::DataFolder)
            // Linux updates come from the package manager (Flatpak, AUR,
            // .deb) or a new AppImage, not from the app.
            .filter(|(r, _)| {
                crate::update::SUPPORTED || !matches!(r, RowId::CheckUpdates | RowId::UpdateOnStart)
            })
            // Builds without a Sentry key have nothing to send to.
            .filter(|(r, _)| *r != RowId::SendCrashReports || crate::sentry::configured())
            .collect(),
        }
    }

    /// Show a section (from the sidebar). Leaves the file browser.
    pub fn select_section(&mut self, i: usize) {
        let shown = Section::shown();
        let i = i.min(shown.len() - 1);
        if shown[i] != self.section {
            self.files = None;
            self.focus = 0;
        }
        self.section = shown[i];
        self.sidebar_focus = i;
    }

    /// The heading over the rows: the section, or the folder browsed.
    pub fn heading(&self) -> String {
        match &self.files {
            Some(_) => self.title(),
            None => self.section.name().into(),
        }
    }

    pub fn row(&self) -> RowId {
        let rows = self.rows();
        rows[self.focus.min(rows.len() - 1)].0
    }

    /// A colour swatch beside each row's value: (kind, index), kind 0
    /// none, 1 an accent colour, 2 a theme (Palette.accent-of / scheme-of).
    pub fn swatches(&self) -> Vec<(i32, i32)> {
        let a = self.settings.profiles.current().appearance;
        self.rows()
            .into_iter()
            .map(|(id, _)| match id {
                RowId::AccentColor => (1, a.accent as i32),
                RowId::ThemePreset => (2, a.theme as i32),
                _ => (0, 0),
            })
            .collect()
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
            RowId::CloudSignins => switch(
                "Sync sign-ins",
                self.account.sync_signins,
                "Debrid, OpenSubtitles and metadata keys, end-to-end encrypted. Trakt signs in on each device",
            ),
            RowId::SyncServer => {
                let a = &self.account;
                let detail = match &a.server {
                    Some(url) if a.access_code.is_some() => format!("{url} (with access code)"),
                    Some(url) => url.clone(),
                    None => "Nitebox's free server. You can use your own instead".into(),
                };
                RowView {
                    section,
                    label: "Sync server".into(),
                    value: if a.server.is_some() {
                        "Self-hosted"
                    } else {
                        "Change"
                    }
                    .into(),
                    detail,
                    kind: 2,
                    on: a.server.is_some(),
                }
            }
            RowId::NiteboxAccount => {
                let a = &self.account;
                let (label, value, detail, on) = if a.is_guest() {
                    (
                        "Guest mode",
                        "Sign in",
                        "No account needed. Everything stays on this device",
                        false,
                    )
                } else {
                    (
                        "Cloud sync",
                        "Manage",
                        a.email.as_deref().unwrap_or("Signed in"),
                        true,
                    )
                };
                RowView {
                    section,
                    label: label.into(),
                    value: value.into(),
                    detail: detail.into(),
                    kind: 2,
                    on,
                }
            }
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
                        "Needs a Trakt app: Sign in walks you through it".into()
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
            RowId::Autoplay => switch(
                "Play the next episode automatically",
                s.playback.autoplay_next,
                "When the Up next countdown ends",
            ),
            RowId::Countdown => {
                let v = format!("{} s", s.playback.autoplay_countdown_secs);
                choice("Up next countdown", &v, "How long the Up next card shows")
            }
            RowId::AndroidPlayer => choice(
                "Video player",
                label_of(ANDROID_PLAYERS, &s.playback.android_player),
                "ExoPlayer uses the TV's own video decoders (best for 4K). mpv plays more formats. Applies to the next video",
            ),
            RowId::BackgroundAudio => switch(
                "Keep playing in the background",
                s.playback.background_audio,
                "Sound carries on with the screen off or in another app, with Play / Pause in the notification",
            ),
            RowId::PauseMinimized => switch(
                "Pause when minimised",
                s.playback.pause_on_minimize,
                "Pauses playback when you minimise the window",
            ),
            RowId::ThemePreset => choice(
                "Theme",
                label_of(THEMES, &s.profiles.current().appearance.theme),
                "Background, card and text colours",
            ),
            RowId::AccentColor => choice(
                "Accent colour",
                label_of(ACCENTS, &s.profiles.current().appearance.accent),
                "Buttons, focus and progress bars",
            ),
            RowId::CardSize => choice(
                "Card size",
                label_of(CARD_SIZES, &s.profiles.current().appearance.card_size),
                "Posters in rows and grids",
            ),
            RowId::Corners => choice(
                "Corners",
                label_of(CORNERS, &s.profiles.current().appearance.corners),
                "How round cards, buttons and panels are",
            ),
            RowId::ReduceMotion => switch(
                "Reduce motion",
                s.profiles.current().appearance.reduce_motion,
                "No sliding or zooming, shorter fades",
            ),
            RowId::NightMode => switch(
                "Night mode",
                s.playback.night_mode,
                "Quieter explosions, clearer dialogue",
            ),
            RowId::DialogueBoost => switch(
                "Dialogue boost",
                s.playback.dialogue_boost,
                "Lifts voices above music and effects. Also in the player: press D",
            ),
            RowId::EpisodeReminders => switch(
                "New episode reminders",
                s.playback.new_episode_reminders,
                "A notice when a new episode of a show you watch is out",
            ),
            RowId::AudioLanguage => {
                let code = s.languages.audio.first().map_or("en", String::as_str);
                choice(
                    "Audio language",
                    language_name(code),
                    "Picked first when a video has several",
                )
            }
            RowId::AudioLanguage2 => {
                let v = s
                    .languages
                    .audio
                    .get(1)
                    .map_or("None", |c| language_name(c));
                choice(
                    "Second audio language",
                    v,
                    "Used when the first isn't there",
                )
            }
            RowId::Discord => {
                let detail = if self.discord_available {
                    "Shows the title on your Discord profile while it plays"
                } else {
                    "Needs a Discord application ID under API keys"
                };
                switch(
                    "Show what I'm watching on Discord",
                    s.integrations.discord_presence,
                    detail,
                )
            }
            RowId::Version => RowView {
                section,
                label: format!("Nitebox {}", env!("CARGO_PKG_VERSION")),
                value: String::new(),
                detail: if self.version_taps > 0 && self.version_taps < crate::experimental::TAPS {
                    let left = crate::experimental::TAPS - self.version_taps;
                    format!("{left} more to switch experimental features")
                } else if crate::experimental::enabled() {
                    "Experimental features on".into()
                } else {
                    "Free software under the GPL 3.0 or later".into()
                },
                kind: 3,
                on: false,
            },
            RowId::CheckUpdates => {
                use crate::update::Status as U;
                let value = match &self.update {
                    U::Available(_) => "Update now",
                    U::Checking | U::Downloading(..) | U::Installing => "Please wait",
                    _ => "Check now",
                };
                RowView {
                    section,
                    label: "Check for updates".into(),
                    value: value.into(),
                    detail: self.update.describe(),
                    kind: 2,
                    on: matches!(self.update, U::Available(_)),
                }
            }
            RowId::UpdateOnStart => switch(
                "Check for updates on start",
                s.updates.check_on_start,
                "Only asks GitHub for the latest release; nothing about you is sent",
            ),
            RowId::SendCrashReports => switch(
                "Send crash reports",
                s.updates.send_crash_reports,
                "Sends crash details to Sentry to help fix bugs. No name, email or file names",
            ),
            RowId::CrashReports => {
                let (value, detail) = if self.crash_new > 0 {
                    (
                        "Report",
                        format!(
                            "{} new since last time. Nothing is sent unless you choose to",
                            self.crash_new
                        ),
                    )
                } else if ANDROID {
                    if self.crash_count > 0 {
                        (
                            "View",
                            "Shows the newest report. Nothing is sent unless you choose to".into(),
                        )
                    } else {
                        ("None", "Reports stay on this TV unless you send one".into())
                    }
                } else if self.crash_count > 0 {
                    (
                        "Open folder",
                        format!(
                            "{} kept on this computer{}",
                            self.crash_count,
                            if s.updates.send_crash_reports && crate::sentry::configured() {
                                ""
                            } else {
                                ", never sent automatically"
                            }
                        ),
                    )
                } else {
                    (
                        "Open folder",
                        "None. Reports stay on this computer unless you send one".into(),
                    )
                };
                RowView {
                    section,
                    label: "Crash reports".into(),
                    value: value.into(),
                    detail,
                    kind: 2,
                    on: self.crash_new > 0,
                }
            }
            RowId::Credits => RowView {
                section,
                label: "Movie and series data from TMDB, reviews from Trakt and TMDB".into(),
                value: String::new(),
                detail: format!(
                    "{}. {}.",
                    crate::builtin::TMDB_NOTICE,
                    crate::reviews::TRAKT_NOTICE
                )
                .into(),
                kind: 3,
                on: false,
            },
            RowId::Privacy => RowView {
                section,
                label: "Privacy".into(),
                value: if ANDROID {
                    String::new()
                } else {
                    "Open".into()
                },
                detail: format!(
                    "What the cloud sync server stores and how to delete your account: {}",
                    crate::cloud::PRIVACY_URL
                ),
                kind: if ANDROID { 3 } else { 2 },
                on: false,
            },
            RowId::DataFolder => RowView {
                section,
                label: "Data folder".into(),
                value: String::new(),
                detail: self.data_dir.clone(),
                kind: 3,
                on: false,
            },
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
                let pct = sub_size_pct(s.subtitles.style.font_size);
                let label = if pct == 100 {
                    "100% (default)".to_owned()
                } else {
                    format!("{pct}%")
                };
                choice("Size", &label, "")
            }
            RowId::SubStyle => choice("Background", SUB_BACKS[sub_back(s)].0, ""),
            RowId::SubPosition => {
                let i = nearest(SUB_MARGINS.iter().map(|x| x.0), s.subtitles.style.margin_y);
                choice("Position", SUB_MARGINS[i].1, "")
            }
            RowId::SubColor => {
                let c = s.subtitles.style.color.to_ascii_uppercase();
                let name = SUB_COLORS
                    .iter()
                    .find(|x| x.0 == c)
                    .map_or("Custom", |x| x.1);
                choice("Colour", name, "")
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
            RowId::Profile(i) => {
                let ps = &self.settings.profiles;
                let p = ps.list.get(i).cloned().unwrap_or_default();
                let active = ps.current().id == p.id;
                RowView {
                    section,
                    label: p.name,
                    value: if active { "In use" } else { "Manage" }.into(),
                    detail: if p.kids {
                        "Kids profile: family titles only".into()
                    } else {
                        String::new()
                    },
                    kind: 2,
                    on: false,
                }
            }
            RowId::AddProfile => RowView {
                section,
                label: "Add a profile".into(),
                value: "Add".into(),
                detail: "Its own watchlist, progress and Continue watching".into(),
                kind: 2,
                on: false,
            },
            RowId::AddKidsProfile => RowView {
                section,
                label: "Add a kids profile".into(),
                value: "Add".into(),
                detail: "Shows family titles only".into(),
                kind: 2,
                on: false,
            },
            RowId::LocalAdd => RowView {
                section,
                label: "Add a folder".into(),
                value: "Add".into(),
                detail: "Movies and shows on this PC, a USB drive or a network share".into(),
                kind: 2,
                on: false,
            },
            RowId::LocalScan => RowView {
                section,
                label: "Scan for new videos".into(),
                value: if crate::local::scanning() {
                    "Scanning".into()
                } else {
                    "Scan now".into()
                },
                detail: self.local_status.clone(),
                kind: 2,
                on: false,
            },
            RowId::LocalFolder(i) => RowView {
                section,
                label: self.local_folders.get(i).cloned().unwrap_or_default(),
                value: "Manage".into(),
                detail: String::new(),
                kind: 2,
                on: false,
            },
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
        }
    }

    /// Handle a key. Returns whether it was used, and actions.
    pub fn command(&mut self, cmd: Command) -> (bool, Vec<Action>) {
        if self.dialog.is_some() {
            return (true, self.dialog_command(cmd));
        }
        let mut out = Vec::new();
        if self.sidebar && self.files.is_none() {
            let n = Section::shown().len();
            match cmd {
                Command::Up | Command::Prev => {
                    self.select_section(self.sidebar_focus.saturating_sub(1))
                }
                Command::Down | Command::Next => {
                    self.select_section((self.sidebar_focus + 1).min(n - 1))
                }
                Command::Right | Command::Activate => {
                    // Keyboard focus may have been left on a hovered entry.
                    self.select_section(self.sidebar_focus);
                    self.sidebar = false;
                    self.focus = self.focus.min(self.rows().len() - 1);
                }
                Command::Left => {}
                Command::Back => out.push(Action::Close),
                _ => return (false, out),
            }
            return (true, out);
        }
        let choice = self.files.is_none() && self.view(self.row(), "").kind == 0;
        match cmd {
            Command::Up | Command::Prev => self.focus = self.focus.saturating_sub(1),
            Command::Down | Command::Next => {
                self.focus = (self.focus + 1).min(self.rows().len() - 1)
            }
            Command::Left if choice => out.extend(self.change(-1)),
            Command::Right if choice => out.extend(self.change(1)),
            Command::Left if self.files.is_none() => self.back_to_sidebar(),
            Command::Left | Command::Right => {}
            Command::Activate | Command::PlayPause => out.extend(self.activate()),
            Command::Back if self.files.is_some() => self.files_back(),
            Command::Back => self.back_to_sidebar(),
            _ => return (false, out),
        }
        (true, out)
    }

    fn back_to_sidebar(&mut self) {
        self.sidebar = true;
        self.sidebar_focus = self.section.index();
    }

    /// The pointer moved onto a row (`col` 0) or a sidebar entry (`col` 1).
    /// Only moves the highlight: never changes the section or scrolls.
    pub fn hover(&mut self, lane: usize, col: usize) {
        if self.dialog.is_some() {
            return;
        }
        if col == 1 {
            if lane < Section::shown().len() {
                self.sidebar = true;
                self.sidebar_focus = lane;
            }
        } else if lane < self.rows().len() {
            self.sidebar = false;
            self.focus = lane;
        }
    }

    pub fn click(&mut self, lane: usize, col: usize) -> Vec<Action> {
        if self.dialog.is_some() {
            return Vec::new();
        }
        if col == 1 {
            self.select_section(lane);
            self.sidebar = true;
            return Vec::new();
        }
        if lane >= self.rows().len() {
            return Vec::new();
        }
        self.sidebar = false;
        self.focus = lane;
        self.activate()
    }

    fn dialog_command(&mut self, cmd: Command) -> Vec<Action> {
        // Beside a text field the buttons are for the mouse; keys and the
        // remote stay with the field (Enter submits it).
        let n = self
            .dialog
            .as_ref()
            .filter(|d| !d.key_entry)
            .map_or(0, |d| d.buttons.len());
        if n > 0 {
            let d = self.dialog.as_mut().expect("dialog");
            match cmd {
                // Left/Right for a row of buttons, Up/Down for a column.
                Command::Left | Command::Up | Command::Prev => {
                    d.button = d.button.saturating_sub(1)
                }
                Command::Right | Command::Down | Command::Next => {
                    d.button = (d.button + 1).min(n - 1)
                }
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
        self.trakt_setup = false;
        if d.cloud.is_some() {
            self.cloud_password.clear();
            self.cloud_reset_code.clear();
        }
        if self.cloud_welcome {
            // Back steps back through the setup; the first page needs a choice.
            match d.cloud {
                Some(CloudStep::Welcome) => self.dialog = Some(d),
                Some(CloudStep::ServerCode) if !d.busy => self.cloud_server_dialog(String::new()),
                Some(CloudStep::ServerAddress) if !d.busy => self.welcome_dialog(),
                _ => self.dialog = Some(d),
            }
            return Vec::new();
        }
        if matches!(
            d.cloud,
            Some(
                CloudStep::Email
                    | CloudStep::Password
                    | CloudStep::ConfirmPassword
                    | CloudStep::Recovery
                    | CloudStep::LinkTv
                    | CloudStep::ResetCode
                    | CloudStep::ResetPassword
                    | CloudStep::ResetConfirm
                    | CloudStep::ConfirmFresh
            )
        ) {
            return vec![Action::CloudAccount(crate::cloud::Request::Cancel)];
        }
        if matches!(d.about, Some(AboutDialog::Crash | AboutDialog::CrashSent)) {
            return vec![Action::Crash(CrashAction::Dismiss)];
        }
        if d.target.is_some() && (d.busy || !d.code.is_empty()) {
            vec![Action::Account(AccountAction::Cancel)]
        } else {
            Vec::new()
        }
    }

    /// A dialog button (device dialogs) was pressed.
    pub fn press(&mut self, button: usize) -> Vec<Action> {
        let Some(d) = self.dialog.as_ref() else {
            return Vec::new();
        };
        if let Some(step) = d.cloud
            && step != CloudStep::Manage
        {
            use crate::cloud::Request as C;
            if d.busy {
                return Vec::new();
            }
            return match (step, button) {
                (CloudStep::Password, 0) => {
                    let email = self.cloud_email.clone();
                    self.cloud_busy(&format!("Sending a reset code to {email}…"));
                    vec![Action::CloudAccount(C::ResetStart { email })]
                }
                (CloudStep::ResetCode, 0) => {
                    let email = self.cloud_email.clone();
                    self.cloud_busy(&format!("Sending a new code to {email}…"));
                    vec![Action::CloudAccount(C::ResetStart { email })]
                }
                (CloudStep::Recovery, 0) => {
                    self.cloud_confirm_fresh();
                    Vec::new()
                }
                (CloudStep::ConfirmFresh, 0) => {
                    self.cloud_busy("Erasing synced data and starting fresh…");
                    vec![Action::CloudAccount(C::StartFresh)]
                }
                (CloudStep::ConfirmFresh, _) => {
                    self.cloud_need_recovery();
                    Vec::new()
                }
                (CloudStep::ConfirmDelete, 0) => {
                    self.cloud_busy("Deleting your account…");
                    vec![Action::CloudAccount(C::DeleteAccount)]
                }
                (CloudStep::ConfirmDelete, _) => {
                    self.cloud_manage_dialog();
                    Vec::new()
                }
                (CloudStep::Welcome, 0) => {
                    self.cloud_busy("Setting up…");
                    vec![Action::CloudAccount(C::SetServer {
                        address: String::new(),
                        code: crate::cloud::Secret(String::new()),
                    })]
                }
                (CloudStep::Welcome, 1) => {
                    self.cloud_server_dialog(String::new());
                    Vec::new()
                }
                (CloudStep::Welcome, _) => {
                    self.cloud_welcome = false;
                    self.dialog = None;
                    vec![Action::CloudAccount(C::FinishWelcome), Action::Close]
                }
                (CloudStep::ServerAddress, _) if self.cloud_welcome => {
                    self.welcome_dialog();
                    Vec::new()
                }
                (CloudStep::ServerCode, 1) if self.cloud_welcome => {
                    self.cloud_server_dialog(String::new());
                    Vec::new()
                }
                (CloudStep::ServerAddress, 0) => {
                    self.cloud_busy("Switching to the Nitebox server…");
                    vec![Action::CloudAccount(C::SetServer {
                        address: String::new(),
                        code: crate::cloud::Secret(String::new()),
                    })]
                }
                (CloudStep::ServerCode, 0) => {
                    let address = self.cloud_server.clone();
                    self.cloud_busy(&format!("Checking {address}…"));
                    vec![Action::CloudAccount(C::SetServer {
                        address,
                        code: crate::cloud::Secret(String::new()),
                    })]
                }
                _ => self.cancel_dialog(),
            };
        }
        if d.cloud == Some(CloudStep::Manage) {
            use crate::cloud::Request as C;
            return match button {
                0 => {
                    self.cloud_busy("Syncing…");
                    vec![Action::CloudAccount(C::Sync { manual: true })]
                }
                1 => {
                    self.cloud_busy("Making a code…");
                    vec![Action::CloudAccount(C::LinkTv)]
                }
                2 => {
                    self.cloud_busy("Making a new recovery key…");
                    vec![Action::CloudAccount(C::NewRecoveryKey)]
                }
                3 => {
                    self.cloud_busy("Signing out…");
                    vec![Action::CloudAccount(C::SignOut)]
                }
                4 => {
                    self.cloud_confirm_delete();
                    Vec::new()
                }
                _ => {
                    self.dialog = None;
                    Vec::new()
                }
            };
        }
        if let Some(about) = d.about {
            self.dialog = None;
            return match (about, button) {
                (AboutDialog::Update, 0) => {
                    self.update = crate::update::Status::Downloading(0, 0);
                    vec![Action::Update(UpdateAction::Install)]
                }
                (AboutDialog::Update, 1) => vec![Action::Update(UpdateAction::OpenPage)],
                (AboutDialog::Crash, 0) if ANDROID && !self.crash_text.is_empty() => {
                    self.dialog = Some(Dialog {
                        about: Some(AboutDialog::CrashSent),
                        title: "Sending crash report".into(),
                        body: "Sending it to the Nitebox server...".into(),
                        buttons: vec!["Close".into()],
                        ..Default::default()
                    });
                    vec![Action::Crash(CrashAction::Send)]
                }
                (AboutDialog::Crash | AboutDialog::CrashSent, _) if ANDROID => {
                    vec![Action::Crash(CrashAction::Dismiss)]
                }
                (AboutDialog::Crash, 0) => vec![
                    Action::Crash(CrashAction::Report),
                    Action::Crash(CrashAction::Dismiss),
                ],
                (AboutDialog::Crash, 1) => vec![
                    Action::Crash(CrashAction::OpenFolder),
                    Action::Crash(CrashAction::Dismiss),
                ],
                (AboutDialog::Crash, _) => vec![Action::Crash(CrashAction::Dismiss)],
                _ => Vec::new(),
            };
        }
        if let Some(pd) = d.profile.clone() {
            return self.press_profile(pd, button);
        }
        if let Some(LocalDialog::Folder(path)) = d.local.clone() {
            self.dialog = None;
            return match button {
                0 => vec![Action::Local(LocalAction::RemoveFolder(path))],
                _ => Vec::new(),
            };
        }
        let Some(AddonDialog::Manage(id)) = d.addon.clone() else {
            self.dialog = None;
            return Vec::new();
        };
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
        vec![Action::Addon(a)]
    }

    /// The API key (or pairing code) typed in the dialog.
    pub fn submit_key(&mut self, key: &str) -> Vec<Action> {
        let Some(d) = self.dialog.as_mut() else {
            return Vec::new();
        };
        if let Some(step) = d.cloud {
            use crate::cloud::Request as C;
            let text = key.trim().to_owned();
            if d.busy || text.is_empty() {
                return Vec::new();
            }
            let password = key.to_owned();
            let short = password.chars().count() < mp_cloud::PasswordKeys::MIN_LEN;
            let digits: String = text
                .chars()
                .filter(|c| !c.is_whitespace() && *c != '-')
                .collect();
            let req = match step {
                CloudStep::Email
                    if digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit()) =>
                {
                    d.body = "Signing in…".into();
                    C::LinkCode(digits)
                }
                CloudStep::Email => {
                    if !text.contains('@') {
                        d.error = true;
                        d.body = "That email address doesn't look right".into();
                        return Vec::new();
                    }
                    self.cloud_email = text;
                    self.cloud_password_dialog(String::new());
                    return Vec::new();
                }
                CloudStep::Password => {
                    self.cloud_password = password.clone();
                    C::SignIn {
                        email: self.cloud_email.clone(),
                        password: crate::cloud::Secret(password),
                    }
                }
                CloudStep::ConfirmPassword => {
                    if password != self.cloud_password {
                        d.error = true;
                        d.body = "The passwords don't match. Type it again".into();
                        return Vec::new();
                    }
                    if short {
                        self.cloud_password.clear();
                        self.cloud_password_dialog(
                            "Use at least 8 characters. Type a new password".into(),
                        );
                        return Vec::new();
                    }
                    C::Register {
                        email: self.cloud_email.clone(),
                        password: crate::cloud::Secret(password),
                    }
                }
                CloudStep::Recovery => C::Recovery(text),
                CloudStep::ServerAddress => {
                    let Some(url) = mp_cloud::normalize_server(&text) else {
                        return Vec::new();
                    };
                    self.cloud_server = url;
                    self.cloud_server_code_dialog(String::new());
                    return Vec::new();
                }
                CloudStep::ServerCode => {
                    d.body = format!("Checking {}…", self.cloud_server);
                    C::SetServer {
                        address: self.cloud_server.clone(),
                        code: crate::cloud::Secret(text),
                    }
                }
                CloudStep::ResetCode => {
                    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
                        d.error = true;
                        d.body = "The code is the 6 digits from the email".into();
                        return Vec::new();
                    }
                    self.cloud_reset_code = digits;
                    self.cloud_reset_password_dialog(String::new());
                    return Vec::new();
                }
                CloudStep::ResetPassword => {
                    if short {
                        d.error = true;
                        d.body = "Use at least 8 characters".into();
                        return Vec::new();
                    }
                    self.cloud_password = password;
                    self.dialog = Some(Dialog {
                        cloud: Some(CloudStep::ResetConfirm),
                        title: "Choose a new password".into(),
                        body: "Type the new password again.".into(),
                        key_entry: true,
                        ..Default::default()
                    });
                    return Vec::new();
                }
                CloudStep::ResetConfirm => {
                    if password != self.cloud_password {
                        self.cloud_password.clear();
                        self.cloud_reset_password_dialog(
                            "The passwords don't match. Type a new password".into(),
                        );
                        return Vec::new();
                    }
                    d.body = "Setting your new password…".into();
                    C::ResetFinish {
                        email: self.cloud_email.clone(),
                        code: self.cloud_reset_code.clone(),
                        password: crate::cloud::Secret(password),
                    }
                }
                CloudStep::ShowRecovery
                | CloudStep::Welcome
                | CloudStep::Manage
                | CloudStep::LinkTv
                | CloudStep::ConfirmFresh
                | CloudStep::ConfirmDelete => {
                    return Vec::new();
                }
            };
            d.busy = true;
            d.error = false;
            d.buttons.clear();
            return vec![Action::CloudAccount(req)];
        }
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
            if self.trakt_setup && key.trim().is_empty() {
                d.error = true;
                return Vec::new();
            }
            self.dialog = None;
            return vec![Action::SaveKey(k, key.trim().to_owned())];
        }
        match d.profile.clone() {
            Some(ProfileDialog::Add { kids }) => {
                if key.trim().is_empty() {
                    return Vec::new();
                }
                self.dialog = None;
                if self.settings.profiles.add(key, kids).is_none() {
                    return Vec::new();
                }
                self.settings.sanitize();
                return vec![Action::Save { engine: false }];
            }
            Some(ProfileDialog::Rename(id)) => {
                if key.trim().is_empty() {
                    return Vec::new();
                }
                self.dialog = None;
                if let Some(p) = self.settings.profiles.list.iter_mut().find(|p| p.id == id) {
                    p.name = key.to_owned();
                }
                self.settings.sanitize();
                return vec![Action::Save { engine: false }];
            }
            _ => {}
        }
        if d.local == Some(LocalDialog::Add) {
            if key.trim().is_empty() {
                return Vec::new();
            }
            return vec![Action::Local(LocalAction::AddFolder(key.trim().to_owned()))];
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
        let Some(t) = d.target.filter(|_| d.key_entry && !d.busy) else {
            return Vec::new();
        };
        d.busy = true;
        d.error = false;
        d.body = "Checking the key…".into();
        vec![Action::Account(AccountAction::ApiKey(t, key.to_owned()))]
    }

    /// Offer the update found (Settings > About, or the notice on start).
    pub fn show_update_dialog(&mut self) {
        let crate::update::Status::Available(r) = &self.update else {
            return;
        };
        let mut notes: String = r.notes.trim().chars().take(600).collect();
        if notes.len() < r.notes.trim().len() {
            notes.push('…');
        }
        if notes.is_empty() {
            notes = "A new version is ready to install.".into();
        }
        self.dialog = Some(Dialog {
            about: Some(AboutDialog::Update),
            title: format!("Nitebox {} is available", r.version),
            body: format!(
                "{notes}\n\nUpdating downloads the installer and runs it. Nitebox closes and opens again; your library, settings and sign-ins are kept."
            ),
            buttons: vec!["Update now".into(), "Release notes".into(), "Later".into()],
            ..Default::default()
        });
    }

    /// Android: the answer to Send (a code to read the report back).
    pub fn crash_sent(&mut self, result: Result<String, String>) {
        if !matches!(&self.dialog, Some(d) if d.about == Some(AboutDialog::CrashSent)) {
            return;
        }
        let (title, body) = match result {
            Ok(code) => (
                "Crash report sent".to_string(),
                format!("Pass on this code so the report can be read:\n\n{code}"),
            ),
            Err(e) => (
                "Couldn't send it".to_string(),
                format!("Sending failed: {e}"),
            ),
        };
        self.dialog = Some(Dialog {
            about: Some(AboutDialog::CrashSent),
            title,
            body,
            buttons: vec!["Done".into()],
            ..Default::default()
        });
    }

    /// Offer to report new crash reports.
    pub fn show_crash_dialog(&mut self) {
        if ANDROID {
            // No browser or file manager on a TV: show the newest report
            // itself, and offer to send it for a short code.
            let (body, buttons) = if self.crash_text.is_empty() {
                ("No crash reports.".to_string(), vec!["Close".into()])
            } else {
                (
                    format!(
                        "Send uploads this report to the Nitebox server and shows a short code you can pass on. Nothing is sent otherwise.\n\n{}",
                        self.crash_text
                    ),
                    vec!["Send".into(), "Close".into()],
                )
            };
            self.dialog = Some(Dialog {
                about: Some(AboutDialog::Crash),
                title: "Crash report".into(),
                body,
                buttons,
                ..Default::default()
            });
            return;
        }
        self.dialog = Some(Dialog {
            about: Some(AboutDialog::Crash),
            title: "Nitebox closed unexpectedly".into(),
            body: "A crash report was saved on this computer. Report on GitHub opens a prefilled issue in your browser that you can read and edit before sending. Nothing is sent otherwise.".into(),
            buttons: vec!["Report on GitHub".into(), "Open folder".into(), "Dismiss".into()],
            ..Default::default()
        });
    }

    fn activate(&mut self) -> Vec<Action> {
        if self.row() != RowId::Version {
            self.version_taps = 0;
        }
        match self.row() {
            RowId::SyncServer => {
                if self.account.is_guest() {
                    self.cloud_server_dialog(String::new());
                } else {
                    self.dialog = Some(Dialog {
                        title: "Sync server".into(),
                        body: format!(
                            "This device syncs with {}. To use another server, sign out of cloud sync first (everything stays on this device).",
                            self.account
                                .server
                                .as_deref()
                                .unwrap_or("the Nitebox server")
                        ),
                        ..Default::default()
                    });
                }
                Vec::new()
            }
            RowId::NiteboxAccount => {
                if self.account.is_guest() {
                    self.cloud_email_dialog(String::new());
                } else {
                    self.cloud_manage_dialog();
                }
                Vec::new()
            }
            RowId::Privacy => {
                if ANDROID {
                    return Vec::new();
                }
                vec![Action::OpenUrl(crate::cloud::PRIVACY_URL.into())]
            }
            RowId::Version => {
                if crate::experimental::forced() {
                    return Vec::new();
                }
                self.version_taps += 1;
                if self.version_taps >= crate::experimental::TAPS {
                    self.version_taps = 0;
                    crate::experimental::toggle();
                }
                Vec::new()
            }
            RowId::CheckUpdates => {
                use crate::update::Status as U;
                match &self.update {
                    U::Available(_) => {
                        self.show_update_dialog();
                        Vec::new()
                    }
                    U::Checking | U::Downloading(..) | U::Installing => Vec::new(),
                    _ => {
                        self.update = U::Checking;
                        vec![Action::Update(UpdateAction::Check)]
                    }
                }
            }
            RowId::CrashReports => {
                if self.crash_new > 0 || (ANDROID && self.crash_count > 0) {
                    self.show_crash_dialog();
                    Vec::new()
                } else {
                    vec![Action::Crash(CrashAction::OpenFolder)]
                }
            }
            RowId::Debrid(d) => self.account_action(Target::Debrid(d)),
            RowId::Trakt => {
                if !self.trakt_available && !self.signed_in.contains_key(&Target::Trakt) {
                    self.trakt_setup = true;
                    self.trakt_key_dialog();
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
            RowId::Profile(i) => {
                self.profile_dialog(i);
                Vec::new()
            }
            RowId::AddProfile | RowId::AddKidsProfile => {
                let kids = self.row() == RowId::AddKidsProfile;
                self.dialog = Some(Dialog {
                    profile: Some(ProfileDialog::Add { kids }),
                    title: if kids {
                        "Add a kids profile"
                    } else {
                        "Add a profile"
                    }
                    .into(),
                    body: "Type a name.".into(),
                    key_entry: true,
                    plain_entry: true,
                    ..Default::default()
                });
                Vec::new()
            }
            RowId::LocalAdd => {
                self.dialog = Some(local_add_dialog(String::new(), false));
                Vec::new()
            }
            RowId::LocalScan => {
                if crate::local::scanning() {
                    return Vec::new();
                }
                self.local_status = "Scanning…".into();
                vec![Action::Local(LocalAction::Scan)]
            }
            RowId::LocalFolder(i) => {
                let Some(f) = self.local_folders.get(i).cloned() else {
                    return Vec::new();
                };
                self.dialog = Some(Dialog {
                    local: Some(LocalDialog::Folder(f.clone())),
                    title: f,
                    body:
                        "Its videos leave your library (the files themselves stay where they are)."
                            .into(),
                    buttons: vec!["Remove from library".into(), "Close".into()],
                    ..Default::default()
                });
                Vec::new()
            }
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
            RowId::CloudSignins => {
                self.account.sync_signins = !self.account.sync_signins;
                return vec![Action::CloudAccount(crate::cloud::Request::ShareSignins(
                    self.account.sync_signins,
                ))];
            }
            RowId::NiteboxAccount
            | RowId::SyncServer
            | RowId::AddAddon
            | RowId::LocalAdd
            | RowId::LocalScan
            | RowId::LocalFolder(_)
            | RowId::Profile(_)
            | RowId::AddProfile
            | RowId::AddKidsProfile
            | RowId::PlayLink
            | RowId::MyFiles
            | RowId::CloudItem(_)
            | RowId::CloudFile(_)
            | RowId::CloudStatus
            | RowId::Key(_)
            | RowId::Version
            | RowId::DataFolder
            | RowId::Credits
            | RowId::Privacy
            | RowId::CheckUpdates
            | RowId::CrashReports => return Vec::new(),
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
            RowId::Countdown => {
                let i = nearest(
                    COUNTDOWNS.iter().copied(),
                    s.playback.autoplay_countdown_secs,
                );
                s.playback.autoplay_countdown_secs = COUNTDOWNS[wrap(i, dir, COUNTDOWNS.len())];
            }
            RowId::PauseMinimized => s.playback.pause_on_minimize = !s.playback.pause_on_minimize,
            RowId::BackgroundAudio => s.playback.background_audio = !s.playback.background_audio,
            RowId::AndroidPlayer => {
                s.playback.android_player = step(ANDROID_PLAYERS, &s.playback.android_player, dir)
            }
            RowId::ThemePreset => {
                let a = &mut s.profiles.current_mut().appearance;
                a.theme = step(THEMES, &a.theme, dir);
            }
            RowId::AccentColor => {
                let a = &mut s.profiles.current_mut().appearance;
                a.accent = step(ACCENTS, &a.accent, dir);
            }
            RowId::CardSize => {
                let a = &mut s.profiles.current_mut().appearance;
                // Clamp at the ends like the subtitle size.
                let i = CARD_SIZES
                    .iter()
                    .position(|x| x.0 == a.card_size)
                    .unwrap_or(1);
                let j = (i as i32 + dir).clamp(0, CARD_SIZES.len() as i32 - 1) as usize;
                a.card_size = CARD_SIZES[j].0;
            }
            RowId::Corners => {
                let a = &mut s.profiles.current_mut().appearance;
                let i = CORNERS.iter().position(|x| x.0 == a.corners).unwrap_or(1);
                let j = (i as i32 + dir).clamp(0, CORNERS.len() as i32 - 1) as usize;
                a.corners = CORNERS[j].0;
            }
            RowId::ReduceMotion => {
                let a = &mut s.profiles.current_mut().appearance;
                a.reduce_motion = !a.reduce_motion;
            }
            RowId::NightMode => s.playback.night_mode = !s.playback.night_mode,
            RowId::DialogueBoost => s.playback.dialogue_boost = !s.playback.dialogue_boost,
            RowId::EpisodeReminders => {
                s.playback.new_episode_reminders = !s.playback.new_episode_reminders
            }
            RowId::Discord => s.integrations.discord_presence = !s.integrations.discord_presence,
            RowId::UpdateOnStart => s.updates.check_on_start = !s.updates.check_on_start,
            RowId::SendCrashReports => {
                let u = &mut s.updates;
                u.send_crash_reports = !u.send_crash_reports;
                if u.send_crash_reports {
                    // Only crashes from now on; older reports stay local.
                    u.send_crash_reports_since = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs());
                }
            }
            RowId::AudioLanguage => {
                let langs = &mut s.languages.audio;
                let cur = langs.first().cloned().unwrap_or_else(|| "en".into());
                let i = LANGUAGES.iter().position(|l| l.0 == cur).unwrap_or(0);
                let next = LANGUAGES[wrap(i, dir, LANGUAGES.len())].0.to_owned();
                let second = langs.get(1).cloned().filter(|l| *l != next);
                *langs = std::iter::once(next).chain(second).collect();
            }
            RowId::AudioLanguage2 => {
                let langs = &mut s.languages.audio;
                let first = langs.first().cloned().unwrap_or_else(|| "en".into());
                // None, then every language but the first choice.
                let options: Vec<Option<&str>> = std::iter::once(None)
                    .chain(LANGUAGES.iter().filter(|l| l.0 != first).map(|l| Some(l.0)))
                    .collect();
                let cur = langs.get(1).map(String::as_str);
                let i = options.iter().position(|o| *o == cur).unwrap_or(0);
                let next = options[wrap(i, dir, options.len())];
                *langs = std::iter::once(first)
                    .chain(next.map(str::to_owned))
                    .collect();
            }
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
                let pct = sub_size_pct(s.subtitles.style.font_size);
                let i = SUB_SIZE_PCTS.iter().position(|p| *p == pct).unwrap_or(6);
                // Clamp at the ends (wrapping from 200% to 40% is a jolt).
                let j = (i as i32 + dir).clamp(0, SUB_SIZE_PCTS.len() as i32 - 1) as usize;
                s.subtitles.style.font_size = sub_font_size(SUB_SIZE_PCTS[j]);
            }
            RowId::SubStyle => {
                let (_, border, color) = SUB_BACKS[wrap(sub_back(s), dir, SUB_BACKS.len())];
                s.subtitles.style.border = border;
                s.subtitles.style.border_color = color.to_owned();
            }
            RowId::SubPosition => {
                let i = nearest(SUB_MARGINS.iter().map(|x| x.0), s.subtitles.style.margin_y);
                s.subtitles.style.margin_y = SUB_MARGINS[wrap(i, dir, SUB_MARGINS.len())].0;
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

    /// A folder couldn't be added: say why, keep the dialog open.
    pub fn local_failed(&mut self, message: String) {
        if self
            .dialog
            .as_ref()
            .is_some_and(|d| d.local == Some(LocalDialog::Add))
        {
            self.dialog = Some(local_add_dialog(message, true));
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

    fn cloud_email_dialog(&mut self, error: String) {
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::Email),
            title: "Sign in to cloud sync".into(),
            body: if error.is_empty() {
                "Free and optional. Enter your email to sign in or create an account (it isn't checked, only used if you forget your password), or the 6-digit code from Sign in a TV on a device that's signed in. Your library and progress are end-to-end encrypted.".into()
            } else {
                error.clone()
            },
            error: !error.is_empty(),
            key_entry: true,
            plain_entry: true,
            ..Default::default()
        });
    }

    /// Ask for a self-hosted sync server's address.
    fn cloud_server_dialog(&mut self, error: String) {
        let welcome = self.cloud_welcome;
        let body = if !error.is_empty() {
            error.clone()
        } else if welcome {
            "Add the port if it needs one. How to set one up: nitebox.app/self-host".into()
        } else {
            format!(
                "Type your Nitebox sync server's address, with its port if it needs one, like https://sync.example.com or http://192.168.1.20:8080. Setup guide: nitebox.app/self-host. Now using: {}. Accounts are per server, so you'll sign in again on the new one.",
                self.account
                    .server
                    .as_deref()
                    .unwrap_or("the Nitebox server")
            )
        };
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::ServerAddress),
            welcome,
            title: if welcome {
                "Your server's address"
            } else {
                "Sync server"
            }
            .into(),
            body,
            error: !error.is_empty(),
            key_entry: true,
            plain_entry: true,
            buttons: if welcome {
                vec!["Back".into()]
            } else {
                cloud_buttons(CloudStep::ServerAddress)
            },
            ..Default::default()
        });
    }

    /// Ask for the server's access code.
    fn cloud_server_code_dialog(&mut self, error: String) {
        let welcome = self.cloud_welcome;
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::ServerCode),
            welcome,
            title: "Access code".into(),
            body: if error.is_empty() {
                format!(
                    "The code set on {} (NITEBOX_ACCESS_CODE). If it has none, skip this.",
                    self.cloud_server
                )
            } else {
                error.clone()
            },
            error: !error.is_empty(),
            key_entry: true,
            buttons: if welcome {
                vec!["No code".into(), "Back".into()]
            } else {
                cloud_buttons(CloudStep::ServerCode)
            },
            ..Default::default()
        });
    }

    /// First launch: choose the server (once; Settings > Accounts > Sync
    /// server changes it later).
    pub fn welcome_dialog(&mut self) {
        self.cloud_welcome = true;
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::Welcome),
            welcome: true,
            title: "Where should Nitebox sync?".into(),
            body: "An account keeps your library, progress and add-ons the same on all your devices, end-to-end encrypted. You choose this once. Change it any time in Settings > Accounts.".into(),
            buttons: cloud_buttons(CloudStep::Welcome),
            notes: vec![
                "Free and ready to go. Nothing to set up.".into(),
                "A server you host yourself, with its address and access code.".into(),
                "No account. Everything stays on this device.".into(),
            ],
            ..Default::default()
        });
    }

    /// The sync server changed.
    pub fn cloud_server_set(
        &mut self,
        account: mp_core::settings::account::Account,
        message: String,
    ) {
        self.account = account;
        self.cloud_server.clear();
        if std::mem::take(&mut self.cloud_welcome) {
            // Set up: go on to sign in (Cancel stays in Guest mode).
            self.cloud_email_dialog(String::new());
            return;
        }
        self.dialog = Some(Dialog {
            title: "Sync server".into(),
            body: message,
            ..Default::default()
        });
    }

    fn cloud_busy(&mut self, body: &str) {
        if let Some(d) = self.dialog.as_mut() {
            d.busy = true;
            d.error = false;
            d.buttons.clear();
            d.body = body.into();
        }
    }

    fn cloud_password_dialog(&mut self, error: String) {
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::Password),
            title: "Password".into(),
            body: if error.is_empty() {
                format!(
                    "Enter the password for {}, or choose one if this is a new account.",
                    self.cloud_email
                )
            } else {
                error.clone()
            },
            error: !error.is_empty(),
            key_entry: true,
            buttons: cloud_buttons(CloudStep::Password),
            ..Default::default()
        });
    }

    /// Forgot password: ask for the emailed code.
    fn cloud_reset_code_dialog(&mut self, error: String) {
        self.cloud_reset_code.clear();
        self.cloud_password.clear();
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::ResetCode),
            title: "Reset your password".into(),
            body: if error.is_empty() {
                format!(
                    "If {} has an account, we've emailed it a 6-digit code (from no-reply@nitebox.app; check spam too). Type it here. It expires in 10 minutes.",
                    self.cloud_email
                )
            } else {
                error.clone()
            },
            error: !error.is_empty(),
            key_entry: true,
            plain_entry: true,
            buttons: cloud_buttons(CloudStep::ResetCode),
            ..Default::default()
        });
    }

    fn cloud_reset_password_dialog(&mut self, error: String) {
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::ResetPassword),
            title: "Choose a new password".into(),
            body: if error.is_empty() {
                "At least 8 characters. Your synced data is end-to-end encrypted with your password, so after the reset you'll need your recovery key to get it back. Without it you can start fresh from this device.".into()
            } else {
                error.clone()
            },
            error: !error.is_empty(),
            key_entry: true,
            ..Default::default()
        });
    }

    /// The reset code was emailed.
    pub fn cloud_reset_code_sent(&mut self) {
        self.cloud_reset_code_dialog(String::new());
    }

    /// The reset code was wrong or expired.
    pub fn cloud_reset_bad_code(&mut self, message: String) {
        self.cloud_reset_code_dialog(message);
    }

    /// Signed in: Sync now, Sign in a TV, New recovery key, Sign out,
    /// Delete my account, Close.
    fn cloud_manage_dialog(&mut self) {
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::Manage),
            title: "Cloud sync".into(),
            body: format!(
                "Signed in as {}. Your library and progress sync, end-to-end encrypted. Signing out keeps everything on this device.",
                self.account.email.as_deref().unwrap_or("your account")
            ),
            buttons: vec![
                "Sync now".into(),
                "Sign in a TV".into(),
                "New recovery key".into(),
                "Sign out".into(),
                "Delete my account".into(),
                "Close".into(),
            ],
            ..Default::default()
        });
    }

    /// Explain what deleting the account does before doing it.
    fn cloud_confirm_delete(&mut self) {
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::ConfirmDelete),
            title: "Delete your account?".into(),
            body: format!(
                "This permanently deletes {} and everything synced to it from the Nitebox server: your devices list and your encrypted library, progress, settings and add-ons. It can't be undone. Every device gets signed out. Everything already on this device stays here, in Guest mode.",
                self.account.email.as_deref().unwrap_or("your account")
            ),
            buttons: cloud_buttons(CloudStep::ConfirmDelete),
            ..Default::default()
        });
    }

    /// The account is gone from the server; this device is in Guest mode.
    pub fn cloud_account_deleted(&mut self, account: mp_core::settings::account::Account) {
        self.account = account;
        self.dialog = Some(Dialog {
            title: "Account deleted".into(),
            body: "Your account and synced data were deleted from the server. You're in Guest mode, and everything on this device is still here.".into(),
            ..Default::default()
        });
    }

    /// No recovery key: explain what starting fresh does.
    fn cloud_confirm_fresh(&mut self) {
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::ConfirmFresh),
            title: "Start fresh?".into(),
            body: "Without the recovery key, nobody can decrypt your synced data, including us. Starting fresh erases it from the server and uploads this device's library, progress, settings and add-ons instead. Anything that was only on other devices stays on those devices until they sign in again. You'll get a new recovery key.".into(),
            buttons: cloud_buttons(CloudStep::ConfirmFresh),
            ..Default::default()
        });
    }

    /// Started fresh: show the new recovery key once.
    pub fn cloud_started_fresh(
        &mut self,
        key: String,
        account: mp_core::settings::account::Account,
    ) {
        self.account = account;
        self.cloud_password.clear();
        self.cloud_reset_code.clear();
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::ShowRecovery),
            title: "Save your new recovery key".into(),
            body: "You're signed in and this device's data is syncing again. Copy this key into a password manager or write it down. You need it if you ever reset your password again.".into(),
            code: key,
            ..Default::default()
        });
    }

    /// No account with that email yet: type the password again to create it.
    pub fn cloud_need_register(&mut self) {
        if self.cloud_password.chars().count() < mp_cloud::PasswordKeys::MIN_LEN {
            self.cloud_password.clear();
            return self.cloud_password_dialog(format!(
                "No account for {} yet. To create one, choose a password of at least 8 characters.",
                self.cloud_email
            ));
        }
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::ConfirmPassword),
            title: "Create your account".into(),
            body: format!(
                "No account for {} yet. Type the password again to create one.",
                self.cloud_email
            ),
            key_entry: true,
            ..Default::default()
        });
    }

    pub fn cloud_need_recovery(&mut self) {
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::Recovery),
            title: "Enter your recovery key".into(),
            body: "Your password was reset, so it can't unlock your synced data. Type the recovery key you saved when you created the account. Lost it? Choose \"I don't have it\" to start fresh from this device.".into(),
            key_entry: true,
            plain_entry: true,
            buttons: cloud_buttons(CloudStep::Recovery),
            ..Default::default()
        });
    }

    pub fn cloud_show_recovery(
        &mut self,
        key: String,
        created: bool,
        account: mp_core::settings::account::Account,
    ) {
        self.account = account;
        let first = if created {
            "Account created. "
        } else {
            "This replaces your old recovery key, which no longer works. "
        };
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::ShowRecovery),
            title: "Save your recovery key".into(),
            body: format!(
                "{first}Copy it into a password manager or write it down. If you ever reset your password, you need it to get your synced data back. Nobody, including us, can recover it without the key."
            ),
            code: key,
            ..Default::default()
        });
    }

    pub fn cloud_signed_in(&mut self, account: mp_core::settings::account::Account) {
        self.account = account;
        self.cloud_password.clear();
        self.dialog = Some(Dialog {
            title: "Cloud sync is on".into(),
            body: "Your library and progress now sync with your other devices.".into(),
            ..Default::default()
        });
    }

    pub fn cloud_signed_out(&mut self, account: mp_core::settings::account::Account) {
        self.account = account;
        if self.dialog.as_ref().is_some_and(|d| d.cloud.is_some()) {
            self.dialog = Some(Dialog {
                title: "Signed out".into(),
                body: "You're in Guest mode. Everything stays on this device.".into(),
                ..Default::default()
            });
        }
    }

    /// The code for a TV to type.
    pub fn cloud_link_code(&mut self, code: String) {
        self.dialog = Some(Dialog {
            cloud: Some(CloudStep::LinkTv),
            title: "Sign in a TV".into(),
            body: "On the TV, open Settings > Accounts > Sign in and type this code. It works once, for 5 minutes. Keep this open until the TV is signed in.".into(),
            code,
            busy: true,
            ..Default::default()
        });
    }

    pub fn cloud_link_done(&mut self, name: String) {
        self.dialog = Some(Dialog {
            title: "TV signed in".into(),
            body: format!("{name} is signed in to your account and syncing."),
            ..Default::default()
        });
    }

    /// A manual sync finished.
    pub fn cloud_synced(&mut self, message: String) {
        if self
            .dialog
            .as_ref()
            .is_some_and(|d| d.cloud == Some(CloudStep::Manage))
        {
            self.dialog = Some(Dialog {
                title: "Synced".into(),
                body: message,
                ..Default::default()
            });
        }
    }

    pub fn cloud_failed(&mut self, message: String) {
        if self.cloud_welcome {
            match self.dialog.as_ref().and_then(|d| d.cloud) {
                Some(CloudStep::ServerAddress) => return self.cloud_server_dialog(message),
                Some(CloudStep::ServerCode) => return self.cloud_server_code_dialog(message),
                Some(CloudStep::Welcome) => {
                    self.welcome_dialog();
                    if let Some(d) = self.dialog.as_mut() {
                        d.body = message;
                        d.error = true;
                    }
                    return;
                }
                _ => {}
            }
        }
        match self.dialog.as_ref().and_then(|d| d.cloud) {
            Some(CloudStep::Email) => self.cloud_email_dialog(message),
            Some(
                step @ (CloudStep::Password
                | CloudStep::ConfirmPassword
                | CloudStep::Recovery
                | CloudStep::ResetCode
                | CloudStep::ResetPassword
                | CloudStep::ResetConfirm
                | CloudStep::ConfirmFresh
                | CloudStep::ConfirmDelete
                | CloudStep::Welcome
                | CloudStep::ServerAddress
                | CloudStep::ServerCode),
            ) => {
                let d = self.dialog.as_mut().expect("dialog");
                d.busy = false;
                d.error = true;
                d.body = message;
                d.buttons = cloud_buttons(step);
                d.button = 0;
            }
            Some(_) => {
                self.dialog = Some(Dialog {
                    title: "Cloud sync".into(),
                    body: message,
                    error: true,
                    ..Default::default()
                });
            }
            None => tracing::warn!("cloud: {message}"),
        }
    }

    // ---- account events -------------------------------------------------

    /// A service key was saved (or removed).
    /// Returns what to do next: signing in to Trakt once both halves of
    /// its app key are in.
    pub fn key_saved(&mut self, k: ApiKey, set: bool, error: Option<String>) -> Vec<Action> {
        if error.is_none() {
            if set {
                self.keys_set.insert(k);
            } else {
                self.keys_set.remove(&k);
            }
            if matches!(k, ApiKey::TraktId | ApiKey::TraktSecret) {
                self.trakt_available = self.keys_set.contains(&ApiKey::TraktId)
                    && self.keys_set.contains(&ApiKey::TraktSecret);
            }
            if k == ApiKey::DiscordApp {
                self.discord_available = set;
            }
        }
        if self.trakt_setup && error.is_none() && set {
            if !self.trakt_available {
                self.trakt_key_dialog();
                return Vec::new();
            }
            self.trakt_setup = false;
            if !self.signed_in.contains_key(&Target::Trakt) {
                return self.account_action(Target::Trakt);
            }
        }
        self.trakt_setup = false;
        let (title, body) = match error {
            Some(e) => ("Couldn't save the key".to_owned(), e),
            None if set => (
                format!("{} key saved", k.name()),
                "It's used from now on.".to_owned(),
            ),
            None => (
                format!("{} key removed", k.name()),
                "It's no longer used.".to_owned(),
            ),
        };
        self.dialog = Some(Dialog {
            title,
            body,
            ..Default::default()
        });
        Vec::new()
    }

    /// Ask for the next missing half of the Trakt app key.
    fn trakt_key_dialog(&mut self) {
        let (k, body) = if !self.keys_set.contains(&ApiKey::TraktId) {
            (
                ApiKey::TraktId,
                "Trakt sign-in needs a Trakt app (free, once). At the address below create an app named Nitebox, with urn:ietf:wg:oauth:2.0:oob as its redirect URI, then paste its Client ID here.",
            )
        } else {
            (
                ApiKey::TraktSecret,
                "Now paste the app's Client Secret, from the same page.",
            )
        };
        self.dialog = Some(Dialog {
            api_key: Some(k),
            title: "Set up Trakt".into(),
            body: body.into(),
            url: k.url().into(),
            key_entry: true,
            plain_entry: true,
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

/// The "Add a folder" dialog, with `message` (an error) in place of the
/// help text when given.
impl SettingsPage {
    /// One profile's options.
    fn profile_dialog(&mut self, i: usize) {
        use mp_core::settings::settings::MAIN_PROFILE;
        let ps = &self.settings.profiles;
        let Some(p) = ps.list.get(i).cloned() else {
            return;
        };
        let active = ps.current().id == p.id;
        let mut buttons = Vec::new();
        if !active {
            buttons.push(ProfileButton::Switch);
        }
        buttons.push(ProfileButton::Rename);
        if p.id != MAIN_PROFILE {
            buttons.push(ProfileButton::ToggleKids);
            buttons.push(ProfileButton::Delete);
        }
        buttons.push(ProfileButton::Close);
        let labels = buttons
            .iter()
            .map(|b| match b {
                ProfileButton::Switch => "Switch to it".to_owned(),
                ProfileButton::Rename => "Rename".into(),
                ProfileButton::ToggleKids if p.kids => "Make it a normal profile".into(),
                ProfileButton::ToggleKids => "Make it a kids profile".into(),
                ProfileButton::Delete => "Delete".into(),
                ProfileButton::Close => "Close".into(),
            })
            .collect();
        let mut body = "Its own watchlist, progress and Continue watching.".to_owned();
        if p.kids {
            body.push_str(" Home, Discover and search show family titles only.");
        }
        if p.id == MAIN_PROFILE {
            body.push_str(" Trakt syncs with this profile.");
        }
        self.dialog = Some(Dialog {
            profile: Some(ProfileDialog::Manage(p.id.clone(), buttons)),
            title: p.name,
            body,
            buttons: labels,
            ..Default::default()
        });
    }

    fn press_profile(&mut self, d: ProfileDialog, button: usize) -> Vec<Action> {
        self.dialog = None;
        match d {
            ProfileDialog::Manage(id, buttons) => match buttons.get(button) {
                Some(ProfileButton::Switch) => {
                    self.settings.use_profile(&id);
                    vec![
                        Action::Save { engine: false },
                        Action::Profile(ProfileAction::Switch(id)),
                    ]
                }
                Some(ProfileButton::Rename) => {
                    let name = self
                        .settings
                        .profiles
                        .list
                        .iter()
                        .find(|p| p.id == id)
                        .map(|p| p.name.clone())
                        .unwrap_or_default();
                    self.dialog = Some(Dialog {
                        profile: Some(ProfileDialog::Rename(id)),
                        title: format!("Rename {name}"),
                        body: "Type a new name.".into(),
                        key_entry: true,
                        plain_entry: true,
                        ..Default::default()
                    });
                    Vec::new()
                }
                Some(ProfileButton::ToggleKids) => {
                    let ps = &mut self.settings.profiles;
                    let active = ps.current().id == id;
                    if let Some(p) = ps.list.iter_mut().find(|p| p.id == id) {
                        p.kids = !p.kids;
                    }
                    let mut out = vec![Action::Save { engine: false }];
                    if active {
                        out.push(Action::Profile(ProfileAction::Refresh));
                    }
                    out
                }
                Some(ProfileButton::Delete) => {
                    let name = self
                        .settings
                        .profiles
                        .list
                        .iter()
                        .find(|p| p.id == id)
                        .map(|p| p.name.clone())
                        .unwrap_or_default();
                    self.dialog = Some(Dialog {
                        profile: Some(ProfileDialog::ConfirmDelete(id)),
                        title: format!("Delete {name}?"),
                        body: "Its watchlist, progress and history are deleted on this device."
                            .into(),
                        buttons: vec!["Delete".into(), "Cancel".into()],
                        ..Default::default()
                    });
                    Vec::new()
                }
                _ => Vec::new(),
            },
            ProfileDialog::ConfirmDelete(id) if button == 0 => {
                if !self.settings.remove_profile(&id) {
                    return Vec::new();
                }
                self.focus = self.focus.min(self.rows().len().saturating_sub(1));
                vec![
                    Action::Save { engine: false },
                    Action::Profile(ProfileAction::Delete(id)),
                ]
            }
            _ => Vec::new(),
        }
    }
}

fn local_add_dialog(message: String, error: bool) -> Dialog {
    Dialog {
        local: Some(LocalDialog::Add),
        title: "Add a folder".into(),
        body: if message.is_empty() {
            "Type or paste the folder's path, like D:\\Movies or \\\\nas\\Videos for a network share. Nitebox finds the videos inside (subfolders too) and looks up their titles.".into()
        } else {
            message
        },
        key_entry: true,
        plain_entry: true,
        error,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> SettingsPage {
        SettingsPage::new(Settings::default(), HashMap::new())
    }

    fn row(p: &mut SettingsPage, id: RowId) {
        for (i, &sec) in Section::ALL.iter().enumerate() {
            if let Some(pos) = p.section_rows(sec).iter().position(|r| r.0 == id) {
                p.select_section(i);
                p.sidebar = false;
                p.focus = pos;
                return;
            }
        }
        panic!("no row {id:?}");
    }

    #[test]
    fn profiles_add_switch_and_delete() {
        let mut p = page();
        row(&mut p, RowId::AddKidsProfile);
        p.command(Command::Activate);
        assert_eq!(p.submit_key("Sam"), vec![Action::Save { engine: false }]);
        assert_eq!(p.settings.profiles.list.len(), 2);
        assert!(p.settings.profiles.list[1].kids);
        let id = p.settings.profiles.list[1].id.clone();

        row(&mut p, RowId::Profile(1));
        p.command(Command::Activate);
        // Switch to it, Rename, normal profile, Delete, Close.
        assert_eq!(p.dialog.as_ref().unwrap().buttons.len(), 5);
        let out = p.press(0);
        assert_eq!(
            out,
            vec![
                Action::Save { engine: false },
                Action::Profile(ProfileAction::Switch(id.clone()))
            ]
        );
        assert_eq!(p.settings.profiles.active, id);

        row(&mut p, RowId::Profile(1));
        p.command(Command::Activate);
        // In use: Rename, normal profile, Delete, Close.
        assert_eq!(p.press(2), Vec::new());
        assert_eq!(
            p.press(0),
            vec![
                Action::Save { engine: false },
                Action::Profile(ProfileAction::Delete(id))
            ]
        );
        assert_eq!(p.settings.profiles.list.len(), 1);
        assert_eq!(p.settings.profiles.active, "main");
    }

    #[test]
    fn sidebar_picks_sections() {
        let mut p = page();
        assert!(p.sidebar);
        assert_eq!(p.section, Section::Accounts);
        p.command(Command::Down);
        assert_eq!(p.section, Section::Profiles);
        p.command(Command::Down);
        assert_eq!(p.section, Section::Appearance);
        p.command(Command::Down);
        assert_eq!(p.section, Section::Addons);
        p.command(Command::Down);
        assert_eq!(p.section, Section::Library);
        p.command(Command::Down);
        assert_eq!(p.section, Section::Playback);
        assert_eq!(p.row(), RowId::Torrent);
        p.command(Command::Right);
        assert!(!p.sidebar);
        p.command(Command::Down);
        assert_eq!(p.row(), RowId::SkipIntro);
        // Left on a choice changes it; Left elsewhere goes back.
        p.command(Command::Left);
        assert!(!p.sidebar);
        p.command(Command::Up);
        p.command(Command::Left);
        assert!(p.sidebar);
        assert_eq!(p.section, Section::Playback);
        // Hovering an entry highlights it without switching.
        p.hover(8, 1);
        assert_eq!((p.sidebar_focus, p.section), (8, Section::Playback));
        p.click(8, 1);
        assert_eq!(p.section, Section::Keys);
        p.hover(0, 0);
        assert!(!p.sidebar);
        // Esc: back to the sidebar, then close.
        assert!(p.command(Command::Back).1.is_empty());
        assert!(p.sidebar);
        assert_eq!(p.command(Command::Back).1, vec![Action::Close]);
    }

    #[test]
    fn audio_languages() {
        let mut p = page();
        row(&mut p, RowId::AudioLanguage);
        assert_eq!(p.views()[p.focus].value, "English");
        p.command(Command::Down);
        assert_eq!(p.views()[p.focus].value, "None");
        p.command(Command::Right);
        assert_eq!(p.settings.languages.audio, vec!["en", "es"]);
        p.command(Command::Left);
        assert_eq!(p.settings.languages.audio, vec!["en"]);
        p.command(Command::Left);
        assert_eq!(p.settings.languages.audio, vec!["en", "fi"]);
        // The first choice can't also be the second.
        p.command(Command::Up);
        p.command(Command::Left);
        assert_eq!(p.settings.languages.audio, vec!["fi"]);
        assert_eq!(mpv_langs(&["fr".into(), "en".into()]), "fr,fra,fre,en,eng");
    }

    #[test]
    fn playback_extras() {
        let mut p = page();
        row(&mut p, RowId::Countdown);
        assert_eq!(p.views()[p.focus].value, "10 s");
        p.command(Command::Right);
        assert_eq!(p.settings.playback.autoplay_countdown_secs, 15);
        row(&mut p, RowId::PauseMinimized);
        assert!(p.settings.playback.pause_on_minimize);
        assert_eq!(
            p.command(Command::Activate).1,
            vec![Action::Save { engine: false }]
        );
        assert!(!p.settings.playback.pause_on_minimize);
        row(&mut p, RowId::Discord);
        assert!(!p.settings.integrations.discord_presence, "off by default");
        p.command(Command::Activate);
        assert!(p.settings.integrations.discord_presence);
    }

    #[test]
    fn trakt_without_app_key_walks_through_setup() {
        let mut p = page();
        p.trakt_available = false;
        row(&mut p, RowId::Trakt);
        assert!(p.command(Command::Activate).1.is_empty());
        let d = p.dialog.clone().unwrap();
        assert_eq!(d.api_key, Some(ApiKey::TraktId));
        assert!(d.url.contains("trakt.tv"));
        assert!(p.submit_key(" ").is_empty(), "empty isn't saved");
        assert_eq!(
            p.submit_key("id"),
            vec![Action::SaveKey(ApiKey::TraktId, "id".into())]
        );
        assert!(p.key_saved(ApiKey::TraktId, true, None).is_empty());
        assert_eq!(
            p.dialog.as_ref().unwrap().api_key,
            Some(ApiKey::TraktSecret)
        );
        p.submit_key("secret");
        assert_eq!(
            p.key_saved(ApiKey::TraktSecret, true, None),
            vec![Action::Account(AccountAction::Start(Target::Trakt))]
        );
        assert!(p.trakt_available);
        assert!(p.dialog.as_ref().unwrap().busy);
    }

    #[test]
    fn api_key_rows_save_and_remove() {
        let mut p = page();
        row(&mut p, RowId::Key(ApiKey::Tmdb));
        assert_eq!(p.rows()[p.focus].1, "Metadata");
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
        let a = p.change(1);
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
        assert_eq!(p.settings.subtitles.style.font_size, 53);
        assert_eq!(p.views()[p.focus].value, "115%");
        row(&mut p, RowId::SubLanguage);
        p.command(Command::Right);
        assert_eq!(p.settings.languages.subtitles, vec!["es", "en"]);
    }

    #[test]
    fn focus_moves_within_a_section() {
        let mut p = page();
        for _ in 0..40 {
            p.command(Command::Down);
        }
        assert_eq!(p.section, Section::About, "stops at the last section");
        row(&mut p, RowId::Torrent);
        p.command(Command::Up);
        assert_eq!(p.focus, 0);
        for _ in 0..40 {
            p.command(Command::Down);
        }
        assert_eq!(p.row(), RowId::PauseMinimized);
    }

    #[test]
    fn guest_mode_by_default() {
        let mut p = page();
        assert_eq!(p.rows()[0].0, RowId::NiteboxAccount);
        row(&mut p, RowId::NiteboxAccount);
        assert_eq!(p.views()[p.focus].label, "Guest mode");
        assert!(p.command(Command::Activate).1.is_empty());
        let d = p.dialog.clone().expect("sign-in dialog");
        assert_eq!(d.cloud, Some(CloudStep::Email));
    }

    #[test]
    fn forgot_password_flow() {
        use crate::cloud::Request as C;
        let mut p = page();
        row(&mut p, RowId::NiteboxAccount);
        p.command(Command::Activate);
        assert!(p.submit_key("me@example.com").is_empty());
        assert_eq!(p.dialog.as_ref().unwrap().cloud, Some(CloudStep::Password));
        assert_eq!(
            p.press(0),
            vec![Action::CloudAccount(C::ResetStart {
                email: "me@example.com".into()
            })]
        );
        p.cloud_reset_code_sent();
        assert_eq!(p.dialog.as_ref().unwrap().cloud, Some(CloudStep::ResetCode));
        assert!(p.submit_key("12345").is_empty());
        assert!(p.dialog.as_ref().unwrap().error);
        assert!(p.submit_key("123 456").is_empty());
        assert!(p.submit_key("short").is_empty());
        assert_eq!(
            p.dialog.as_ref().unwrap().cloud,
            Some(CloudStep::ResetPassword)
        );
        assert!(p.submit_key("new password").is_empty());
        assert_eq!(
            p.dialog.as_ref().unwrap().cloud,
            Some(CloudStep::ResetConfirm)
        );
        assert_eq!(
            p.submit_key("new password"),
            vec![Action::CloudAccount(C::ResetFinish {
                email: "me@example.com".into(),
                code: "123456".into(),
                password: crate::cloud::Secret("new password".into()),
            })]
        );
        p.cloud_need_recovery();
        assert!(p.press(0).is_empty());
        assert_eq!(
            p.dialog.as_ref().unwrap().cloud,
            Some(CloudStep::ConfirmFresh)
        );
        assert_eq!(p.press(0), vec![Action::CloudAccount(C::StartFresh)]);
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
        p.signed_in(rd, Some("alice".into()));
        assert_eq!(p.views()[p.focus].detail, "Signed in as alice");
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
