//! What the broker retains, held in memory.
//!
//! Three retained namespaces answer everything the read API needs that
//! Postgres cannot answer:
//!
//! - `config/<gw>/desired`  — what the gateway was told to collect
//! - `config/<gw>/reported` — what it says it is collecting
//! - `_meta/<gw>/health`    — whether it is up, and per-source connectivity
//!
//! **Why health comes from here and not Postgres.** The design's inputs table
//! said per-source connectivity came from `topics.kind = 'meta'`. It does not.
//! `historian::decode::decode_health` stores only the `status` string and
//! discards `sources`, `clock_skew_ms` and `config_revision` — so the stored
//! row cannot say which of a gateway's sources is down, which is exactly what
//! the console shows. The retained message carries all of it, arrives on
//! subscribe with no polling, and is current rather than newest-stored. The
//! stored rows are still used, for one thing only: measuring how far behind
//! the historian is, which needs a stored row by definition.
//!
//! Nothing here is parsed into a typed config. A protocol this build has never
//! heard of must still reach the console intact, so the documents are kept as
//! `Value` and only the few fields the API reads are looked up by name.

use std::collections::BTreeMap;

use serde_json::Value;

/// Which retained document a topic carries, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Retained {
    Desired(String),
    Reported(String),
    Health(String),
}

/// classify decides what a retained topic is, and for which gateway.
///
/// `_meta/` carries more than gateways — the historian and the engine publish
/// their own health there — and the caller sorts that out by which ids appear
/// in `config/`. Returning them all keeps this function about topic shape.
pub fn classify(topic: &str) -> Option<Retained> {
    if let Some(rest) = topic.strip_prefix("config/") {
        return match rest.split_once('/') {
            Some((gw, "desired")) if !gw.is_empty() => Some(Retained::Desired(gw.to_string())),
            Some((gw, "reported")) if !gw.is_empty() => Some(Retained::Reported(gw.to_string())),
            _ => None,
        };
    }
    if let Some(rest) = topic.strip_prefix("_meta/") {
        return match rest.split_once('/') {
            Some((svc, "health")) if !svc.is_empty() => Some(Retained::Health(svc.to_string())),
            _ => None,
        };
    }
    None
}

/// Takes the sealed device passwords out of a configuration. Everything this
/// service shows of one comes from here, and a sealed password is for the
/// runtime alone: whoever had it could have a runtime open it for them.
fn forget_passwords(doc: &mut Value) {
    for list in ["sources", "destinations"] {
        let entries = doc.get_mut(list).and_then(Value::as_array_mut);
        for settings in entries
            .into_iter()
            .flatten()
            .filter_map(Value::as_object_mut)
            .flat_map(|e| e.values_mut())
            .filter_map(Value::as_object_mut)
        {
            settings.remove("password_sealed");
        }
    }
}

/// The latest retained document per gateway, per namespace.
#[derive(Debug, Default, Clone)]
pub struct Cache {
    pub desired: BTreeMap<String, Value>,
    pub reported: BTreeMap<String, Value>,
    pub health: BTreeMap<String, Value>,
}

impl Cache {
    /// apply folds one retained message in, and reports whether it changed
    /// anything this service holds.
    ///
    /// An empty payload is a retained message being cleared, which in MQTT is
    /// how a publisher withdraws one. Treating it as a malformed document
    /// would leave the API serving a gateway's configuration after the
    /// configuration was deliberately removed, so it removes the entry.
    /// Unparseable bytes are a different thing and are dropped: the previous
    /// good document stays, because showing the last thing that made sense
    /// beats showing nothing.
    pub fn apply(&mut self, topic: &str, payload: &[u8]) -> bool {
        let Some(what) = classify(topic) else {
            return false;
        };
        let (map, key) = match what {
            Retained::Desired(gw) => (&mut self.desired, gw),
            Retained::Reported(gw) => (&mut self.reported, gw),
            Retained::Health(gw) => (&mut self.health, gw),
        };
        if payload.is_empty() {
            return map.remove(&key).is_some();
        }
        match serde_json::from_slice::<Value>(payload) {
            Ok(mut doc) => {
                forget_passwords(&mut doc);
                let changed = map.get(&key) != Some(&doc);
                map.insert(key, doc);
                changed
            }
            Err(_) => false,
        }
    }

    /// Every gateway id seen in either configuration namespace.
    ///
    /// Deliberately not taken from `_meta/`: the historian and the modelling
    /// engine publish health there too, and neither is a gateway. A gateway
    /// that has health but no configuration at all is not something this API
    /// can describe, and inventing a row for it would put a service in the
    /// gateway list. The program that sends is configured the same way and
    /// reads no device.
    pub fn gateway_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .desired
            .keys()
            .chain(self.reported.keys())
            .filter(|id| *id != crate::integrations::EGRESS)
            .cloned()
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }
}

/// The filters the service subscribes to. Retained messages arrive on
/// subscribe, so there is nothing to poll.
pub const FILTERS: [&str; 3] = ["config/+/desired", "config/+/reported", "_meta/+/health"];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classify_sorts_the_three_namespaces_and_rejects_the_rest() {
        assert_eq!(
            classify("config/gw_lab_1/desired"),
            Some(Retained::Desired("gw_lab_1".into()))
        );
        assert_eq!(
            classify("config/gw_lab_1/reported"),
            Some(Retained::Reported("gw_lab_1".into()))
        );
        assert_eq!(
            classify("_meta/gw_lab_1/health"),
            Some(Retained::Health("gw_lab_1".into()))
        );
        for other in [
            "raw/gw_lab_1/rig_plc/ns=2;s=X",
            "demo/lab/assembly/line1/state/mode",
            "_meta/gw_lab_1/metrics",
            "config/gw_lab_1",
            "config//desired",
            "config/gw_lab_1/desired/extra",
            "_meta//health",
        ] {
            assert_eq!(
                classify(other),
                None,
                "{other} should not be retained state"
            );
        }
    }

    /// A cleared retained message withdraws the configuration. Keeping the old
    /// document would have the API serving a gateway's tags after someone
    /// deliberately removed them.
    #[test]
    fn an_empty_payload_withdraws_the_document() {
        let mut c = Cache::default();
        c.apply("config/gw/desired", br#"{"revision":4}"#);
        assert!(c.desired.contains_key("gw"));

        assert!(c.apply("config/gw/desired", b""));
        assert!(
            !c.desired.contains_key("gw"),
            "an empty retained payload is how MQTT clears a retained message; \
             the document must go, not persist"
        );
        assert!(
            !c.apply("config/gw/desired", b""),
            "clearing what is already clear changed nothing"
        );
    }

    /// Bytes that are not JSON are a publisher's bug, not an instruction. The
    /// last document that parsed is more useful than an empty panel.
    #[test]
    fn unparseable_bytes_leave_the_previous_document_alone() {
        let mut c = Cache::default();
        c.apply("config/gw/desired", br#"{"revision":4}"#);
        assert!(!c.apply("config/gw/desired", b"{not json"));
        assert_eq!(c.desired["gw"], json!({"revision": 4}));
    }

    /// The historian and the engine publish health too. Neither is a gateway,
    /// and listing them as gateways would put services in the device list.
    #[test]
    fn services_that_publish_health_are_not_gateways() {
        let mut c = Cache::default();
        c.apply("_meta/historian/health", br#"{"status":"online"}"#);
        c.apply("_meta/modelling/health", br#"{"status":"online"}"#);
        c.apply("_meta/gw_lab_1/health", br#"{"status":"online"}"#);
        c.apply("config/gw_lab_1/desired", br#"{"revision":1}"#);

        assert_eq!(
            c.gateway_ids(),
            vec!["gw_lab_1".to_string()],
            "only ids seen in config/ are gateways; health alone is published \
             by the historian and the engine as well"
        );
    }

    /// A gateway known only by what it reports still appears. It is collecting
    /// without a desired configuration on the broker, which is a state the
    /// console has to be able to show, not one to hide.
    #[test]
    fn a_gateway_known_only_from_reported_still_appears() {
        let mut c = Cache::default();
        c.apply("config/gw_orphan/reported", br#"{"revision":9}"#);
        assert_eq!(c.gateway_ids(), vec!["gw_orphan".to_string()]);
    }
}
