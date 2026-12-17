//! The Nitebox cloud sync account, on its own thread.
//!
//! Only used once the user signs in (Settings > Accounts); Guest mode never
//! starts a request. Sign-in: email and password (a new email creates an
//! account after the password is typed again, and shows a recovery key to
//! save). The password unlocks the encryption key on other devices; the
//! recovery key is only needed after a password reset.
//! Then the library syncs at start, after playback, every few minutes and
//! on request.

use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use mp_cloud::sync::{
    KeySetup, new_recovery_key, save_password_key, setup_keys, sync_library, unlock,
};
use mp_cloud::{AccountKey, Client, PasswordKeys};
use mp_core::settings::account::AccountMode;
use tokio::sync::mpsc;

use crate::services::Services;

const TOKEN_KEY: &str = "nitebox-cloud/token";
const ACCOUNT_KEY: &str = "nitebox-cloud/account-key";
const EVERY: Duration = Duration::from_secs(10 * 60);
/// Wait after playback stops before syncing, so quick stops coalesce.
const SOON: Duration = Duration::from_secs(5);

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
    /// Sync now; `manual` reports the result.
    Sync {
        manual: bool,
    },
    /// Sync shortly (playback stopped).
    SyncSoon,
    /// Replace the recovery key and show the new one.
    NewRecoveryKey,
    SignOut,
    /// Abandon a sign-in in progress.
    Cancel,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// No account with that email: confirm the password to create one.
    NeedRegister,
    /// Ask for the recovery key.
    NeedRecovery,
    /// Show this recovery key once (`true`: the account was just created).
    ShowRecovery(String, bool),
    SignedIn,
    Synced(String),
    SignedOut,
    Failed(String),
}

/// The sync server in use.
pub fn server_url(services: &Services) -> String {
    std::env::var("NITEBOX_SYNC_URL")
        .ok()
        .filter(|u| !u.is_empty())
        .or(services.account().server)
        .unwrap_or_else(|| mp_cloud::DEFAULT_SERVER.into())
}

fn device_name() -> String {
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
        client: Client::new(&server_url(&services), token),
        services,
        events,
        key,
        pending: Pending::default(),
    };
    let mut next = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let req = tokio::select! {
            r = rx.recv() => match r {
                Some(r) => Some(r),
                None => return,
            },
            _ = tokio::time::sleep_until(next) => None,
        };
        match req {
            None => {
                next = tokio::time::Instant::now() + EVERY;
                w.sync(false).await;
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
            Request::Sync { manual } => self.sync(manual).await,
            Request::SyncSoon => {}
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
            Request::Cancel => {
                if self.key.is_none() && self.pending.token.is_some() {
                    // Signed in on the server but never finished: drop it.
                    let _ = self.client.logout().await;
                    self.client.set_token(None);
                }
                self.pending = Pending::default();
            }
        }
    }

    async fn sign_in(&mut self, email: String, password: Secret, register: bool) {
        let email = email.trim().to_lowercase();
        self.pending = Pending::default();
        self.client = Client::new(&server_url(&self.services), None);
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
        if let Ok(mut a) = self.services.account.lock() {
            let _ = a.sign_out();
        }
        self.client.set_token(None);
        self.key = None;
        self.pending = Pending::default();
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
        let me = account.device_uid.unwrap_or_else(|| "cloud".into());
        match sync_library(&self.client, &key, &library, &me).await {
            Ok(stats) => {
                tracing::info!(?stats, "cloud sync done");
                if manual {
                    let msg = if stats.is_empty() {
                        "Everything is up to date".to_owned()
                    } else {
                        format!(
                            "Updated {} titles, {} resume points, {} watched marks",
                            stats.items, stats.progress, stats.watched
                        )
                    };
                    self.send(Event::Synced(msg));
                } else if !stats.is_empty() {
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
