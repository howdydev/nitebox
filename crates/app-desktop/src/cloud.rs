//! The Nitebox cloud sync account, on its own thread.
//!
//! Only used once the user signs in (Settings > Accounts); Guest mode never
//! starts a request. Sign-in: email and password (a new email creates an
//! account after the password is typed again, and shows a recovery key to
//! save). The password unlocks the encryption key on other devices; the
//! recovery key is only needed after a password reset.
//! Forgot password: a 6-digit code is emailed, then a new password is set.
//! That signs out every device and the new password can't open the old
//! encryption key, so the recovery key unlocks the synced data; without
//! it the user can start fresh (the synced data is erased and this
//! device's library, settings and add-ons are uploaded again).
//! Then the library syncs at start, after playback, every few minutes and
//! on request.

use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use mp_cloud::sync::{
    KeySetup, new_recovery_key, profile_blob, save_password_key, setup_keys, start_fresh,
    sync_library_blob, unlock,
};
use mp_cloud::{AccountKey, Client, PasswordKeys};
use mp_core::settings::account::AccountMode;
use tokio::sync::mpsc;

use mp_cloud::{Blob, DeviceKey, LinkStatus, Put};
use mp_pairing::merge::{self, Base, SyncData};
use mp_pairing::{AppSource, Section, Side, SyncSource};

use crate::services::Services;

const TOKEN_KEY: &str = "nitebox-cloud/token";
const ACCOUNT_KEY: &str = "nitebox-cloud/account-key";
const EVERY: Duration = Duration::from_secs(10 * 60);
/// Wait after playback stops before syncing, so quick stops coalesce.
const SOON: Duration = Duration::from_secs(5);
/// How often to check for (or wait on) a TV sign-in code.
const LINK_POLL: Duration = Duration::from_secs(2);
const LINK_TTL: Duration = Duration::from_secs(5 * 60);

/// A password, kept out of logs.
#[derive(Clone, PartialEq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    SignIn {
        email: String,
        password: Secret,
    },
    /// Create the account (after the password was typed twice).
    Register {
        email: String,
        password: Secret,
    },
    /// The recovery key (signing in on another device).
    Recovery(String),
    /// Forgot password: email a reset code.
    ResetStart {
        email: String,
    },
    /// Set a new password with the emailed code.
    ResetFinish {
        email: String,
        code: String,
        password: Secret,
    },
    /// No recovery key after a reset: erase the synced data and upload
    /// this device's again under a new key.
    StartFresh,
    /// Sync now; `manual` reports the result.
    Sync {
        manual: bool,
    },
    /// Sync shortly (playback stopped).
    SyncSoon,
    /// Show a code to sign in a TV, and hand it the key when it's typed.
    LinkTv,
    /// On the TV: the code from a signed-in device.
    LinkCode(String),
    /// Turn syncing sign-ins on or off.
    ShareSignins(bool),
    /// Replace the recovery key and show the new one.
    NewRecoveryKey,
    SignOut,
    /// Delete the account and its synced data from the server, then sign
    /// out. Data on this device stays.
    DeleteAccount,
    /// Abandon a sign-in in progress.
    Cancel,
    /// Use a self-hosted sync server (empty address: the default one),
    /// after checking it answers and the access code is right. Only in
    /// Guest mode.
    SetServer {
        address: String,
        code: Secret,
    },
    /// The first-launch server setup was skipped (Guest mode): don't ask
    /// again.
    FinishWelcome,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// No account with that email: confirm the password to create one.
    NeedRegister,
    /// Ask for the recovery key.
    NeedRecovery,
    /// Show this recovery key once (`true`: the account was just created).
    ShowRecovery(String, bool),
    /// Started fresh after a reset: show the new recovery key once.
    StartedFresh(String),
    /// The reset code was emailed.
    ResetCodeSent,
    /// The reset code was wrong or expired: ask for it again.
    ResetBadCode(String),
    SignedIn,
    Synced(String),
    SignedOut,
    /// The account was deleted from the server; this device is a guest.
    AccountDeleted,
    Failed(String),
    /// The code for the TV to type.
    LinkCode(String),
    /// This device signed in.
    LinkDone(String),
    /// The sync server changed; what to tell the user.
    ServerSet(String),
}

/// What the sync server stores, and how to delete an account.
pub const PRIVACY_URL: &str = "https://nitebox.app/privacy/";

/// The sync server in use.
pub fn server_url(services: &Services) -> String {
    std::env::var("NITEBOX_SYNC_URL")
        .ok()
        .filter(|u| !u.is_empty())
        .or(services.account().server)
        .unwrap_or_else(|| mp_cloud::DEFAULT_SERVER.into())
}

/// The self-hosted server's access code, if any.
pub fn access_code(services: &Services) -> Option<String> {
    std::env::var("NITEBOX_SYNC_CODE")
        .ok()
        .filter(|c| !c.is_empty())
        .or(services.account().access_code)
}

/// A client for the server in use, with its access code.
fn client(services: &Services, token: Option<String>) -> Client {
    Client::new(&server_url(services), token).with_access_code(access_code(services))
}

fn device_name() -> String {
    if cfg!(target_os = "android") {
        return "Android TV".into();
    }
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Nitebox PC".into())
}

#[derive(Default)]
struct Pending {
    email: Option<String>,
    /// Signed in, waiting for the recovery key.
    token: Option<(String, i64)>,
    keys_blob: Option<Vec<u8>>,
    password: Option<PasswordKeys>,
}

struct Worker {
    services: Services,
    events: std_mpsc::Sender<Event>,
    client: Client,
    key: Option<AccountKey>,
    pending: Pending,
    /// Showing a TV code until then.
    linking: Option<tokio::time::Instant>,
}

pub fn spawn(services: Services) -> (std_mpsc::Sender<Request>, std_mpsc::Receiver<Event>) {
    let (req_tx, req_rx) = std_mpsc::channel::<Request>();
    let (ev_tx, ev_rx) = std_mpsc::channel::<Event>();
    std::thread::Builder::new()
        .name("cloud".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            let (tx, rx) = mpsc::unbounded_channel();
            std::thread::spawn(move || {
                while let Ok(r) = req_rx.recv() {
                    if tx.send(r).is_err() {
                        break;
                    }
                }
            });
            rt.block_on(run(services, ev_tx, rx));
        })
        .expect("spawn cloud thread");
    (req_tx, ev_rx)
}

async fn run(
    services: Services,
    events: std_mpsc::Sender<Event>,
    mut rx: mpsc::UnboundedReceiver<Request>,
) {
    let store = services.store.clone();
    let signed_in = !services.account().is_guest();
    let token = if signed_in {
        store.get(TOKEN_KEY).ok().flatten()
    } else {
        None
    };
    let key = if signed_in {
        store
            .get(ACCOUNT_KEY)
            .ok()
            .flatten()
            .and_then(|k| AccountKey::from_base64(&k))
    } else {
        None
    };
    let mut w = Worker {
        client: client(&services, token),
        services,
        events,
        key,
        pending: Pending::default(),
        linking: None,
    };
    let mut next = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let wake = match w.linking {
            Some(_) => next.min(tokio::time::Instant::now() + LINK_POLL),
            None => next,
        };
        let req = tokio::select! {
            r = rx.recv() => match r {
                Some(r) => Some(r),
                None => return,
            },
            _ = tokio::time::sleep_until(wake) => None,
        };
        match req {
            None => {
                if w.linking.is_some() {
                    w.link_tick().await;
                }
                if tokio::time::Instant::now() >= next {
                    next = tokio::time::Instant::now() + EVERY;
                    w.sync(false).await;
                }
            }
            Some(Request::SyncSoon) => {
                next = next.min(tokio::time::Instant::now() + SOON);
            }
            Some(r) => w.handle(r).await,
        }
    }
}

impl Worker {
    fn send(&self, e: Event) {
        let _ = self.events.send(e);
    }

    async fn handle(&mut self, r: Request) {
        match r {
            Request::SignIn { email, password } => self.sign_in(email, password, false).await,
            Request::Register { email, password } => self.sign_in(email, password, true).await,
            Request::Recovery(typed) => {
                let (Some(blob), Some((token, device))) =
                    (self.pending.keys_blob.clone(), self.pending.token.clone())
                else {
                    return self.send(Event::Failed("Start again from Sign in".into()));
                };
                match unlock(&blob, &typed) {
                    Ok(key) => {
                        if let Some(pw) = self.pending.password.take() {
                            // So the password unlocks it again next time.
                            self.client.set_token(Some(token.clone()));
                            if let Err(e) = save_password_key(&self.client, &key, &pw).await {
                                return self.send(Event::Failed(e.to_string()));
                            }
                        }
                        if let Err(e) = self.finish(token, device, key) {
                            return self.send(Event::Failed(e));
                        }
                        self.pending = Pending::default();
                        self.send(Event::SignedIn);
                        self.sync(false).await;
                    }
                    Err(e) => self.send(Event::Failed(e.to_string())),
                }
            }
            Request::ResetStart { email } => {
                let email = email.trim().to_lowercase();
                self.pending = Pending::default();
                self.client = client(&self.services, None);
                match self.client.reset_start(&email).await {
                    Ok(()) => self.send(Event::ResetCodeSent),
                    Err(e) => self.send(Event::Failed(e.to_string())),
                }
            }
            Request::ResetFinish {
                email,
                code,
                password,
            } => self.reset_finish(email, code, password).await,
            Request::StartFresh => {
                let (Some((token, device)), Some(pw)) =
                    (self.pending.token.clone(), self.pending.password.take())
                else {
                    return self.send(Event::Failed("Start again from Sign in".into()));
                };
                self.client.set_token(Some(token.clone()));
                match start_fresh(&self.client, &pw).await {
                    Ok((key, recovery)) => {
                        // Nothing synced is left: the next sync uploads
                        // everything on this device.
                        let _ = std::fs::remove_file(base_file(&self.services));
                        if let Err(e) = self.finish(token, device, key) {
                            return self.send(Event::Failed(e));
                        }
                        self.pending = Pending::default();
                        self.send(Event::StartedFresh(recovery.display()));
                        self.sync(false).await;
                    }
                    Err(e) => {
                        self.pending.password = Some(pw);
                        self.send(Event::Failed(e.to_string()));
                    }
                }
            }
            Request::Sync { manual } => self.sync(manual).await,
            Request::SyncSoon => {}
            Request::LinkTv => {
                if self.key.is_none() {
                    return self.send(Event::Failed("Not signed in to cloud sync".into()));
                }
                match self.client.link_create().await {
                    Ok(code) => {
                        self.linking = Some(tokio::time::Instant::now() + LINK_TTL);
                        self.send(Event::LinkCode(code));
                    }
                    Err(e) => self.send(Event::Failed(e.to_string())),
                }
            }
            Request::LinkCode(code) => self.link_claim(code).await,
            Request::ShareSignins(on) => {
                if let Ok(mut a) = self.services.account.lock() {
                    let _ = a.update(|a| {
                        a.sync_signins = on;
                        a.signins_opt_out = !on;
                    });
                }
                if on {
                    self.sync(false).await;
                }
            }
            Request::NewRecoveryKey => {
                let Some(key) = self.key.clone() else {
                    return self.send(Event::Failed("Not signed in to cloud sync".into()));
                };
                match new_recovery_key(&self.client, &key).await {
                    Ok(r) => self.send(Event::ShowRecovery(r.display(), false)),
                    Err(e) => self.send(Event::Failed(e.to_string())),
                }
            }
            Request::SignOut => {
                if self.client.is_signed_in() {
                    let _ = self.client.logout().await;
                }
                self.forget();
                self.send(Event::SignedOut);
            }
            Request::DeleteAccount => {
                if !self.client.is_signed_in() {
                    return self.send(Event::Failed("Not signed in to cloud sync".into()));
                }
                match self.client.delete_account().await {
                    Ok(()) => {
                        self.linking = None;
                        self.forget();
                        self.send(Event::AccountDeleted);
                    }
                    Err(e) => self.send(Event::Failed(e.to_string())),
                }
            }
            Request::SetServer { address, code } => self.set_server(address, code.0).await,
            Request::FinishWelcome => {
                if let Ok(mut a) = self.services.account.lock() {
                    let _ = a.update(|a| a.welcome_done = true);
                }
            }
            Request::Cancel => {
                self.linking = None;
                if self.key.is_none() && self.pending.token.is_some() {
                    // Signed in on the server but never finished: drop it.
                    let _ = self.client.logout().await;
                    self.client.set_token(None);
                }
                self.pending = Pending::default();
            }
        }
    }

    async fn set_server(&mut self, address: String, code: String) {
        if !self.services.account().is_guest() {
            return self.send(Event::Failed(
                "Sign out of cloud sync before changing the server".into(),
            ));
        }
        let code = Some(code.trim().to_owned()).filter(|c| !c.is_empty());
        let Some(url) = mp_cloud::normalize_server(&address)
            .filter(|u| u.trim_end_matches('/') != mp_cloud::DEFAULT_SERVER)
        else {
            self.save_server(None, None);
            return self.send(Event::ServerSet(
                "Using the Nitebox server again.".into(),
            ));
        };
        let probe = Client::new(&url, None).with_access_code(code.clone());
        let info = match probe.server_info().await {
            Ok(i) => i,
            Err(mp_cloud::Error::Network(e)) => {
                return self.send(Event::Failed(format!("Can't reach {url}: {e}")));
            }
            Err(mp_cloud::Error::Server(404, _)) => {
                return self.send(Event::Failed(
                    "That address isn't a Nitebox sync server (or it's an old version)".into(),
                ));
            }
            Err(e) => return self.send(Event::Failed(e.to_string())),
        };
        if info.access_code && !info.code_ok {
            return self.send(Event::Failed(if code.is_none() {
                "This server needs an access code. Ask whoever runs it".into()
            } else {
                "Wrong access code".into()
            }));
        }
        let mut msg = format!("Nitebox now uses {url}. Sign in or create an account on it.");
        if !info.signups {
            msg.push_str(" It isn't taking new accounts, so use one that already exists there.");
        }
        if !info.catalog {
            msg.push_str(" Its built-in catalog is off (it has no TMDB key), so Home shows your other add-ons.");
        }
        self.save_server(Some(url), code.filter(|_| info.access_code));
        self.send(Event::ServerSet(msg));
    }

    fn save_server(&mut self, url: Option<String>, code: Option<String>) {
        if let Ok(mut a) = self.services.account.lock() {
            let _ = a.update(|a| {
                a.server = url;
                a.access_code = code;
                a.welcome_done = true;
            });
        }
        // Synced data belongs to the old server.
        let _ = std::fs::remove_file(base_file(&self.services));
        self.pending = Pending::default();
        self.client = client(&self.services, None);
    }

    async fn sign_in(&mut self, email: String, password: Secret, register: bool) {
        let email = email.trim().to_lowercase();
        self.pending = Pending::default();
        self.client = client(&self.services, None);
        // Argon2id takes a moment; this thread does nothing else meanwhile.
        let pw = PasswordKeys::derive(&email, &password.0);
        let signed = if register {
            self.client.register(&email, &pw, &device_name()).await
        } else {
            self.client.login(&email, &pw, &device_name()).await
        };
        let signed = match signed {
            Ok(s) => s,
            Err(e) if e.is_no_account() => return self.send(Event::NeedRegister),
            Err(e) => return self.send(Event::Failed(e.to_string())),
        };
        self.signed_in(email, signed, pw).await;
    }

    /// Forgot password, last step: the emailed code and the new password.
    async fn reset_finish(&mut self, email: String, code: String, password: Secret) {
        let email = email.trim().to_lowercase();
        self.pending = Pending::default();
        self.client = client(&self.services, None);
        let pw = PasswordKeys::derive(&email, &password.0);
        match self
            .client
            .reset_finish(&email, code.trim(), &pw, &device_name())
            .await
        {
            // The password-wrapped key is gone now, so this asks for the
            // recovery key (or offers to start fresh).
            Ok(signed) => self.signed_in(email, signed, pw).await,
            Err(e) if e.is_wrong_code() => self.send(Event::ResetBadCode(e.to_string())),
            Err(e) => self.send(Event::Failed(e.to_string())),
        }
    }

    /// The server accepted the password (or reset): find the account key.
    async fn signed_in(&mut self, email: String, signed: mp_cloud::SignIn, pw: PasswordKeys) {
        self.pending.email = Some(email);
        self.client.set_token(Some(signed.token.clone()));
        match setup_keys(&self.client, &pw).await {
            Ok(KeySetup::Unlocked(key)) => {
                if let Err(e) = self.finish(signed.token, signed.device_id, key) {
                    return self.send(Event::Failed(e));
                }
                self.pending = Pending::default();
                self.send(Event::SignedIn);
                self.sync(false).await;
            }
            Ok(KeySetup::Created(key, recovery)) => {
                if let Err(e) = self.finish(signed.token, signed.device_id, key) {
                    return self.send(Event::Failed(e));
                }
                self.pending = Pending::default();
                self.send(Event::ShowRecovery(recovery.display(), true));
                self.sync(false).await;
            }
            Ok(KeySetup::NeedsRecovery(blob)) => {
                self.pending.token = Some((signed.token, signed.device_id));
                self.pending.keys_blob = Some(blob);
                self.pending.password = Some(pw);
                self.send(Event::NeedRecovery);
            }
            Err(e) => {
                let _ = self.client.logout().await;
                self.client.set_token(None);
                self.send(Event::Failed(e.to_string()));
            }
        }
    }

    /// Signed-in device: check whether the TV typed the code; if so, seal
    /// the account key to the TV's key.
    async fn link_tick(&mut self) {
        let (Some(deadline), Some(key)) = (self.linking, self.key.clone()) else {
            self.linking = None;
            return;
        };
        if tokio::time::Instant::now() >= deadline {
            self.linking = None;
            return self.send(Event::Failed("The code expired. Make a new one".into()));
        }
        match self.client.link_status().await {
            Ok(LinkStatus::Waiting) => {}
            Ok(LinkStatus::Claimed {
                device_name,
                public_key,
            }) => {
                self.linking = None;
                let r = match key.seal_for(&public_key) {
                    Ok(sealed) => self.client.link_approve(&sealed).await,
                    Err(e) => Err(e),
                };
                match r {
                    Ok(()) => self.send(Event::LinkDone(device_name)),
                    Err(e) => self.send(Event::Failed(e.to_string())),
                }
            }
            Ok(LinkStatus::Expired) => {
                self.linking = None;
                self.send(Event::Failed("The code expired. Make a new one".into()));
            }
            Err(e) => tracing::warn!("TV sign-in status: {e}"),
        }
    }

    /// New device: sign in with a code from a signed-in device.
    async fn link_claim(&mut self, code: String) {
        self.pending = Pending::default();
        self.client = client(&self.services, None);
        let dk = DeviceKey::generate();
        let claim = match self
            .client
            .link_claim(&code, &device_name(), &dk.public_base64())
            .await
        {
            Ok(c) => c,
            Err(e) => return self.send(Event::Failed(e.to_string())),
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
        while tokio::time::Instant::now() < deadline {
            match self.client.link_poll(&claim).await {
                Ok(None) => tokio::time::sleep(LINK_POLL).await,
                Ok(Some(signed)) => {
                    let key = match signed.sealed_key.as_deref().map(|s| dk.open(s)) {
                        Some(Ok(k)) => k,
                        _ => {
                            return self.send(Event::Failed(
                                "The key couldn't be opened. Try again".into(),
                            ));
                        }
                    };
                    self.client.set_token(Some(signed.token.clone()));
                    self.pending.email = self.client.account_email().await.ok();
                    if let Err(e) = self.finish(signed.token, signed.device_id, key) {
                        return self.send(Event::Failed(e));
                    }
                    self.pending = Pending::default();
                    self.send(Event::SignedIn);
                    self.sync(false).await;
                    return;
                }
                Err(e) => return self.send(Event::Failed(e.to_string())),
            }
        }
        self.send(Event::Failed(
            "The other device didn't answer. Make a new code and try again".into(),
        ));
    }

    /// Keep the token and key, and switch the account to cloud.
    fn finish(&mut self, token: String, device_id: i64, key: AccountKey) -> Result<(), String> {
        let store = &self.services.store;
        store.set(TOKEN_KEY, &token).map_err(|e| e.to_string())?;
        store
            .set(ACCOUNT_KEY, &key.to_base64())
            .map_err(|e| e.to_string())?;
        let email = self.pending.email.clone();
        if let Ok(mut a) = self.services.account.lock() {
            a.update(|a| {
                a.mode = AccountMode::Cloud;
                a.email = email;
                a.device_uid = Some(format!("cloud-{device_id}"));
                a.welcome_done = true;
            })
            .map_err(|e| e.to_string())?;
        }
        self.client.set_token(Some(token));
        self.key = Some(key);
        Ok(())
    }

    /// Back to Guest: local data stays.
    fn forget(&mut self) {
        let _ = self.services.store.delete(TOKEN_KEY);
        let _ = self.services.store.delete(ACCOUNT_KEY);
        let _ = std::fs::remove_file(base_file(&self.services));
        if let Ok(mut a) = self.services.account.lock() {
            let _ = a.sign_out();
        }
        self.client.set_token(None);
        self.key = None;
        self.pending = Pending::default();
    }

    /// Another device of the account already shares its sign-ins (the
    /// secrets blob exists). Then this device joins in and remembers it, so
    /// a debrid sign-in made on one device reaches every device without
    /// flipping the switch on each one.
    async fn account_shares_signins(&self) -> bool {
        match self.client.get_blob(SECRETS_BLOB, None).await {
            Ok(Blob::Data { .. }) => {
                tracing::info!("cloud sync: account shares sign-ins; turning it on here");
                if let Ok(mut a) = self.services.account.lock() {
                    let _ = a.update(|a| a.sync_signins = true);
                }
                true
            }
            Ok(_) => false,
            Err(e) => {
                tracing::warn!("cloud sync: checking shared sign-ins: {e}");
                false
            }
        }
    }

    /// Sync flat data (settings and add-ons, or sign-ins) through one blob
    /// with the same three-way merge LAN pairing uses, the server being the
    /// peer. Returns whether anything changed on this device.
    async fn sync_data(
        &self,
        key: &AccountKey,
        source: &AppSource,
        kind: &str,
        sections: &[Section],
    ) -> mp_cloud::Result<bool> {
        let version_now = source.settings_version();
        let mut bases = load_bases(&self.services);
        let mut base = bases.get(kind).cloned().unwrap_or_default();
        if !base.is_empty() && sections.contains(&Section::Settings) {
            // A setting new in this build counts as its default at the last
            // sync, so a default here never overrides another device's edit.
            let defaults = mp_pairing::data::settings_to_data(&Default::default());
            for (k, d) in merge::base_of(&defaults) {
                base.entry(k).or_insert(d);
            }
        }
        for _ in 0..4 {
            let (version, remote) = match self.client.get_blob(kind, None).await? {
                Blob::Data { version, bytes } => {
                    let v: serde_json::Value = serde_json::from_slice(&key.decrypt(kind, &bytes)?)?;
                    let sv = v["settings_version"].as_u64().unwrap_or(0) as u32;
                    if sections.contains(&Section::Settings) && sv != version_now {
                        // Another Nitebox version: its settings don't map 1:1.
                        tracing::warn!(
                            sv,
                            version_now,
                            "cloud settings from another version; not syncing them"
                        );
                        return Ok(false);
                    }
                    let data: SyncData = serde_json::from_value(v["data"].clone())?;
                    (version, Some(data))
                }
                _ => (0, None),
            };
            let local = source
                .export(sections)
                .map_err(|e| mp_cloud::Error::Server(0, e.to_string()))?;
            let remote_data = remote.clone().unwrap_or_default();
            // A device's first sync takes the account's values where they
            // differ; after that, this device's newer edits win.
            let winner = if base.is_empty() && remote.is_some() {
                Side::Responder
            } else {
                Side::Initiator
            };
            let mut merged = merge::merge(&base, &local, &remote_data, winner);
            if sections.contains(&Section::Settings) {
                join_profiles(&mut merged, &local, &remote_data);
            }
            let changes = merge::changes(&local, &merged);
            if !changes.is_empty() {
                source
                    .apply(&changes)
                    .map_err(|e| mp_cloud::Error::Server(0, e.to_string()))?;
            }
            let upload = remote
                .as_ref()
                .is_none_or(|r| merge::base_of(r) != merge::base_of(&merged));
            if upload {
                let body = serde_json::json!({ "settings_version": version_now, "data": merged });
                let blob = key.encrypt(kind, &serde_json::to_vec(&body)?);
                if self.client.put_blob(kind, version, blob).await? == Put::Conflict {
                    continue;
                }
            }
            bases.insert(kind.to_owned(), merge::base_of(&merged));
            save_bases(&self.services, &bases);
            return Ok(!changes.is_empty());
        }
        Err(mp_cloud::Error::Busy)
    }

    async fn sync(&mut self, manual: bool) {
        let account = self.services.account();
        let (Some(key), Some(library)) = (self.key.clone(), self.services.library.clone()) else {
            if manual {
                self.send(Event::Failed("Not signed in to cloud sync".into()));
            }
            return;
        };
        if account.is_guest() || !self.client.is_signed_in() {
            return;
        }
        let me = account.device_uid.clone().unwrap_or_else(|| "cloud".into());
        let mut data_changed = false;
        let source = AppSource::new(
            self.services.paths.settings_file(),
            crate::sources::data_dir(),
            self.services.accounts.clone(),
        );
        let mut kinds = vec![(SETTINGS_BLOB, vec![Section::Settings, Section::Addons])];
        let share_signins = account.sync_signins
            || (!account.signins_opt_out && self.account_shares_signins().await);
        if share_signins {
            kinds.push((SECRETS_BLOB, vec![Section::Credentials]));
        }
        for (kind, sections) in kinds {
            match self.sync_data(&key, &source, kind, &sections).await {
                Ok(changed) => data_changed |= changed,
                Err(e) if e.is_unauthorized() => {
                    tracing::warn!("cloud sync: signed out on the server");
                    self.forget();
                    return self.send(Event::SignedOut);
                }
                Err(e) => {
                    tracing::warn!("cloud sync {kind}: {e}");
                    if manual {
                        return self.send(Event::Failed(e.to_string()));
                    }
                }
            }
        }
        // Each profile's library has its own blob; the one in use first.
        let profiles = self.services.settings().profiles;
        let active = profiles.current().id.clone();
        let result =
            sync_library_blob(&self.client, &key, &library, &me, &profile_blob(&active)).await;
        if result.is_ok() {
            for p in profiles.list.iter().filter(|p| p.id != active) {
                let path = crate::services::library_path(&self.services.paths, &p.id);
                if let Some(d) = path.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                let r = match mp_core::library::Library::open(&path) {
                    Ok(l) => sync_library_blob(&self.client, &key, &l, &me, &profile_blob(&p.id))
                        .await
                        .map(|_| ())
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                };
                if let Err(e) = r {
                    tracing::warn!(profile = %p.id, "cloud sync: {e}");
                }
            }
        }
        match result {
            Ok(stats) => {
                tracing::info!(?stats, "cloud sync done");
                if manual {
                    let msg = if stats.is_empty() && !data_changed {
                        "Everything is up to date".to_owned()
                    } else if stats.is_empty() {
                        "Settings and add-ons updated".to_owned()
                    } else {
                        format!(
                            "Updated {} titles, {} resume points, {} watched marks",
                            stats.items, stats.progress, stats.watched
                        )
                    };
                    self.send(Event::Synced(msg));
                } else if !stats.is_empty() || data_changed {
                    self.send(Event::Synced(String::new()));
                }
            }
            Err(e) if e.is_unauthorized() => {
                tracing::warn!("cloud sync: signed out on the server");
                self.forget();
                self.send(Event::SignedOut);
            }
            Err(e) => {
                tracing::warn!("cloud sync: {e}");
                if manual {
                    self.send(Event::Failed(e.to_string()));
                }
            }
        }
    }
}

const SETTINGS_BLOB: &str = "settings";
const SECRETS_BLOB: &str = "secrets";

/// Digests of what each blob held after the last sync (no values, so no
/// secrets), for the three-way merge.
fn base_file(services: &Services) -> std::path::PathBuf {
    services.paths.data_dir.join("cloud-sync-base.json")
}

/// Profiles are joined, not last-writer-wins: a profile added on either
/// device stays, a deleted one stays deleted.
fn join_profiles(merged: &mut SyncData, local: &SyncData, remote: &SyncData) {
    use mp_core::settings::settings::Profiles;
    const LIST: &str = "settings/profiles/list";
    const REMOVED: &str = "settings/profiles/removed";
    let read = |d: &SyncData| -> Option<Profiles> {
        Some(Profiles {
            list: serde_json::from_value(d.get(LIST)?.clone()).ok()?,
            active: String::new(),
            removed: d
                .get(REMOVED)
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
        })
    };
    let Some(mut joined) = read(merged) else {
        return;
    };
    for side in [local, remote] {
        if let Some(p) = read(side) {
            joined.join(&p);
        }
    }
    if let (Ok(l), Ok(r)) = (
        serde_json::to_value(&joined.list),
        serde_json::to_value(&joined.removed),
    ) {
        merged.insert(LIST.into(), l);
        merged.insert(REMOVED.into(), r);
    }
}

fn load_bases(services: &Services) -> std::collections::BTreeMap<String, Base> {
    std::fs::read(base_file(services))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_bases(services: &Services, bases: &std::collections::BTreeMap<String, Base>) {
    if let Ok(b) = serde_json::to_vec(bases)
        && let Err(e) = std::fs::write(base_file(services), b)
    {
        tracing::warn!("saving cloud sync base: {e}");
    }
}
