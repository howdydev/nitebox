//! Three-way merge of flat key/value data.
//!
//! Both devices hold a flat map ([`SyncData`]) of keys such as
//! `settings/playback/seek_step_secs`, `addon/<id>` or
//! `secret/debrid.realdebrid`. After every successful sync each device keeps
//! the *digests* of what the merge produced, per peer (the "base"). Next
//! time, for every key:
//!
//! - both sides equal: keep it;
//! - only one side differs from the base: that side changed it, take it
//!   (this is how removals spread: a key missing on one side and unchanged on
//!   the other is removed);
//! - both changed it differently: the agreed winner's value is taken.
//!
//! Only digests are stored, so the base never holds a credential. The merge
//! is a pure function of (base, initiator, responder, winner), so both
//! devices reach the same result.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

/// Flat synced data: key to JSON value.
pub type SyncData = BTreeMap<String, Value>;

/// Digest of each key's value after the last sync with a peer.
pub type Base = BTreeMap<String, String>;

/// Which side of a sync wins when both changed the same key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    /// The device that started the sync ("Sync now" was pressed there).
    #[default]
    Initiator,
    /// The device that accepted the connection.
    Responder,
}

/// Hex SHA-256 of a value's canonical JSON (object keys sorted, so two
/// devices digest the same value identically whatever their key order).
pub fn digest(v: &Value) -> String {
    let mut buf = Vec::new();
    write_canonical(v, &mut buf);
    hex(&Sha256::digest(&buf))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn write_canonical(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push(b'{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                // Strings serialize infallibly.
                out.extend(serde_json::to_vec(k).unwrap_or_default());
                out.push(b':');
                write_canonical(&map[k], out);
            }
            out.push(b'}');
        }
        Value::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_canonical(item, out);
            }
            out.push(b']');
        }
        other => out.extend(serde_json::to_vec(other).unwrap_or_default()),
    }
}

/// Digests of every key in `data`.
pub fn base_of(data: &SyncData) -> Base {
    data.iter().map(|(k, v)| (k.clone(), digest(v))).collect()
}

/// One digest for a whole base, to check both devices hold the same one.
pub fn base_fingerprint(base: &Base) -> String {
    let mut h = Sha256::new();
    for (k, d) in base {
        h.update(k.as_bytes());
        h.update([0]);
        h.update(d.as_bytes());
        h.update([0]);
    }
    hex(&h.finalize())
}

/// Merge `initiator` and `responder` against `base`.
pub fn merge(base: &Base, initiator: &SyncData, responder: &SyncData, winner: Side) -> SyncData {
    let keys: BTreeSet<&String> = base
        .keys()
        .chain(initiator.keys())
        .chain(responder.keys())
        .collect();
    let mut out = SyncData::new();
    for key in keys {
        let b = base.get(key).map(String::as_str);
        let i = initiator.get(key);
        let r = responder.get(key);
        let di = i.map(digest);
        let dr = r.map(digest);
        let pick = if di == dr {
            i
        } else if di.as_deref() == b {
            r
        } else if dr.as_deref() == b {
            i
        } else {
            match winner {
                Side::Initiator => i,
                Side::Responder => r,
            }
        };
        if let Some(v) = pick {
            out.insert(key.clone(), v.clone());
        }
    }
    out
}

/// What must change locally to turn `local` into `merged`: `None` removes.
pub type Changes = BTreeMap<String, Option<Value>>;

pub fn changes(local: &SyncData, merged: &SyncData) -> Changes {
    let mut out = Changes::new();
    for (k, v) in merged {
        if local.get(k).map(digest) != Some(digest(v)) {
            out.insert(k.clone(), Some(v.clone()));
        }
    }
    for k in local.keys() {
        if !merged.contains_key(k) {
            out.insert(k.clone(), None);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn data(pairs: &[(&str, Value)]) -> SyncData {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn digest_ignores_key_order() {
        let a: Value =
            serde_json::from_str(r#"{"a":1,"b":{"y":2,"x":[1,{"q":1,"p":2}]}}"#).unwrap();
        let b: Value =
            serde_json::from_str(r#"{"b":{"x":[1,{"p":2,"q":1}],"y":2},"a":1}"#).unwrap();
        assert_eq!(digest(&a), digest(&b));
        assert_ne!(digest(&json!([1, 2])), digest(&json!([2, 1])));
    }

    #[test]
    fn no_base_is_a_union_with_winner_on_conflict() {
        let i = data(&[("a", json!(1)), ("both", json!("i"))]);
        let r = data(&[("b", json!(2)), ("both", json!("r"))]);
        let m = merge(&Base::new(), &i, &r, Side::Initiator);
        assert_eq!(
            m,
            data(&[("a", json!(1)), ("b", json!(2)), ("both", json!("i"))])
        );
        let m = merge(&Base::new(), &i, &r, Side::Responder);
        assert_eq!(m["both"], json!("r"));
    }

    #[test]
    fn one_sided_changes_win_and_removals_spread() {
        let common = data(&[("keep", json!(1)), ("edit", json!(1)), ("gone", json!(1))]);
        let base = base_of(&common);
        let i = data(&[("keep", json!(1)), ("edit", json!(1))]); // removed "gone"
        let r = data(&[
            ("keep", json!(1)),
            ("edit", json!(2)),
            ("gone", json!(1)),
            ("new", json!(3)),
        ]);
        // Responder's edit beats an unchanged initiator even though the
        // initiator is the conflict winner.
        let m = merge(&base, &i, &r, Side::Initiator);
        assert_eq!(
            m,
            data(&[("keep", json!(1)), ("edit", json!(2)), ("new", json!(3))])
        );
    }

    #[test]
    fn both_changed_goes_to_winner_and_is_symmetric() {
        let base = base_of(&data(&[("k", json!(0)), ("x", json!(0))]));
        let i = data(&[("k", json!(1))]); // edited k, removed x
        let r = data(&[("k", json!(2)), ("x", json!(5))]); // edited k and x
        let m = merge(&base, &i, &r, Side::Initiator);
        assert_eq!(m["k"], json!(1));
        // x: removed on one side, edited on the other: both changed, winner (initiator) removed it.
        assert!(!m.contains_key("x"));
        // Seen from the other device with roles swapped, the answer is the same.
        assert_eq!(merge(&base, &r, &i, Side::Responder), m);
    }

    #[test]
    fn changes_lists_sets_and_removals() {
        let local = data(&[("a", json!(1)), ("b", json!(1))]);
        let merged = data(&[("a", json!(1)), ("c", json!(2))]);
        let c = changes(&local, &merged);
        assert_eq!(c.len(), 2);
        assert_eq!(c["b"], None);
        assert_eq!(c["c"], Some(json!(2)));
    }

    #[test]
    fn fingerprint_changes_with_content() {
        let a = base_of(&data(&[("a", json!(1))]));
        let b = base_of(&data(&[("a", json!(2))]));
        assert_ne!(base_fingerprint(&a), base_fingerprint(&b));
        assert_eq!(base_fingerprint(&a), base_fingerprint(&a.clone()));
    }
}
