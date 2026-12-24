//! Staleness from gateway health.
//!
//! A value that has stopped arriving looks identical to one that has not
//! changed, so when a gateway goes away, or one of its sources does, every
//! attribute it feeds is marked `stale` and republished; on recovery it is
//! marked `good` again. Subscribers see staleness rather than silence.
//!
//! Staleness is per source: an `online` gateway with one disconnected source
//! stales only that source's attributes. Health carries two independent
//! signals — the gateway's `status` and each source's `connected` flag — and an
//! attribute is stale if either says so.

use std::collections::{HashMap, HashSet};

use contracts::health::{Health, HealthStatus};

use crate::model::{AttrId, Attribute, GatewayId, SourceId};
use crate::transform::Quality;

/// What health has said so far, and which attributes it applies to.
///
/// Sources are keyed with their gateway: source ids are only unique within a
/// gateway (`raw/<gateway>/<source>/…`), so a bare `SourceId` set would let one
/// gateway's dead source stale another's.
#[derive(Debug, Default)]
pub struct StaleState {
    /// Gateways whose last health message said `offline`.
    offline_gateways: HashSet<GatewayId>,
    /// Sources an online gateway last reported as not connected, or did not
    /// report: it is no longer collecting those.
    offline_sources: HashSet<(GatewayId, SourceId)>,
    /// Every attribute, grouped by the gateway that feeds it.
    by_gateway: HashMap<GatewayId, Vec<(AttrId, SourceId)>>,
}

impl StaleState {
    /// Index the model's attributes. Everything starts `good`: no health has
    /// been seen, and absence of a message is not evidence of an outage.
    pub fn new(attrs: &[Attribute]) -> Self {
        let mut by_gateway: HashMap<GatewayId, Vec<(AttrId, SourceId)>> = HashMap::new();
        for a in attrs {
            by_gateway
                .entry(a.gateway_id())
                .or_default()
                .push((a.id, a.source_id()));
        }
        Self {
            by_gateway,
            ..Self::default()
        }
    }

    fn is_stale(&self, gw: &GatewayId, src: &SourceId) -> bool {
        self.offline_gateways.contains(gw)
            || self.offline_sources.contains(&(gw.clone(), src.clone()))
    }

    /// The quality health currently implies for an attribute.
    pub fn quality(&self, attr: &Attribute) -> Quality {
        if self.is_stale(&attr.gateway_id(), &attr.source_id()) {
            Quality::Stale
        } else {
            Quality::Good
        }
    }

    fn stale_set(&self, gw: &GatewayId) -> HashSet<AttrId> {
        self.by_gateway
            .get(gw)
            .into_iter()
            .flatten()
            .filter(|(_, src)| self.is_stale(gw, src))
            .map(|(id, _)| *id)
            .collect()
    }
}

/// Apply one health message from `gw`, returning the attributes whose quality
/// changed and only those, in id order, so the caller republishes exactly them.
///
/// An `offline` message is about every source. An `online` one is about each: a
/// gateway reports all it collects, so one it leaves out was turned off or
/// deleted, and its last value is one nobody will update. That is stale until
/// the source is reported connected again.
pub fn on_health(state: &mut StaleState, gw: &GatewayId, health: &Health) -> Vec<AttrId> {
    let before = state.stale_set(gw);

    match health.status {
        HealthStatus::Offline => {
            state.offline_gateways.insert(gw.clone());
        }
        HealthStatus::Online => {
            state.offline_gateways.remove(gw);
            for (_, src) in state.by_gateway.get(gw).into_iter().flatten() {
                let key = (gw.clone(), src.clone());
                if health.sources.get(&src.0).is_some_and(|h| h.connected) {
                    state.offline_sources.remove(&key);
                } else {
                    state.offline_sources.insert(key);
                }
            }
        }
    }

    let after = state.stale_set(gw);
    let mut changed: Vec<AttrId> = before.symmetric_difference(&after).copied().collect();
    changed.sort();
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AttrKind, Transform};

    fn attr(id: u32, gw: &str, src: &str) -> Attribute {
        Attribute {
            id: AttrId(id),
            path: format!("site/state/a{id}"),
            raw_topic: format!("raw/{gw}/{src}/n{id}"),
            gateway: gw.into(),
            source: src.into(),
            kind: AttrKind::Integer,
            transform: Transform::None,
            unit: None,
        }
    }

    fn health(json: serde_json::Value) -> Health {
        serde_json::from_value(json).expect("health")
    }

    fn msg(status: &str, sources: &[(&str, bool)]) -> Health {
        let map: serde_json::Map<String, serde_json::Value> = sources
            .iter()
            .map(|(s, c)| {
                (
                    s.to_string(),
                    serde_json::json!({"connected": c, "since": "2026-01-01T00:00:00Z"}),
                )
            })
            .collect();
        health(serde_json::json!({
            "status": status, "ts": "2026-01-01T00:00:00Z", "version": "1", "sources": map
        }))
    }

    /// Two sources on gw1, one on gw2 (which reuses source name "s1").
    fn model() -> Vec<Attribute> {
        vec![
            attr(1, "gw1", "s1"),
            attr(2, "gw1", "s1"),
            attr(3, "gw1", "s2"),
            attr(4, "gw2", "s1"),
        ]
    }

    fn gw1() -> GatewayId {
        GatewayId("gw1".into())
    }

    #[test]
    fn a_gateway_going_offline_marks_every_attribute_it_sources() {
        let mut st = StaleState::new(&model());
        // Offline with NO source detail: only the gateway-level path can act.
        let changed = on_health(&mut st, &gw1(), &msg("offline", &[]));
        assert_eq!(changed, vec![AttrId(1), AttrId(2), AttrId(3)]);
        assert_eq!(st.quality(&model()[0]), Quality::Stale);
        // gw2 shares a source name but is another gateway.
        assert_eq!(st.quality(&model()[3]), Quality::Good);
    }

    #[test]
    fn one_disconnected_source_on_an_online_gateway_marks_only_that_sources_attributes() {
        let mut st = StaleState::new(&model());
        // Online, so only the source-level path can act.
        let changed = on_health(
            &mut st,
            &gw1(),
            &msg("online", &[("s1", false), ("s2", true)]),
        );
        assert_eq!(changed, vec![AttrId(1), AttrId(2)]);
        assert_eq!(st.quality(&model()[2]), Quality::Good);
        assert_eq!(st.quality(&model()[3]), Quality::Good);
    }

    #[test]
    fn recovery_marks_them_good_again() {
        let mut st = StaleState::new(&model());
        on_health(&mut st, &gw1(), &msg("offline", &[]));
        let changed = on_health(
            &mut st,
            &gw1(),
            &msg("online", &[("s1", true), ("s2", true)]),
        );
        assert_eq!(changed, vec![AttrId(1), AttrId(2), AttrId(3)]);
        assert_eq!(st.quality(&model()[0]), Quality::Good);

        // Source-level recovery on its own.
        on_health(
            &mut st,
            &gw1(),
            &msg("online", &[("s1", false), ("s2", true)]),
        );
        let changed = on_health(
            &mut st,
            &gw1(),
            &msg("online", &[("s1", true), ("s2", true)]),
        );
        assert_eq!(changed, vec![AttrId(1), AttrId(2)]);
    }

    #[test]
    fn an_unchanged_health_message_changes_nothing() {
        let mut st = StaleState::new(&model());
        // Stale-and-unchanged must be empty, as must good-and-unchanged.
        assert!(on_health(
            &mut st,
            &gw1(),
            &msg("online", &[("s1", true), ("s2", true)])
        )
        .is_empty());
        assert!(!on_health(&mut st, &gw1(), &msg("offline", &[])).is_empty());
        assert!(on_health(&mut st, &gw1(), &msg("offline", &[])).is_empty());
        on_health(&mut st, &gw1(), &msg("online", &[("s2", false)]));
        assert!(on_health(&mut st, &gw1(), &msg("online", &[("s2", false)])).is_empty());
    }

    #[test]
    fn a_source_staying_down_through_a_gateway_outage_stays_stale_on_recovery() {
        let mut st = StaleState::new(&model());
        on_health(
            &mut st,
            &gw1(),
            &msg("online", &[("s1", true), ("s2", false)]),
        );
        // Gateway drops: s1 attrs change, s2 attr was already stale.
        assert_eq!(
            on_health(&mut st, &gw1(), &msg("offline", &[])),
            vec![AttrId(1), AttrId(2)]
        );
        // Gateway returns with s2 still down: only s1 attrs recover.
        assert_eq!(
            on_health(
                &mut st,
                &gw1(),
                &msg("online", &[("s1", true), ("s2", false)])
            ),
            vec![AttrId(1), AttrId(2)]
        );
        assert_eq!(st.quality(&model()[2]), Quality::Stale);
    }

    /// A device that is turned off or deleted leaves the gateway's
    /// configuration, and then its health, from one message to the next.
    #[test]
    fn a_source_that_is_no_longer_collected_goes_stale() {
        let mut st = StaleState::new(&model());
        on_health(
            &mut st,
            &gw1(),
            &msg("online", &[("s1", true), ("s2", true)]),
        );
        let changed = on_health(&mut st, &gw1(), &msg("online", &[("s2", true)]));
        assert_eq!(changed, vec![AttrId(1), AttrId(2)]);
        // The last one too, and then the gateway has none to speak of.
        let changed = on_health(&mut st, &gw1(), &msg("online", &[]));
        assert_eq!(changed, vec![AttrId(3)]);
        // Turned on again.
        let changed = on_health(&mut st, &gw1(), &msg("online", &[("s1", true)]));
        assert_eq!(changed, vec![AttrId(1), AttrId(2)]);
    }

    #[test]
    fn the_same_source_id_on_two_gateways_is_tracked_separately() {
        let mut st = StaleState::new(&model());
        // gw1 and gw2 both have a source "s1"; only gw1's is dead.
        let changed = on_health(&mut st, &gw1(), &msg("online", &[("s1", false)]));
        assert!(!changed.contains(&AttrId(4)));
        assert_eq!(st.quality(&model()[3]), Quality::Good);
    }
}
