//! The exchange after the encrypted channel is up.
//!
//! ```text
//! responder -> Welcome  { device }
//! initiator -> Request  { device, sections, winner, base fingerprints, settings version }
//! responder -> Agreed   { sections, sections whose bases match }
//! initiator -> Data     { initiator's data for the agreed sections, its library }
//! responder:   merges, applies its own changes, joins the library
//! responder -> Merged   { merged data, its library if it differs }
//! initiator:   joins the library
//! initiator:   applies its changes, stores the new base
//! initiator -> Done
//! responder:   stores the new base (the caller of [`run_responder`])
//! responder -> Done
//! initiator:   stores the new base
//! ```
//!
//! Only the responder merges, and both store the digests of the same
//! merged data, so the next sync (started from either side) has a common
//! base. If the bases differ anyway (a sync died half way), they are
//! ignored and the sync falls back to a union.

use std::collections::BTreeMap;

use mp_library::{LibraryState, MergeStats};
use mp_settings::Settings;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::Error;
use crate::data::{
    ADDON_ORDER_KEY, ADDON_PREFIX, SECRET_PREFIX, Section, SyncSource, normalize_order, section_of,
    settings_to_data, syncable_accounts,
};
use crate::identity::Platform;
use crate::merge::{Base, Changes, Side, SyncData, base_fingerprint, base_of, changes, merge};
use crate::wire::Channel;

/// Who a device says it is (its key is proven by the handshake).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceHello {
    pub name: String,
    pub platform: Platform,
    /// Port it accepts syncs on.
    pub port: u16,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Msg {
    Welcome {
        device: DeviceHello,
    },
    Request {
        device: DeviceHello,
        sections: Vec<Section>,
        winner: Side,
        bases: BTreeMap<Section, String>,
        settings_version: u32,
    },
    Agreed {
        sections: Vec<Section>,
        bases_match: Vec<Section>,
    },
    Data {
        data: SyncData,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        library: Option<LibraryState>,
    },
    Merged {
        data: SyncData,
        /// The responder's library after merging; left out when it equals
        /// what the initiator sent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        library: Option<LibraryState>,
    },
    Done,
    Error {
        message: String,
    },
}

/// What a sync changed on this device.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SyncReport {
    pub peer_id: String,
    pub peer_name: String,
    pub sections: Vec<Section>,
    /// False when there was no shared history and data was combined.
    pub had_base: bool,
    pub settings_changed: usize,
    pub addons_added: Vec<String>,
    pub addons_removed: Vec<String>,
    pub addons_updated: Vec<String>,
    pub order_changed: bool,
    pub credentials_changed: usize,
    /// Library records changed here.
    pub library: MergeStats,
}

impl SyncReport {
    fn fill(&mut self, ch: &Changes, local: &SyncData) {
        for (k, v) in ch {
            if k.starts_with("settings/") {
                self.settings_changed += 1;
            } else if k == ADDON_ORDER_KEY {
                self.order_changed = true;
            } else if let Some(id) = k.strip_prefix("addon/") {
                let list = match (local.contains_key(k), v.is_some()) {
                    (false, _) => &mut self.addons_added,
                    (true, false) => &mut self.addons_removed,
                    (true, true) => &mut self.addons_updated,
                };
                list.push(id.to_owned());
            } else if k.starts_with(SECRET_PREFIX) {
                self.credentials_changed += 1;
            }
        }
    }

    pub fn changed_anything(&self) -> bool {
        self.settings_changed > 0
            || !self.addons_added.is_empty()
            || !self.addons_removed.is_empty()
            || !self.addons_updated.is_empty()
            || self.order_changed
            || self.credentials_changed > 0
            || !self.library.is_empty()
    }
}

/// Keep only keys a peer may send for `sections`.
pub fn sanitize(data: SyncData, sections: &[Section]) -> SyncData {
    let secret_keys: Vec<String> = syncable_accounts()
        .map(|a| format!("{SECRET_PREFIX}{}", a.key()))
        .collect();
    data.into_iter()
        .filter(|(k, v)| match Section::of(k) {
            Some(s) if !sections.contains(&s) => false,
            Some(Section::Credentials) => secret_keys.contains(k) && v.is_string(),
            Some(Section::Addons) if k == ADDON_ORDER_KEY => v.is_array(),
            Some(Section::Settings) => !crate::data::LOCAL_ONLY_SETTINGS.contains(&k.as_str()),
            Some(_) => true,
            None => false,
        })
        .collect()
}

/// The base for a section when there's no shared one: for settings, the
/// defaults (so a setting left at its default on one device doesn't
/// override a change on the other); otherwise nothing.
pub fn fallback_base(section: Section) -> Base {
    match section {
        Section::Settings => base_of(&settings_to_data(&Settings::default())),
        _ => Base::new(),
    }
}

fn split_bases(merged: &SyncData, sections: &[Section]) -> BTreeMap<Section, Base> {
    sections
        .iter()
        .map(|s| (*s, base_of(&section_of(merged, *s))))
        .collect()
}

fn order_of(data: &SyncData) -> Vec<String> {
    data.get(ADDON_ORDER_KEY)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Make the merged order list exactly the merged add-ons: the merged order
/// first, then add-ons it lacks in the order either device had them. The
/// stored base then matches what both devices end up with.
fn tidy_order(merged: &mut SyncData, a: &SyncData, b: &SyncData) {
    let mut present: Vec<String> = merged
        .keys()
        .filter_map(|k| k.strip_prefix(ADDON_PREFIX).map(str::to_owned))
        .collect();
    present.sort();
    let mut wanted = order_of(merged);
    wanted.extend(order_of(a));
    wanted.extend(order_of(b));
    let order = normalize_order(&wanted, &present);
    merged.insert(
        ADDON_ORDER_KEY.into(),
        Value::Array(order.into_iter().map(Value::String).collect()),
    );
}

async fn expect<S: AsyncRead + AsyncWrite + Unpin>(ch: &mut Channel<S>) -> Result<Msg, Error> {
    match ch.recv::<Msg>().await? {
        Msg::Error { message } => Err(Error::Refused(message)),
        m => Ok(m),
    }
}

fn unexpected(m: &Msg) -> Error {
    Error::Protocol(
        format!("unexpected message {m:?}")
            .chars()
            .take(120)
            .collect(),
    )
}

/// Initiator: everything after the handshake. `bases(section)` reads the
/// stored base for this peer. Returns the report and the new bases.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_initiator<S: AsyncRead + AsyncWrite + Unpin>(
    ch: &mut Channel<S>,
    source: &dyn SyncSource,
    me_id: &str,
    me: DeviceHello,
    wanted: &[Section],
    winner: Side,
    bases: impl Fn(Section) -> Option<Base>,
) -> Result<(DeviceHello, SyncReport, BTreeMap<Section, Base>), Error> {
    let peer = match expect(ch).await? {
        Msg::Welcome { device } => device,
        m => return Err(unexpected(&m)),
    };
    let fps = wanted
        .iter()
        .filter(|s| **s != Section::Library)
        .filter_map(|s| bases(*s).map(|b| (*s, base_fingerprint(&b))))
        .collect();
    ch.send(&Msg::Request {
        device: me,
        sections: wanted.to_vec(),
        winner,
        bases: fps,
        settings_version: source.settings_version(),
    })
    .await?;
    let (sections, bases_match) = match expect(ch).await? {
        Msg::Agreed {
            sections,
            bases_match,
        } => (sections, bases_match),
        m => return Err(unexpected(&m)),
    };
    // Never more than we asked for.
    let sections: Vec<Section> = sections
        .into_iter()
        .filter(|s| wanted.contains(s))
        .collect();
    let local = source.export(&sections).map_err(Error::Source)?;
    let library = if sections.contains(&Section::Library) {
        source.library_state(me_id).map_err(Error::Source)?
    } else {
        None
    };
    ch.send(&Msg::Data {
        data: local.clone(),
        library,
    })
    .await?;
    let (merged, their_library) = match expect(ch).await? {
        Msg::Merged { data, library } => (sanitize(data, &sections), library),
        m => return Err(unexpected(&m)),
    };
    let mut library_stats = MergeStats::default();
    if let Some(lib) = their_library.filter(|_| sections.contains(&Section::Library)) {
        library_stats = source.merge_library(&lib, me_id).map_err(Error::Source)?;
    }
    let ch_local = changes(&local, &merged);
    source.apply(&ch_local).map_err(Error::Source)?;
    let mut report = SyncReport {
        peer_name: peer.name.clone(),
        had_base: !bases_match.is_empty(),
        sections: sections.clone(),
        ..Default::default()
    };
    report.fill(&ch_local, &local);
    report.library = library_stats;
    let new_bases = split_bases(&merged, &sections);
    ch.send(&Msg::Done).await?;
    // The responder confirms once it has stored its side.
    match expect(ch).await? {
        Msg::Done => {}
        m => return Err(unexpected(&m)),
    }
    Ok((peer, report, new_bases))
}

/// Responder's policy for one connection.
pub(crate) struct ResponderPolicy {
    pub allowed: Vec<Section>,
}

/// Responder: everything after the handshake. The caller stores the new
/// bases and then sends the final [`Msg::Done`].
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_responder<S: AsyncRead + AsyncWrite + Unpin>(
    ch: &mut Channel<S>,
    source: &dyn SyncSource,
    me_id: &str,
    me: DeviceHello,
    policy: &ResponderPolicy,
    bases: impl Fn(Section) -> Option<Base>,
    // Called once the peer has introduced itself (pairing stores it here).
    on_peer: impl FnOnce(&DeviceHello) -> Result<(), Error>,
) -> Result<(DeviceHello, SyncReport, BTreeMap<Section, Base>), Error> {
    ch.send(&Msg::Welcome { device: me }).await?;
    let (peer, wanted, winner, fps, version) = match expect(ch).await? {
        Msg::Request {
            device,
            sections,
            winner,
            bases,
            settings_version,
        } => (device, sections, winner, bases, settings_version),
        m => return Err(unexpected(&m)),
    };
    on_peer(&peer)?;
    let mut sections: Vec<Section> = Section::ALL
        .into_iter()
        .filter(|s| wanted.contains(s) && policy.allowed.contains(s))
        .collect();
    if version != source.settings_version() {
        tracing::info!(
            theirs = version,
            ours = source.settings_version(),
            "settings versions differ; not syncing settings"
        );
        sections.retain(|s| *s != Section::Settings);
    }
    let mut base = Base::new();
    let mut bases_match = Vec::new();
    for s in &sections {
        match (bases(*s), fps.get(s)) {
            (Some(b), Some(fp)) if base_fingerprint(&b) == *fp => {
                base.extend(b);
                bases_match.push(*s);
            }
            _ => base.extend(fallback_base(*s)),
        }
    }
    ch.send(&Msg::Agreed {
        sections: sections.clone(),
        bases_match: bases_match.clone(),
    })
    .await?;
    let (theirs, their_library) = match expect(ch).await? {
        Msg::Data { data, library } => (sanitize(data, &sections), library),
        m => return Err(unexpected(&m)),
    };
    let local = source.export(&sections).map_err(Error::Source)?;
    let mut merged = merge(&base, &theirs, &local, winner);
    if sections.contains(&Section::Addons) {
        tidy_order(&mut merged, &theirs, &local);
    }
    let ch_local = changes(&local, &merged);
    if let Err(e) = source.apply(&ch_local) {
        let _ = ch
            .send(&Msg::Error {
                message: "the other device could not save the changes".into(),
            })
            .await;
        return Err(Error::Source(e));
    }
    // The library is a CRDT: join theirs into ours, send ours back.
    let mut library_stats = MergeStats::default();
    let mut library_back = None;
    if sections.contains(&Section::Library) {
        if let Some(lib) = &their_library {
            library_stats = source.merge_library(lib, me_id).map_err(Error::Source)?;
        }
        library_back = source
            .library_state(me_id)
            .map_err(Error::Source)?
            .filter(|ours| {
                their_library.as_ref().map(LibraryState::normalized) != Some(ours.normalized())
            });
    }
    ch.send(&Msg::Merged {
        data: merged.clone(),
        library: library_back,
    })
    .await?;
    match expect(ch).await? {
        Msg::Done => {}
        m => return Err(unexpected(&m)),
    }
    let mut report = SyncReport {
        peer_name: peer.name.clone(),
        had_base: !bases_match.is_empty(),
        sections: sections.clone(),
        ..Default::default()
    };
    report.fill(&ch_local, &local);
    report.library = library_stats;
    Ok((peer, report, split_bases(&merged, &sections)))
}
