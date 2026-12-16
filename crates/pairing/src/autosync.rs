//! Background sync with paired devices.
//!
//! Once started with [`SyncService::start_auto_sync`], this device syncs
//! with every paired device it can reach:
//!
//! - shortly after start (app launch),
//! - when a paired device shows up on the network (mDNS),
//! - when the app asks, with [`SyncService::request_sync`] (call it when
//!   playback stops, after adding to My List, and so on; calls within a
//!   few seconds are combined),
//! - and every [`AutoSyncConfig::interval`].
//!
//! Unreachable devices (switched off, elsewhere) are skipped quietly. A sync
//! that changed anything here is announced with [`SyncEvent::Synced`].

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, broadcast};

use crate::data::Section;
use crate::service::{Inner, SyncOptions, SyncService};
use crate::{Error, SyncEvent};

pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Requests within this time are combined into one sync.
const DEBOUNCE: Duration = Duration::from_secs(3);
/// A timed sync skips a device synced this recently.
const MIN_GAP: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoSyncConfig {
    pub interval: Duration,
    /// Wait this long after start before the first sync.
    pub start_delay: Duration,
    /// What to sync. Sign-ins are added when this device allows them.
    pub sections: Vec<Section>,
}

impl Default for AutoSyncConfig {
    fn default() -> Self {
        Self {
            interval: DEFAULT_INTERVAL,
            start_delay: Duration::from_secs(2),
            sections: SyncOptions::default().sections,
        }
    }
}

#[derive(Default)]
pub(crate) struct AutoState {
    wake: Notify,
    task: Mutex<Option<tokio::task::AbortHandle>>,
    last: Mutex<HashMap<String, Instant>>,
}

impl SyncService {
    /// Sync with paired devices in the background from now on (see the
    /// module docs). Replaces any earlier auto sync. Needs a Tokio runtime.
    pub fn start_auto_sync(&self, config: AutoSyncConfig) {
        self.stop_auto_sync();
        let weak = Arc::downgrade(&self.inner);
        let events = self.inner.events.subscribe();
        let task = tokio::spawn(run(weak, events, config));
        *lock(&self.inner.auto.task) = Some(task.abort_handle());
    }

    pub fn stop_auto_sync(&self) {
        if let Some(t) = lock(&self.inner.auto.task).take() {
            t.abort();
        }
    }

    /// Ask for a background sync soon (e.g. playback stopped). Does nothing
    /// unless auto sync is running.
    pub fn request_sync(&self) {
        self.inner.auto.wake.notify_one();
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

async fn run(
    weak: Weak<Inner>,
    mut events: broadcast::Receiver<SyncEvent>,
    config: AutoSyncConfig,
) {
    tokio::time::sleep(config.start_delay).await;
    let mut only: Option<Vec<String>> = None;
    let mut force = true;
    loop {
        let Some(inner) = weak.upgrade() else { return };
        round(&inner, &config, only.take(), force).await;
        let seen: HashSet<String> = present(&inner);
        force = true;
        tokio::select! {
            _ = tokio::time::sleep(config.interval) => force = false,
            _ = inner.auto.wake.notified() => tokio::time::sleep(DEBOUNCE).await,
            next = wait_for_new_device(&inner, &mut events, &seen) => match next {
                Some(ids) => only = Some(ids),
                None => return,
            },
        }
    }
}

/// Paired devices currently seen on the network.
fn present(inner: &Inner) -> HashSet<String> {
    let paired: HashSet<String> = inner.paired_list().into_iter().map(|p| p.id).collect();
    inner
        .discovered_list()
        .into_iter()
        .map(|d| d.id)
        .filter(|id| paired.contains(id))
        .collect()
}

/// Wait until a paired device appears that wasn't there before. `None` when
/// the service is gone.
async fn wait_for_new_device(
    inner: &Inner,
    events: &mut broadcast::Receiver<SyncEvent>,
    seen: &HashSet<String>,
) -> Option<Vec<String>> {
    loop {
        match events.recv().await {
            Ok(SyncEvent::DevicesChanged)
            | Ok(SyncEvent::Paired(_))
            | Err(broadcast::error::RecvError::Lagged(_)) => {
                let new: Vec<String> = present(inner).difference(seen).cloned().collect();
                if !new.is_empty() {
                    // Give its listener a moment.
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    return Some(new);
                }
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Closed) => return None,
        }
    }
}

async fn round(
    inner: &Arc<Inner>,
    config: &AutoSyncConfig,
    only: Option<Vec<String>>,
    force: bool,
) {
    let mut opts = SyncOptions {
        sections: config.sections.clone(),
        ..SyncOptions::default()
    };
    opts.sections.retain(|s| *s != Section::Credentials);
    if inner.credentials_allowed() {
        opts.sections.push(Section::Credentials);
    }
    for peer in inner.paired_list() {
        if only.as_ref().is_some_and(|ids| !ids.contains(&peer.id)) {
            continue;
        }
        let recent = lock(&inner.auto.last)
            .get(&peer.id)
            .is_some_and(|t| t.elapsed() < MIN_GAP);
        if recent && !force {
            continue;
        }
        match inner.resync(&peer.id, opts.clone()).await {
            Ok(report) => {
                lock(&inner.auto.last).insert(peer.id.clone(), Instant::now());
                tracing::debug!(peer = %peer.name, ?report, "background sync");
                if report.changed_anything() {
                    let _ = inner.events.send(SyncEvent::Synced(report));
                }
            }
            Err(Error::Unreachable | Error::Io(_) | Error::Timeout) => {
                tracing::debug!(peer = %peer.name, "not reachable for background sync");
            }
            Err(e) => tracing::info!(peer = %peer.name, error = %e, "background sync failed"),
        }
    }
}
