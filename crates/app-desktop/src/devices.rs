//! Pairing with other devices (TV and PC) and syncing settings, add-ons,
//! My List and watch progress and, if allowed, debrid sign-ins with them
//! over the local network.
//! Runs [`SyncService`] on its own thread.

use crate::services::Services;
use mp_pairing::{
    AppSource, AutoSyncConfig, DiscoveredDevice, Identity, PeerInfo, SyncConfig, SyncEvent,
    SyncOptions, SyncReport, SyncService,
};
use std::sync::Arc;
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

/// Library key for "share sign-ins with paired devices".
const SHARE_SIGNINS_KV: &str = "sync.share-signins";

#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// Show a pairing code (this device waits to be paired).
    OpenInvite,
    CloseInvite,
    /// Pair with a device on the network using the code it shows.
    Pair {
        id: String,
        code: String,
    },
    Sync(String),
    Forget(String),
    ShareSignins(bool),
    /// Something worth syncing changed here (e.g. playback stopped): sync
    /// with paired devices in the background soon.
    SyncSoon,
    /// Send the device lists again.
    Refresh,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct State {
    /// Sync is running (false if the port or network could not be used).
    pub available: bool,
    pub this_name: String,
    /// Devices on the network that show a pairing code now.
    pub nearby: Vec<Device>,
    pub paired: Vec<Device>,
    pub share_signins: bool,
}

pub enum Event {
    State(State),
    /// Show this code and QR text.
    Invite {
        code: String,
        link: String,
    },
    InviteClosed(String),
    Paired {
        name: String,
        summary: String,
    },
    /// A sync finished. `incoming`: another device synced with this one,
    /// so settings and add-ons must be reloaded.
    Synced {
        name: String,
        summary: String,
        incoming: bool,
    },
    Failed(String),
}

pub fn spawn(services: Services) -> (std_mpsc::Sender<Request>, std_mpsc::Receiver<Event>) {
    let (req_tx, req_rx) = std_mpsc::channel::<Request>();
    let (ev_tx, ev_rx) = std_mpsc::channel::<Event>();
    if !crate::experimental::enabled() {
        // Pairing and LAN sync are experimental: no service, no network
        // listener. Requests are dropped and no events come.
        return (req_tx, ev_rx);
    }
    std::thread::Builder::new()
        .name("devices".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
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
            rt.block_on(run(services, rx, ev_tx));
        })
        .expect("devices thread");
    (req_tx, ev_rx)
}

fn device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "This PC".into())
}

async fn run(
    services: Services,
    mut rx: mpsc::UnboundedReceiver<Request>,
    events: std_mpsc::Sender<Event>,
) {
    let share = services
        .library
        .as_ref()
        .and_then(|l| l.kv_get(SHARE_SIGNINS_KV).ok().flatten())
        .is_some_and(|v| v == "1");
    let identity = Identity::load_or_create(&services.store, device_name());
    let name = identity.name.clone();
    let mut source = AppSource::new(
        services.paths.settings_file(),
        crate::sources::data_dir(),
        services.accounts.clone(),
    );
    // My List and watch progress sync too, so Trakt is optional.
    if let Some(lib) = &services.library {
        source = source.with_library(lib.clone());
    }
    let source = Arc::new(source);
    let mut config = SyncConfig::new(&services.paths.data_dir);
    config.allow_credentials = share;
    let svc = match SyncService::start(identity, source, config).await {
        Ok(s) => Arc::new(s),
        Err(e) => {
            tracing::warn!("device sync unavailable: {e}");
            let state = State {
                available: false,
                this_name: name,
                share_signins: share,
                ..Default::default()
            };
            // Answer every request with the same "unavailable" state.
            let _ = events.send(Event::State(state.clone()));
            while rx.recv().await.is_some() {
                let _ = events.send(Event::State(state.clone()));
            }
            return;
        }
    };
    tracing::info!(port = svc.port(), "device sync listening");
    // Sync with paired devices at launch, when one comes online, when asked
    // (playback stopped) and every few minutes. Changes arrive as `Synced`.
    svc.start_auto_sync(AutoSyncConfig::default());
    let send_state = |svc: &SyncService| {
        let _ = events.send(Event::State(state(svc)));
    };
    send_state(&svc);
    let mut sub = svc.subscribe();
    loop {
        tokio::select! {
            ev = sub.recv() => match ev {
                Ok(SyncEvent::DevicesChanged) => send_state(&svc),
                Ok(SyncEvent::Paired(p)) => {
                    // Paired from the other side while our code showed.
                    let _ = events.send(Event::Paired { name: p.name, summary: String::new() });
                    send_state(&svc);
                }
                Ok(SyncEvent::Synced(r)) => {
                    let _ = events.send(Event::Synced {
                        name: r.peer_name.clone(),
                        summary: summary(&r),
                        incoming: true,
                    });
                    send_state(&svc);
                }
                Ok(SyncEvent::PairingFailed { reason }) => tracing::info!("pairing attempt failed: {reason}"),
                Ok(SyncEvent::InviteClosed { reason }) => {
                    let _ = events.send(Event::InviteClosed(reason));
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => send_state(&svc),
                Err(_) => break,
            },
            r = rx.recv() => {
                let Some(r) = r else { break };
                handle(&svc, &services, r, &events).await;
            }
        }
    }
    svc.shutdown();
}

async fn handle(
    svc: &Arc<SyncService>,
    services: &Services,
    r: Request,
    events: &std_mpsc::Sender<Event>,
) {
    let opts = || SyncOptions::default().with_credentials(svc.allow_credentials());
    match r {
        Request::Refresh => {}
        Request::SyncSoon => {
            svc.request_sync();
            return;
        }
        Request::OpenInvite => {
            let inv = svc.open_invite();
            let _ = events.send(Event::Invite {
                code: inv.display_code(),
                link: inv.link.to_uri(),
            });
        }
        Request::CloseInvite => svc.close_invite(),
        Request::Pair { id, code } => {
            let Some(dev) = svc.discovered().into_iter().find(|d| d.id == id) else {
                let _ = events.send(Event::Failed(
                    "That device is no longer on the network.".into(),
                ));
                return;
            };
            match svc.pair_with_code(&dev, &code, opts()).await {
                Ok((peer, report)) => {
                    let _ = events.send(Event::Paired {
                        name: peer.name,
                        summary: summary(&report),
                    });
                }
                Err(e) => {
                    let _ = events.send(Event::Failed(capitalise(&e.to_string())));
                }
            }
        }
        Request::Sync(id) => {
            let r = tokio::time::timeout(Duration::from_secs(70), svc.sync_with(&id, opts())).await;
            match r {
                Ok(Ok(report)) => {
                    let _ = events.send(Event::Synced {
                        name: report.peer_name.clone(),
                        summary: summary(&report),
                        incoming: false,
                    });
                }
                Ok(Err(e)) => {
                    let _ = events.send(Event::Failed(capitalise(&e.to_string())));
                }
                Err(_) => {
                    let _ =
                        events.send(Event::Failed("The device took too long to answer.".into()));
                }
            }
        }
        Request::Forget(id) => {
            if let Err(e) = svc.forget(&id) {
                let _ = events.send(Event::Failed(capitalise(&e.to_string())));
            }
        }
        Request::ShareSignins(yes) => {
            svc.set_allow_credentials(yes);
            if let Some(l) = &services.library
                && let Err(e) = l.kv_set(SHARE_SIGNINS_KV, if yes { "1" } else { "0" })
            {
                tracing::warn!("save sharing choice: {e}");
            }
        }
    }
    let _ = events.send(Event::State(state(svc)));
}

fn state(svc: &SyncService) -> State {
    let paired = svc.paired_devices();
    let nearby = svc
        .discovered()
        .into_iter()
        .filter(|d| d.pairing_open && !paired.iter().any(|p| p.id == d.id))
        .map(|d: DiscoveredDevice| Device {
            detail: format!("{} · showing a pairing code", platform(d.platform)),
            id: d.id,
            name: d.name,
        })
        .collect();
    let paired = paired
        .into_iter()
        .map(|p: PeerInfo| Device {
            detail: match p.last_sync_at {
                Some(t) => format!("{} · synced {}", platform(p.platform), ago(t)),
                None => format!("{} · not synced yet", platform(p.platform)),
            },
            id: p.id,
            name: p.name,
        })
        .collect();
    State {
        available: true,
        this_name: svc.identity().name.clone(),
        nearby,
        paired,
        share_signins: svc.allow_credentials(),
    }
}

fn platform(p: mp_pairing::Platform) -> &'static str {
    match p {
        mp_pairing::Platform::Windows => "PC",
        mp_pairing::Platform::AndroidTv => "TV",
        mp_pairing::Platform::Other => "Device",
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => format!("{}{}.", f.to_uppercase(), c.as_str().trim_end_matches('.')),
        None => String::new(),
    }
}

/// "just now", "5 min ago", "3 h ago", "2 days ago".
pub fn ago(unix_secs: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let d = now.saturating_sub(unix_secs);
    match d {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", d / 60),
        3600..86400 => format!("{} h ago", d / 3600),
        86400..172800 => "yesterday".into(),
        _ => format!("{} days ago", d / 86400),
    }
}

/// What a sync changed, in a sentence.
pub fn summary(r: &SyncReport) -> String {
    let mut parts = Vec::new();
    if r.settings_changed > 0 {
        parts.push(plural(r.settings_changed, "setting"));
    }
    let addons = r.addons_added.len() + r.addons_removed.len() + r.addons_updated.len();
    if addons > 0 {
        parts.push(plural(addons, "add-on"));
    }
    if r.credentials_changed > 0 {
        parts.push(plural(r.credentials_changed, "sign-in"));
    }
    let lib = r.library.items + r.library.progress + r.library.watched + r.library.removed;
    if lib > 0 {
        parts.push(if lib == 1 {
            "1 library entry".into()
        } else {
            format!("{lib} library entries")
        });
    }
    if parts.is_empty() {
        "Everything was already the same.".into()
    } else {
        format!("Updated {}.", parts.join(", "))
    }
}

fn plural(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries() {
        let mut r = SyncReport::default();
        assert_eq!(summary(&r), "Everything was already the same.");
        r.settings_changed = 2;
        r.addons_added = vec!["a".into()];
        assert_eq!(summary(&r), "Updated 2 settings, 1 add-on.");
        assert_eq!(
            capitalise("the code is not right"),
            "The code is not right."
        );
    }
}
