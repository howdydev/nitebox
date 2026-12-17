//! Discord Rich Presence: "Watching <title>" on the user's Discord profile
//! while something plays. Off unless turned on in Settings > Integrations.
//!
//! Talks to the Discord desktop app over its local IPC pipe on a thread of
//! its own, so a missing or slow Discord never holds up the UI. Updates are
//! coalesced (Discord rate-limits them) and only sent when what is shown
//! changes: another title, pause / resume, or a seek.

use discord_rich_presence::activity::{
    Activity, ActivityType, Assets, StatusDisplayType, Timestamps,
};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// What is playing.
#[derive(Debug, Clone, PartialEq)]
pub struct Presence {
    pub title: String,
    /// "S1 E2 · Title" for an episode, empty for a film.
    pub line: String,
    pub paused: bool,
    pub position: f64,
    pub duration: f64,
}

struct Want {
    client_id: String,
    presence: Option<Presence>,
}

/// The handle the UI thread keeps.
pub struct Discord {
    tx: Sender<Want>,
    /// What was last sent, and when (to tell a seek from playback).
    sent: Option<(String, Option<Presence>, Instant)>,
}

/// A seek further than this from where playback should be is shown.
const SEEK_SLACK: f64 = 3.0;
/// Discord allows about 5 updates per 20 s.
const MIN_GAP: Duration = Duration::from_secs(4);
const RETRY: Duration = Duration::from_secs(20);

impl Discord {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<Want>();
        let spawned = std::thread::Builder::new()
            .name("discord".into())
            .spawn(move || run(rx));
        if let Err(e) = spawned {
            tracing::warn!("discord thread: {e}");
        }
        Self { tx, sent: None }
    }

    /// Show `presence` (None clears it). `client_id` None (no Discord
    /// application) or `enabled` false clears it too.
    pub fn update(&mut self, enabled: bool, client_id: Option<&str>, presence: Option<Presence>) {
        let (id, presence) = match client_id.filter(|_| enabled) {
            Some(id) => (id.to_owned(), presence),
            None => (String::new(), None),
        };
        if let Some((old_id, old, at)) = &self.sent
            && *old_id == id
            && !changed(old.as_ref(), presence.as_ref(), at.elapsed().as_secs_f64())
        {
            return;
        }
        self.sent = Some((id.clone(), presence.clone(), Instant::now()));
        let _ = self.tx.send(Want {
            client_id: id,
            presence,
        });
    }
}

/// Whether `new` looks different from `old` shown `elapsed` seconds ago.
fn changed(old: Option<&Presence>, new: Option<&Presence>, elapsed: f64) -> bool {
    match (old, new) {
        (None, None) => false,
        (Some(a), Some(b)) => {
            if a.title != b.title || a.line != b.line || a.paused != b.paused {
                return true;
            }
            if (a.duration - b.duration).abs() > SEEK_SLACK {
                return true;
            }
            let expected = if a.paused {
                a.position
            } else {
                a.position + elapsed
            };
            (b.position - expected).abs() > SEEK_SLACK
        }
        _ => true,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn activity(p: &Presence) -> Activity<'_> {
    let state = match (p.paused, p.line.is_empty()) {
        (true, true) => "Paused".to_owned(),
        (true, false) => format!("Paused · {}", p.line),
        (false, _) => p.line.clone(),
    };
    let mut a = Activity::new()
        .activity_type(ActivityType::Watching)
        .status_display_type(StatusDisplayType::Details)
        .details(p.title.clone())
        .assets(Assets::new().large_image("nitebox").large_text("Nitebox"));
    if !state.is_empty() {
        a = a.state(state);
    }
    if !p.paused && p.duration > 0.0 {
        let start = now_ms() - (p.position * 1000.0) as i64;
        let end = start + (p.duration * 1000.0) as i64;
        a = a.timestamps(Timestamps::new().start(start).end(end));
    }
    a
}

fn run(rx: mpsc::Receiver<Want>) {
    let mut client: Option<(String, DiscordIpcClient)> = None;
    let mut want: Option<Want> = None;
    let mut dirty = false;
    let mut last_sent = Instant::now() - MIN_GAP;
    let mut retry_at = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(w) => {
                want = Some(w);
                dirty = true;
                // Take the newest of a burst.
                while let Ok(w) = rx.try_recv() {
                    want = Some(w);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let now = Instant::now();
        if !dirty || now < last_sent + MIN_GAP {
            continue;
        }
        let Some(w) = want.as_ref() else { continue };
        let Some(p) = w.presence.as_ref() else {
            // Closing the connection clears what Discord shows.
            if let Some((_, mut c)) = client.take() {
                let _ = c.clear_activity();
                let _ = c.close();
            }
            dirty = false;
            continue;
        };
        if now < retry_at {
            continue;
        }
        if client.as_ref().is_some_and(|(id, _)| *id != w.client_id)
            && let Some((_, mut c)) = client.take()
        {
            let _ = c.close();
        }
        if client.is_none() {
            let mut c = DiscordIpcClient::new(&w.client_id);
            match c.connect() {
                Ok(()) => client = Some((w.client_id.clone(), c)),
                Err(e) => {
                    // Usually: Discord isn't running.
                    tracing::debug!("discord: {e}");
                    retry_at = now + RETRY;
                    continue;
                }
            }
        }
        if let Some((_, c)) = client.as_mut() {
            match c.set_activity(activity(p)) {
                Ok(()) => {
                    dirty = false;
                    last_sent = now;
                }
                Err(e) => {
                    tracing::debug!("discord: {e}");
                    let _ = c.close();
                    client = None;
                    retry_at = now + Duration::from_secs(5);
                }
            }
        }
    }
    if let Some((_, mut c)) = client {
        let _ = c.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(title: &str, paused: bool, position: f64) -> Presence {
        Presence {
            title: title.into(),
            line: String::new(),
            paused,
            position,
            duration: 3600.0,
        }
    }

    #[test]
    fn only_real_changes_are_sent() {
        let a = p("Sintel", false, 100.0);
        assert!(!changed(Some(&a), Some(&p("Sintel", false, 110.0)), 10.0));
        assert!(
            changed(Some(&a), Some(&p("Sintel", false, 300.0)), 10.0),
            "seek"
        );
        assert!(
            changed(Some(&a), Some(&p("Sintel", true, 110.0)), 10.0),
            "pause"
        );
        assert!(changed(
            Some(&a),
            Some(&p("Tears of Steel", false, 0.0)),
            1.0
        ));
        assert!(changed(Some(&a), None, 1.0));
        assert!(!changed(None, None, 1.0));
        let paused = p("Sintel", true, 100.0);
        assert!(!changed(
            Some(&paused),
            Some(&p("Sintel", true, 100.0)),
            60.0
        ));
    }

    #[test]
    fn paused_has_no_time_bar() {
        let v = serde_json::to_value(activity(&p("Sintel", true, 5.0))).unwrap();
        assert_eq!(v["state"], "Paused");
        assert!(v.get("timestamps").is_none_or(|t| t.is_null()));
        let v = serde_json::to_value(activity(&p("Sintel", false, 5.0))).unwrap();
        assert!(
            v["timestamps"]["end"].as_i64().unwrap() > v["timestamps"]["start"].as_i64().unwrap()
        );
    }
}
