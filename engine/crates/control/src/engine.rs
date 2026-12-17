//! What the modelling engine says it is running.
//!
//! The database says which revision of a line is *active*. That is a
//! configuration decision and nothing more: the engine adopts models when it
//! starts, this API cannot restart it, and there is no handshake. So a
//! revision activated at noon may be active in the database and not running
//! anywhere until the next deploy -- for hours, with every reply claiming
//! otherwise and nothing contradicting it.
//!
//! The engine publishes the revisions it has loaded on `_meta/modelling/health`
//! (`schemas/health.schema.json`, `revisions`), retained, so this API holds it
//! in the same cache as the gateways' and can answer the real question:
//! configured *and* running, side by side.
//!
//! The one thing this module will not do is guess. An engine that has said
//! nothing, said `offline`, or published health without a revision list is
//! three different silences, and none of them is "running nothing" -- so each
//! is served as an explicit unknown with the reason, never as an empty list.
//! The asymmetry is deliberate: a console that shows a blank where it does not
//! know is honest, and one that shows "nothing is running" when it has not
//! heard would have operators restarting a healthy engine.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::cache::Cache;
use modelling::schema::Line;

/// The service id the engine publishes its health under. Its MQTT client id,
/// its certificate's common name and this are one string: `modelling`.
pub const SERVICE: &str = "modelling";

/// Why a revision list could not be read. Served to the caller, so each says
/// what an operator would do about it.
pub const SILENT: &str = "the engine has published no health";
pub const OFFLINE: &str = "the engine's last health said offline";
pub const NO_LIST: &str =
    "the engine's health carries no revision list; it may be older than this API";
pub const BAD_LIST: &str = "the engine's health carries a revision list this API cannot read";
pub const NO_STATUS: &str = "the engine's health does not say whether it is online";

/// What the engine has loaded, or why that is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loaded {
    /// Nothing was retained, or it was withdrawn.
    Silent,
    /// The engine said `offline`: a clean shutdown, or the broker publishing
    /// its last will for a process that died. Either way nothing it once
    /// listed is running now, and the will carries no list for exactly that
    /// reason.
    Offline,
    /// It answered, and the answer does not contain a list this API can use.
    Unreported(&'static str),
    /// These revisions, and no others.
    Revisions(BTreeSet<String>),
}

impl Loaded {
    /// Reads the engine's retained health out of the cache.
    ///
    /// `status` is consulted first and the list is believed only while it says
    /// `online`. Both go to the same retained topic, so after the engine dies
    /// the broker's last will is what a subscriber receives -- and a reader
    /// that went straight for `revisions` would report a dead engine's models
    /// as running for as long as the broker held the message.
    pub fn of(cache: &Cache) -> Loaded {
        let Some(doc) = cache.health.get(SERVICE) else {
            return Loaded::Silent;
        };
        match doc.get("status").and_then(Value::as_str) {
            Some("online") => {}
            Some("offline") => return Loaded::Offline,
            _ => return Loaded::Unreported(NO_STATUS),
        }
        let Some(listed) = doc.get("revisions") else {
            return Loaded::Unreported(NO_LIST);
        };
        let Some(items) = listed.as_array() else {
            return Loaded::Unreported(BAD_LIST);
        };
        let mut revisions = BTreeSet::new();
        for item in items {
            match item.as_str() {
                Some(r) if !r.is_empty() => {
                    revisions.insert(r.to_string());
                }
                _ => return Loaded::Unreported(BAD_LIST),
            }
        }
        Loaded::Revisions(revisions)
    }

    /// The revisions, if they are known at all.
    pub fn revisions(&self) -> Option<&BTreeSet<String>> {
        match self {
            Loaded::Revisions(r) => Some(r),
            _ => None,
        }
    }

    /// Why the revisions are not known, or `None` when they are.
    pub fn why(&self) -> Option<&'static str> {
        match self {
            Loaded::Silent => Some(SILENT),
            Loaded::Offline => Some(OFFLINE),
            Loaded::Unreported(why) => Some(why),
            Loaded::Revisions(_) => None,
        }
    }

    /// Which of a line's revisions the engine is running, or `None` when that
    /// is not known.
    ///
    /// A `Vec` rather than an `Option<String>` because the engine's list is
    /// flat -- revision strings, with no roots -- and this API is the only
    /// thing that knows which root a revision belongs to. Two revisions of one
    /// line running at once is a fault the engine refuses at load (they would
    /// publish to the same topics), but a reply that could not express it
    /// would turn that fault into a silently chosen winner here.
    pub fn running(&self, line: &Line) -> Option<Vec<String>> {
        let loaded = self.revisions()?;
        Some(
            line.revisions
                .iter()
                .map(|r| r.revision.clone())
                .filter(|r| loaded.contains(r))
                .collect(),
        )
    }

    /// Whether what is running for a line is what the database calls active.
    /// `None` when the running set is not known.
    ///
    /// A line with no active revision and nothing running is in step: that is
    /// a retired line, agreed on by both sides, not a disagreement.
    pub fn in_step(&self, line: &Line) -> Option<bool> {
        let running = self.running(line)?;
        let active: Vec<String> = line
            .active()
            .map(|r| r.revision.clone())
            .into_iter()
            .collect();
        Some(running == active)
    }

    /// Revisions the engine reports that no stored line claims.
    ///
    /// This is the one direction the per-line answer cannot show. A revision
    /// deleted from the database while the engine still runs it keeps
    /// publishing to the UNS tree, and every line would read as in step.
    pub fn unaccounted(&self, lines: &[Line]) -> Option<Vec<String>> {
        let loaded = self.revisions()?;
        let stored: BTreeSet<&str> = lines
            .iter()
            .flat_map(|l| l.revisions.iter().map(|r| r.revision.as_str()))
            .collect();
        Some(
            loaded
                .iter()
                .filter(|r| !stored.contains(r.as_str()))
                .cloned()
                .collect(),
        )
    }
}

/// How many lines are configured one way and running another.
///
/// Lines whose running set is unknown are not counted: nothing is known to
/// disagree, and an alert that fires because the engine is quiet should fire
/// on `control_engine_reporting` instead, which says that in one figure.
pub fn out_of_step(lines: &[Line], loaded: &Loaded) -> u64 {
    lines
        .iter()
        .filter(|l| loaded.in_step(l) == Some(false))
        .count() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use modelling::schema::Revision;
    use serde_json::json;

    fn cache(health: Option<Value>) -> Cache {
        let mut c = Cache::default();
        if let Some(h) = health {
            c.health.insert(SERVICE.to_string(), h);
        }
        // A gateway's health is in the same namespace and never carries a
        // revision list; it must not be mistaken for the engine's.
        c.health.insert(
            "gw1".to_string(),
            json!({"status": "online", "ts": "2026-12-17T10:00:00Z", "version": "0.1.0"}),
        );
        c
    }

    fn online(revisions: Value) -> Value {
        json!({
            "status": "online",
            "ts": "2026-12-17T10:00:00Z",
            "version": "0.1.0",
            "revisions": revisions,
        })
    }

    fn line(root: &str, revisions: &[(&str, &str)]) -> Line {
        Line {
            root: root.to_string(),
            revisions: revisions
                .iter()
                .map(|(revision, state)| Revision {
                    revision: (*revision).to_string(),
                    state: (*state).to_string(),
                    created_at: Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap(),
                    activated_at: None,
                    created_by: None,
                })
                .collect(),
        }
    }

    #[test]
    fn a_list_is_read_only_from_the_engines_own_online_health() {
        assert_eq!(
            Loaded::of(&cache(Some(online(json!(["r2", "r1"]))))),
            Loaded::Revisions(["r1".to_string(), "r2".to_string()].into())
        );
        assert_eq!(Loaded::of(&cache(None)), Loaded::Silent);
    }

    /// The will and the live report share one retained topic. Believing the
    /// list without reading `status` is how a dead engine's models go on
    /// looking like they are running.
    #[test]
    fn an_offline_engine_is_running_nothing_whatever_its_message_lists() {
        let mut doc = online(json!(["r1"]));
        doc["status"] = json!("offline");
        let loaded = Loaded::of(&cache(Some(doc)));
        assert_eq!(loaded, Loaded::Offline);
        assert_eq!(loaded.revisions(), None);
        assert_eq!(loaded.why(), Some(OFFLINE));
    }

    #[test]
    fn a_message_that_cannot_be_read_says_so_rather_than_claiming_nothing_runs() {
        let no_list = json!({"status": "online", "ts": "t", "version": "0.1.0"});
        assert_eq!(
            Loaded::of(&cache(Some(no_list))),
            Loaded::Unreported(NO_LIST)
        );
        assert_eq!(
            Loaded::of(&cache(Some(online(json!("r1"))))),
            Loaded::Unreported(BAD_LIST)
        );
        assert_eq!(
            Loaded::of(&cache(Some(online(json!([3]))))),
            Loaded::Unreported(BAD_LIST)
        );
        assert_eq!(
            Loaded::of(&cache(Some(online(json!([""]))))),
            Loaded::Unreported(BAD_LIST)
        );
        assert_eq!(
            Loaded::of(&cache(Some(json!({"ts": "t", "version": "0.1.0"})))),
            Loaded::Unreported(NO_STATUS)
        );
        // Every unknown carries a reason, and a known list carries none.
        for loaded in [
            Loaded::Silent,
            Loaded::Offline,
            Loaded::Unreported(BAD_LIST),
        ] {
            assert!(loaded.why().is_some(), "{loaded:?} must say why");
            assert!(loaded.running(&line("a/b", &[])).is_none());
            assert!(loaded.in_step(&line("a/b", &[])).is_none());
            assert!(loaded.unaccounted(&[]).is_none());
        }
        assert!(Loaded::Revisions(BTreeSet::new()).why().is_none());
    }

    /// An engine running nothing is a real state, and a different one from an
    /// engine that has not said.
    #[test]
    fn an_empty_list_is_an_answer() {
        let loaded = Loaded::of(&cache(Some(online(json!([])))));
        assert_eq!(loaded, Loaded::Revisions(BTreeSet::new()));
        assert_eq!(loaded.why(), None);
        let l = line("demo/l1", &[("r1", "active")]);
        assert_eq!(loaded.running(&l), Some(vec![]));
        assert_eq!(loaded.in_step(&l), Some(false));
    }

    #[test]
    fn running_is_this_lines_revisions_and_not_another_lines() {
        let loaded = Loaded::of(&cache(Some(online(json!(["one-r1", "two-r1"])))));
        let one = line("demo/one", &[("one-r2", "active"), ("one-r1", "retired")]);
        let two = line("demo/two", &[("two-r1", "active")]);

        assert_eq!(loaded.running(&one), Some(vec!["one-r1".to_string()]));
        assert_eq!(loaded.running(&two), Some(vec!["two-r1".to_string()]));
    }

    /// The whole point of the increment: active and running can differ, and a
    /// reply has to be able to say so.
    #[test]
    fn a_line_running_the_revision_it_retired_is_out_of_step() {
        let loaded = Loaded::of(&cache(Some(online(json!(["l1-r1"])))));
        let behind = line("demo/l1", &[("l1-r2", "active"), ("l1-r1", "retired")]);
        let agreed = line("demo/l2", &[("l2-r1", "active")]);
        let retired_line = line("demo/l3", &[("l3-r1", "retired")]);

        assert_eq!(loaded.in_step(&behind), Some(false));
        assert_eq!(loaded.in_step(&agreed), Some(false), "l2-r1 is not loaded");
        assert_eq!(
            loaded.in_step(&retired_line),
            Some(true),
            "no active revision and nothing running is agreement, not a gap"
        );
        assert_eq!(out_of_step(&[behind, agreed, retired_line], &loaded), 2);
    }

    #[test]
    fn an_unknown_running_set_is_not_counted_as_a_disagreement() {
        let lines = vec![line("demo/l1", &[("l1-r2", "active")])];
        assert_eq!(out_of_step(&lines, &Loaded::Silent), 0);
        assert_eq!(out_of_step(&lines, &Loaded::Offline), 0);
        assert_eq!(out_of_step(&lines, &Loaded::Unreported(NO_LIST)), 0);
    }

    /// A revision deleted from the database while the engine still runs it
    /// publishes to the tree and shows up on no line.
    #[test]
    fn a_revision_no_line_claims_is_reported_apart() {
        let loaded = Loaded::of(&cache(Some(online(json!(["l1-r2", "gone-r1"])))));
        let lines = vec![line("demo/l1", &[("l1-r2", "active")])];

        assert_eq!(
            loaded.unaccounted(&lines),
            Some(vec!["gone-r1".to_string()])
        );
        assert_eq!(
            out_of_step(&lines, &loaded),
            0,
            "the line itself is in step"
        );
    }

    /// Unaccounted means *no line has this revision at all*, not "no line has
    /// it active". An engine still running the revision a line retired is the
    /// ordinary out-of-step case, which `running` and `in_step` already
    /// describe for that line; naming it here as well would report one gap
    /// twice and send somebody looking for a model that is right there.
    #[test]
    fn a_stored_revision_is_accounted_for_whatever_state_it_is_in() {
        let loaded = Loaded::of(&cache(Some(online(json!(["l1-r1", "l1-r3", "gone-r1"])))));
        let lines = vec![line(
            "demo/l1",
            &[
                ("l1-r3", "draft"),
                ("l1-r2", "active"),
                ("l1-r1", "retired"),
            ],
        )];

        assert_eq!(
            loaded.unaccounted(&lines),
            Some(vec!["gone-r1".to_string()]),
            "a retired or draft revision the engine runs belongs to its line"
        );
        assert_eq!(
            loaded.running(&lines[0]),
            Some(vec!["l1-r3".to_string(), "l1-r1".to_string()]),
            "the line's own revisions, in the order the line lists them"
        );
        assert_eq!(out_of_step(&lines, &loaded), 1);
    }
}
