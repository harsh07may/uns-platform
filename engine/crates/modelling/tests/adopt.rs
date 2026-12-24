//! Changing which lines the engine runs, while it runs.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, TimeZone, Utc};
use modelling::metrics::Metrics;
use modelling::model::{AttrId, AttrKind, Attribute, Model, ShiftCalendar, Transform, Tz};
use modelling::publish::Message;
use modelling::router::{Config, Router};
use serde_json::{json, Value};

fn line(revision: &str, root: &str, tags: &[&str]) -> Model {
    Model {
        revision: revision.into(),
        root: root.into(),
        attributes: tags
            .iter()
            .enumerate()
            .map(|(i, tag)| Attribute {
                id: AttrId(i as u32 + 1),
                path: format!("{root}/unit/state/{tag}"),
                raw_topic: raw_topic(root, tag),
                gateway: "gw1".into(),
                source: "src1".into(),
                kind: AttrKind::Integer,
                transform: Transform::None,
                unit: None,
            })
            .collect(),
        rules: vec![],
        kpis: vec![],
        shifts: ShiftCalendar {
            tz: Tz::UTC,
            starts: vec![],
        },
        sealing_fallback_s: None,
    }
}

fn raw_topic(root: &str, tag: &str) -> String {
    format!("raw/gw1/src1/{}.{tag}", root.replace('/', "."))
}

fn at(s: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 24, 9, 0, s).unwrap()
}

fn running(models: Vec<Model>) -> Router {
    let mut r = Router::new(
        models,
        HashMap::new(),
        Config::default(),
        Arc::new(Metrics::new()),
    );
    r.set_publishing(true);
    r
}

fn reading(value: i64, ts: DateTime<Utc>) -> Vec<u8> {
    json!({
        "value": value, "type": "Int64", "quality": "good",
        "ts": ts.to_rfc3339(), "gw_ts": ts.to_rfc3339(), "seq": 1,
    })
    .to_string()
    .into_bytes()
}

fn health(status: &str) -> Vec<u8> {
    json!({
        "status": status, "ts": at(0).to_rfc3339(), "version": "test",
        "sources": {"src1": {"connected": status == "online", "since": at(0).to_rfc3339()}},
    })
    .to_string()
    .into_bytes()
}

fn body(m: &Message) -> Value {
    serde_json::from_slice(&m.payload).unwrap()
}

fn said(out: &[Message]) -> Vec<(String, Value, i64)> {
    out.iter()
        .map(|m| {
            let b = body(m);
            (
                m.topic.clone(),
                b["value"].clone(),
                b["seq"].as_i64().unwrap(),
            )
        })
        .collect()
}

#[test]
fn a_line_added_while_running_publishes_its_next_reading() {
    let mut r = running(vec![]);
    let topic = raw_topic("p/a", "speed");
    assert!(r.on_raw(&topic, &reading(1, at(1)), at(1)).is_empty());

    r.adopt(vec![line("a1", "p/a", &["speed"])], HashMap::new(), at(2));

    assert_eq!(r.revisions(), ["a1"]);
    assert_eq!(
        said(&r.on_raw_retained(&topic, &reading(7, at(1)), at(3))),
        [("p/a/unit/state/speed".to_string(), json!(7), 0)]
    );
}

#[test]
fn a_line_that_stays_is_not_disturbed() {
    let a = line("a1", "p/a", &["speed"]);
    let mut r = running(vec![a.clone()]);
    let topic = raw_topic("p/a", "speed");
    r.on_raw(&topic, &reading(1, at(5)), at(5));

    let cleared = r.adopt(
        vec![a, line("b1", "p/b", &["speed"])],
        HashMap::new(),
        at(6),
    );
    assert!(cleared.is_empty());

    // Still remembers what it published: an older reading is refused, and the
    // numbering goes on.
    assert!(r.on_raw(&topic, &reading(9, at(4)), at(7)).is_empty());
    assert_eq!(
        said(&r.on_raw(&topic, &reading(2, at(8)), at(8)))[0].2,
        1,
        "seq must go on from where it was"
    );
}

#[test]
fn a_line_removed_stops_publishing() {
    let mut r = running(vec![
        line("a1", "p/a", &["speed"]),
        line("b1", "p/b", &["speed"]),
    ]);
    // The first goes, so the one that stays has to be found at its new place.
    r.adopt(vec![line("b1", "p/b", &["speed"])], HashMap::new(), at(1));

    assert!(r
        .on_raw(&raw_topic("p/a", "speed"), &reading(1, at(2)), at(2))
        .is_empty());
    assert_eq!(
        said(&r.on_raw(&raw_topic("p/b", "speed"), &reading(3, at(2)), at(2))),
        [("p/b/unit/state/speed".to_string(), json!(3), 0)]
    );
}

#[test]
fn a_topic_nobody_publishes_any_more_is_cleared() {
    let mut r = running(vec![line("a1", "p/a", &["speed", "load"])]);
    let out = r.adopt(vec![line("a2", "p/a", &["speed"])], HashMap::new(), at(1));

    assert_eq!(out.len(), 1, "only the one that went: {out:?}");
    assert_eq!(out[0].topic, "p/a/unit/state/load");
    // In MQTT an empty retained message is how a retained message is removed.
    assert!(out[0].payload.is_empty() && out[0].retain);
}

#[test]
fn a_new_revision_carries_on_each_topics_seq() {
    let mut r = running(vec![line("a1", "p/a", &["speed"])]);
    let topic = raw_topic("p/a", "speed");
    for s in 1..=3 {
        r.on_raw(&topic, &reading(s as i64, at(s)), at(s));
    }
    r.adopt(vec![line("a2", "p/a", &["speed"])], HashMap::new(), at(4));

    // The same reading again, now said by the new revision. With a seq that began again it
    // would be the row history already has for that instant, and be dropped.
    let out = r.on_raw_retained(&topic, &reading(3, at(3)), at(5));
    assert_eq!(
        said(&out),
        [("p/a/unit/state/speed".to_string(), json!(3), 3)]
    );
    assert_eq!(body(&out[0])["model"], "a2");
}

#[test]
fn an_older_revision_brought_back_does_not_reuse_a_seq() {
    let mut r = running(vec![]);
    let stored = HashMap::from([("p/a/unit/state/speed".to_string(), 41)]);
    r.adopt(vec![line("a1", "p/a", &["speed"])], stored, at(1));
    let out = r.on_raw(&raw_topic("p/a", "speed"), &reading(5, at(2)), at(2));
    assert_eq!(said(&out)[0].2, 42);

    // What is running is newer than what was stored, and wins.
    let stored = HashMap::from([("p/a/unit/state/speed".to_string(), 7)]);
    r.adopt(vec![line("a2", "p/a", &["speed"])], stored, at(3));
    let out = r.on_raw(&raw_topic("p/a", "speed"), &reading(6, at(4)), at(4));
    assert_eq!(said(&out)[0].2, 43);
}

#[test]
fn asking_the_broker_again_does_not_republish_what_has_not_changed() {
    let mut r = running(vec![line("a1", "p/a", &["speed"])]);
    let topic = raw_topic("p/a", "speed");
    r.on_raw(&topic, &reading(1, at(1)), at(1));
    r.adopt(
        vec![line("a1", "p/a", &["speed"]), line("b1", "p/b", &["speed"])],
        HashMap::new(),
        at(2),
    );

    assert!(r
        .on_raw_retained(&topic, &reading(1, at(1)), at(2))
        .is_empty());
    // A retained reading that is news still is.
    assert_eq!(
        r.on_raw_retained(&topic, &reading(2, at(3)), at(4)).len(),
        1
    );
    // After a new connection the tree may have lost what it held, so then
    // everything is said again.
    r.on_connected(at(5));
    assert_eq!(
        r.on_raw_retained(&topic, &reading(2, at(3)), at(5)).len(),
        1
    );
}

#[test]
fn a_gateway_that_is_offline_does_not_make_a_new_lines_values_look_live() {
    let topic = raw_topic("p/a", "speed");
    // The broker hands retained messages over in no particular order.
    for health_first in [true, false] {
        let mut r = running(vec![]);
        r.adopt(vec![line("a1", "p/a", &["speed"])], HashMap::new(), at(1));
        let mut out = Vec::new();
        if health_first {
            out.extend(r.on_health("gw1", &health("offline"), at(2)));
        }
        out.extend(r.on_raw_retained(&topic, &reading(1, at(0)), at(2)));
        if !health_first {
            out.extend(r.on_health("gw1", &health("offline"), at(2)));
        }
        let last = body(out.last().expect("the value is published"));
        assert_eq!(last["value"], 1);
        assert_eq!(last["quality"], "stale", "health first: {health_first}");
    }
}
