//! Sign-in flows for debrid services and Trakt, on their own thread.
//!
//! Real-Debrid, AllDebrid and Trakt use a code the user enters on the
//! service's website (TV friendly, nothing to type here); Premiumize and
//! TorBox take an API key, which is checked with the service before it is
//! saved. Credentials go to the OS credential store through
//! [`mp_core::settings::Accounts`].

use crate::services::{Services, kind_of, provider_from_token};
use mp_core::debrid::{alldebrid, realdebrid};
use mp_core::settings::secrets::{Account, DebridService};
use mp_core::sync::trakt::{DeviceAuth as TraktAuth, TraktConfig, TraktError};
use std::sync::mpsc as std_mpsc;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    Debrid(DebridService),
    Trakt,
}

impl Target {
    pub fn account(self) -> Account {
        match self {
            Target::Debrid(s) => Account::Debrid(s),
            Target::Trakt => Account::Trakt,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Target::Debrid(s) => kind_of(s).display_name(),
            Target::Trakt => "Trakt",
        }
    }

    /// Whether sign-in is by API key rather than a code.
    pub fn uses_api_key(self) -> bool {
        matches!(
            self,
            Target::Debrid(DebridService::Premiumize | DebridService::TorBox)
        )
    }
}

pub enum Request {
    /// Start signing in (a code to enter on the website, or ask for a key).
    Start(Target),
    /// An API key the user typed.
    ApiKey(Target, String),
    SignOut(Target),
    /// Stop a sign-in that is waiting.
    Cancel,
}

pub enum Event {
    /// Show this code and where to enter it.
    Code {
        target: Target,
        url: String,
        code: String,
    },
    /// Ask for an API key; `url` is where to find it.
    NeedsKey {
        target: Target,
        url: String,
    },
    SignedIn {
        target: Target,
        who: Option<String>,
    },
    SignedOut {
        target: Target,
    },
    Failed {
        target: Target,
        message: String,
    },
}

pub fn spawn(services: Services) -> (std_mpsc::Sender<Request>, std_mpsc::Receiver<Event>) {
    let (req_tx, req_rx) = std_mpsc::channel::<Request>();
    let (ev_tx, ev_rx) = std_mpsc::channel::<Event>();
    std::thread::Builder::new()
        .name("accounts".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            let (tx, mut rx) = mpsc::unbounded_channel();
            std::thread::spawn(move || {
                while let Ok(r) = req_rx.recv() {
                    if tx.send(r).is_err() {
                        break;
                    }
                }
            });
            rt.block_on(async move {
                let mut job: Option<JoinHandle<()>> = None;
                while let Some(r) = rx.recv().await {
                    if let Some(j) = job.take() {
                        j.abort();
                    }
                    let (s, ev) = (services.clone(), ev_tx.clone());
                    match r {
                        Request::Start(t) => job = Some(tokio::spawn(start(s, ev, t))),
                        Request::ApiKey(t, key) => job = Some(tokio::spawn(api_key(s, ev, t, key))),
                        Request::SignOut(t) => {
                            if let Err(e) = s.accounts.sign_out(t.account()) {
                                tracing::warn!("sign out {}: {e}", t.name());
                            }
                            let _ = ev.send(Event::SignedOut { target: t });
                        }
                        Request::Cancel => {}
                    }
                }
            });
        })
        .expect("spawn accounts thread");
    (req_tx, ev_rx)
}

fn fail(ev: &std_mpsc::Sender<Event>, target: Target, message: impl Into<String>) {
    let _ = ev.send(Event::Failed {
        target,
        message: message.into(),
    });
}

async fn start(services: Services, ev: std_mpsc::Sender<Event>, target: Target) {
    match target {
        Target::Debrid(DebridService::RealDebrid) => {
            let auth = realdebrid::DeviceAuth::new();
            let code = match auth.start().await {
                Ok(c) => c,
                Err(e) => return fail(&ev, target, format!("Couldn't reach Real-Debrid: {e}")),
            };
            let url = code
                .direct_verification_url
                .clone()
                .unwrap_or_else(|| code.verification_url.clone());
            let _ = ev.send(Event::Code {
                target,
                url,
                code: code.user_code.clone(),
            });
            match auth.wait(&code).await {
                Ok(token) => {
                    let creds = realdebrid::Credentials::OAuth(token);
                    if let Err(e) = services.accounts.set_json(target.account(), &creds) {
                        return fail(&ev, target, format!("Couldn't save the sign-in: {e}"));
                    }
                    let json = serde_json::to_string(&creds).unwrap_or_default();
                    finish(&services, &ev, target, &json).await;
                }
                Err(e) => fail(&ev, target, format!("Sign-in didn't complete: {e}")),
            }
        }
        Target::Debrid(DebridService::AllDebrid) => {
            let auth = alldebrid::PinAuth::new();
            let pin = match auth.start().await {
                Ok(p) => p,
                Err(e) => return fail(&ev, target, format!("Couldn't reach AllDebrid: {e}")),
            };
            let _ = ev.send(Event::Code {
                target,
                url: pin.user_url.clone(),
                code: pin.pin.clone(),
            });
            match auth.wait(&pin).await {
                Ok(key) => {
                    if let Err(e) = services.accounts.set_token(target.account(), &key) {
                        return fail(&ev, target, format!("Couldn't save the sign-in: {e}"));
                    }
                    finish(&services, &ev, target, &key).await;
                }
                Err(e) => fail(&ev, target, format!("Sign-in didn't complete: {e}")),
            }
        }
        Target::Debrid(s) => {
            let _ = ev.send(Event::NeedsKey {
                target,
                url: kind_of(s).api_key_url().to_owned(),
            });
        }
        Target::Trakt => {
            let config = services.app_config();
            let Some((id, secret)) = config.trakt() else {
                return fail(
                    &ev,
                    target,
                    "Trakt needs an app key: add the Trakt client ID in Settings > API keys.",
                );
            };
            let auth = TraktAuth::new(TraktConfig::new(id, secret));
            let code = match auth.start().await {
                Ok(c) => c,
                Err(e) => return fail(&ev, target, format!("Couldn't reach Trakt: {e}")),
            };
            let _ = ev.send(Event::Code {
                target,
                url: code.verification_url.clone(),
                code: code.user_code.clone(),
            });
            match auth.wait(&code).await {
                Ok(token) => match services.accounts.set_json(Account::Trakt, &token) {
                    Ok(()) => {
                        let _ = ev.send(Event::SignedIn { target, who: None });
                    }
                    Err(e) => fail(&ev, target, format!("Couldn't save the sign-in: {e}")),
                },
                // Also what Trakt answers when an app still in Development
                // is approved from an account it doesn't list.
                Err(TraktError::AuthorizationDenied) => fail(
                    &ev,
                    target,
                    "Trakt refused the sign-in. Use the Trakt account that made the app, or add this account to the app on developer.trakt.tv.",
                ),
                Err(e) => fail(&ev, target, format!("Sign-in didn't complete: {e}")),
            }
        }
    }
}

/// Check a typed API key with the service, then save it.
async fn api_key(services: Services, ev: std_mpsc::Sender<Event>, target: Target, key: String) {
    let key = key.trim().to_owned();
    let Target::Debrid(s) = target else { return };
    if key.is_empty() {
        return fail(&ev, target, "Paste your API key first.");
    }
    let provider = provider_from_token(kind_of(s), &key);
    match provider.account().await {
        Ok(info) if !info.premium => fail(&ev, target, "That account has no premium subscription."),
        Ok(info) => match services.accounts.set_token(target.account(), &key) {
            Ok(()) => {
                let _ = ev.send(Event::SignedIn {
                    target,
                    who: info.username,
                });
            }
            Err(e) => fail(&ev, target, format!("Couldn't save the key: {e}")),
        },
        Err(e) => fail(
            &ev,
            target,
            format!("{} didn't accept that key: {e}", target.name()),
        ),
    }
}

/// After a code sign-in: read the account name for the confirmation.
async fn finish(services: &Services, ev: &std_mpsc::Sender<Event>, target: Target, token: &str) {
    let Target::Debrid(s) = target else { return };
    let who = provider_from_token(kind_of(s), token)
        .account()
        .await
        .ok()
        .and_then(|i| i.username);
    let _ = services;
    let _ = ev.send(Event::SignedIn { target, who });
}
