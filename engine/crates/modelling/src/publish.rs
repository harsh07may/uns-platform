//! Publishing: the last layer before the wire. Decides what goes out, under
//! which topic, retained or not, and with which sequence number.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::kpi::KpiValue;
use crate::model::{Attribute, Kpi, Value};
use crate::rule::Emission;
use crate::transform::Quality;
use crate::window::WindowKey;

/// How often unmapped topics are reported at most.
pub const UNMAPPED_REPORT_EVERY: Duration = Duration::from_secs(5);

/// Everything the publish layer remembers, so one checkpoint carries it all.
/// `last_window` is the one that matters most across a restart: without it a
/// replayed KPI for an older window would overwrite a newer retained one.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Publisher {
    pub seq: HashMap<String, i64>,
    pub last_ts: HashMap<String, DateTime<Utc>>,
    pub last_window: HashMap<String, WindowKey>,
    /// The value last published on each state topic. Staleness republishes it
    /// with its original event time (`last_ts`) and a changed quality; without
    /// it a stale attribute could be marked but never republished.
    pub last_value: HashMap<String, Value>,
    /// When that value was read. Not in the checkpoint: after a restart a
    /// value marked stale goes out without it.
    #[serde(skip)]
    pub last_read: HashMap<String, DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub topic: String,
    pub payload: Vec<u8>,
    pub retain: bool,
}

#[derive(Debug, Default)]
pub struct Unmapped {
    pub count: u64,
    pub last_report: Option<Instant>,
}

/// Allocates the next `seq` for a topic: 0 for the first, then one more each
/// time. `seq` is what tells a redelivery (same value, deduped by the
/// historian) from a recomputation (new value, stored beside the original), so
/// every publication of a topic takes a fresh one.
///
/// The map holds the last value handed out. It never leaves `i64`: the
/// historian stores `seq` in a BIGINT and reads it with `as_i64`, so a larger
/// one, though schema-valid, would fall back to the legacy `-1` sentinel. At
/// the ceiling this saturates; 2^63 publications on one topic is out of reach,
/// and a repeated value is the lesser harm against a wrap to an old one.
pub fn next_seq(p: &mut Publisher, topic: &str) -> i64 {
    let next = match p.seq.get(topic) {
        None => 0,
        Some(last) => last.saturating_add(1),
    };
    p.seq.insert(topic.to_owned(), next);
    next
}

/// What an envelope carries besides its `seq`.
struct Body<'a> {
    value: &'a Value,
    quality: Quality,
    ts: DateTime<Utc>,
    read_at: Option<DateTime<Utc>>,
    source: &'a str,
    model: &'a str,
    unit: Option<&'a str>,
}

fn build(p: &mut Publisher, topic: &str, retain: bool, b: Body) -> Message {
    let Body {
        value,
        quality,
        ts,
        read_at,
        source,
        model,
        unit,
    } = b;
    let stamp = |t: DateTime<Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let seq = next_seq(p, topic);
    let mut env = serde_json::json!({
        "value": value,
        "quality": match quality {
            Quality::Good => "good",
            Quality::Stale => "stale",
            Quality::Bad => "bad",
        },
        "ts": stamp(ts),
        "source": source,
        "model": model,
        "seq": seq,
    });
    if let Some(at) = read_at {
        env["gw_ts"] = serde_json::Value::from(stamp(at));
    }
    if let Some(u) = unit {
        env["unit"] = serde_json::Value::from(u);
    }
    Message {
        topic: topic.to_owned(),
        payload: serde_json::to_vec(&env).expect("a JSON value serializes"),
        retain,
    }
}

/// A modelled state, retained. Dropped when its event time is older than the
/// last one published on the topic, so a replayed older value never overwrites
/// a newer retained one. An equal event time is published: a stale-marking
/// republish keeps the event time and changes the quality.
pub fn state_message(
    p: &mut Publisher,
    attr: &Attribute,
    v: &Value,
    q: Quality,
    ts: DateTime<Utc>,
    read_at: Option<DateTime<Utc>>,
    model: &str,
) -> Option<Message> {
    if p.last_ts.get(&attr.path).is_some_and(|last| ts < *last) {
        return None;
    }
    p.last_ts.insert(attr.path.clone(), ts);
    p.last_value.insert(attr.path.clone(), v.clone());
    match read_at {
        Some(at) => p.last_read.insert(attr.path.clone(), at),
        None => p.last_read.remove(&attr.path),
    };
    Some(build(
        p,
        &attr.path,
        true,
        Body {
            value: v,
            quality: q,
            ts,
            read_at,
            source: &attr.raw_topic,
            model,
            unit: attr.unit.as_deref(),
        },
    ))
}

fn window_order(w: &WindowKey) -> (chrono::NaiveDate, u8) {
    (w.local_date, w.seq_in_day)
}

/// A KPI, timestamped by `v.ts` (the window's end). Judged by window identity,
/// not time.
///
/// The retained `…/kpi/<kpi>` topic holds the current value, the newest
/// window's. The same window replaces its retained message (a reopened
/// window's recomputation, with a new `seq`) and a newer window replaces an
/// older one. A revision of an *older* window is a historical fact, not a
/// current value: it is published, so a correction reaches subscribers and the
/// historian, but not retained and without moving the newest-window mark, so it
/// cannot overwrite what the topic shows now. A published number may be
/// revised, never silently.
pub fn kpi_message(
    p: &mut Publisher,
    kpi: &Kpi,
    v: &KpiValue,
    window: &WindowKey,
    model: &str,
) -> Option<Message> {
    let current = !p
        .last_window
        .get(&kpi.path)
        .is_some_and(|last| window_order(window) < window_order(last));
    if current {
        p.last_window.insert(kpi.path.clone(), window.clone());
    }
    let unit = v.unit.as_deref().or(kpi.unit.as_deref());
    Some(build(
        p,
        &kpi.path,
        current,
        Body {
            value: &v.value,
            quality: v.quality,
            ts: v.ts,
            read_at: None,
            source: &kpi.path,
            model,
            unit,
        },
    ))
}

/// An event, not retained and never dropped: two at one event time are
/// told apart by `seq`.
///
/// `source` is the raw topic the event came from. An event has exactly one --
/// one rule over one attribute -- so lineage names it rather than the event's
/// own topic. An `Emission` does not carry it (a rule does not know its
/// attribute's topic), so the caller, which has the attribute at hand, passes
/// it.
pub fn event_message(
    p: &mut Publisher,
    root: &str,
    e: &Emission,
    read_at: DateTime<Utc>,
    source: &str,
    model: &str,
) -> Message {
    let topic = format!("{}/events/{}", root.trim_end_matches('/'), e.event);
    build(
        p,
        &topic,
        false,
        Body {
            value: &Value::Int(e.delta),
            quality: e.quality,
            ts: e.ts,
            read_at: Some(read_at),
            source,
            model,
            unit: None,
        },
    )
}

impl Unmapped {
    /// Counts one unmapped topic. Returns, and logs, how many have been
    /// swallowed since the last report once [`UNMAPPED_REPORT_EVERY`] has
    /// passed (inclusive); otherwise `None`. Most of `raw/#` maps to nothing,
    /// so a line per message is not an option.
    pub fn note(&mut self, now: Instant) -> Option<u64> {
        self.count += 1;
        let due = self
            .last_report
            .is_none_or(|last| now.saturating_duration_since(last) >= UNMAPPED_REPORT_EVERY);
        if !due {
            return None;
        }
        let swallowed = std::mem::take(&mut self.count);
        self.last_report = Some(now);
        tracing::info!(swallowed, "raw topics mapped to no attribute");
        Some(swallowed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AttrId, AttrKind, KpiId, KpiInput, KpiKind, Transform};
    use chrono::{NaiveDate, TimeZone};

    fn t(s: i64) -> DateTime<Utc> {
        Utc.timestamp_opt(1_800_000_000 + s, 0).unwrap()
    }

    fn attr() -> Attribute {
        Attribute {
            id: AttrId(1),
            path: "plant/line1/cell1/state/mode".into(),
            raw_topic: "raw/gw1/plc1/ns=2;s=Mode".into(),
            gateway: "gw1".into(),
            source: "plc1".into(),
            kind: AttrKind::Text,
            transform: Transform::default(),
            unit: None,
        }
    }

    fn kpi() -> Kpi {
        Kpi {
            id: KpiId(1),
            path: "plant/line1/cell1/kpi/good_count".into(),
            kind: KpiKind::Count,
            inputs: vec![KpiInput::Event("done".into())],
            unit: Some("pcs".into()),
            ideal_cycle_time_s: None,
        }
    }

    fn win(day: u32, seq_in_day: u8) -> WindowKey {
        WindowKey {
            shift: "06:00".into(),
            local_date: NaiveDate::from_ymd_opt(2026, 12, day).unwrap(),
            seq_in_day,
        }
    }

    fn kv(n: i64, end: i64) -> KpiValue {
        KpiValue {
            value: Value::Int(n),
            unit: Some("pcs".into()),
            quality: Quality::Good,
            ts: t(end),
        }
    }

    fn emission(ts: DateTime<Utc>) -> Emission {
        Emission {
            event: "done".into(),
            delta: 1,
            ts,
            quality: Quality::Good,
        }
    }

    const RAW: &str = "raw/gw1/plc1/ns=2;s=Done";

    fn json(m: &Message) -> serde_json::Value {
        serde_json::from_slice(&m.payload).unwrap()
    }

    fn state(p: &mut Publisher, v: &str, q: Quality, ts: DateTime<Utc>) -> Option<Message> {
        state_message(p, &attr(), &Value::Text(v.into()), q, ts, None, "m1")
    }

    #[test]
    fn a_state_older_than_the_last_published_one_is_dropped() {
        let mut p = Publisher::default();
        assert!(state(&mut p, "run", Quality::Good, t(10)).is_some());
        assert!(state(&mut p, "idle", Quality::Good, t(9)).is_none());
        // The dropped one did not advance the clock: a newer one still goes.
        assert!(state(&mut p, "idle", Quality::Good, t(11)).is_some());
    }

    #[test]
    fn a_state_at_exactly_the_last_published_event_time_is_published() {
        // A stale-marking republish keeps the event time and changes only the
        // quality; dropping it would leave consumers believing the value.
        let mut p = Publisher::default();
        let a = state(&mut p, "run", Quality::Good, t(10)).unwrap();
        let b = state(&mut p, "run", Quality::Stale, t(10)).unwrap();
        assert_eq!(json(&b)["quality"], "stale");
        assert!(json(&b)["seq"].as_i64() > json(&a)["seq"].as_i64());
    }

    #[test]
    fn the_last_published_value_is_remembered_and_a_dropped_one_is_not() {
        let mut p = Publisher::default();
        state(&mut p, "run", Quality::Good, t(10)).unwrap();
        assert!(state(&mut p, "idle", Quality::Good, t(9)).is_none());
        assert_eq!(
            p.last_value["plant/line1/cell1/state/mode"],
            Value::Text("run".into())
        );
        state(&mut p, "idle", Quality::Good, t(11)).unwrap();
        assert_eq!(
            p.last_value["plant/line1/cell1/state/mode"],
            Value::Text("idle".into())
        );
    }

    #[test]
    fn a_stale_republish_from_the_remembered_value_keeps_the_event_time() {
        // The path staleness takes: value from `last_value`, event time from
        // `last_ts`, only the quality changed. Never `now`.
        let mut p = Publisher::default();
        state(&mut p, "run", Quality::Good, t(10)).unwrap();
        let path = "plant/line1/cell1/state/mode";
        let (v, ts) = (p.last_value[path].clone(), p.last_ts[path]);
        let m = state_message(&mut p, &attr(), &v, Quality::Stale, ts, None, "m1").unwrap();
        let j = json(&m);
        assert_eq!(j["quality"], "stale");
        assert_eq!(j["value"], "run");
        assert_eq!(
            j["ts"],
            t(10).to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        );
    }

    #[test]
    fn a_dropped_state_does_not_consume_a_seq() {
        let mut p = Publisher::default();
        state(&mut p, "run", Quality::Good, t(10)).unwrap();
        assert!(state(&mut p, "x", Quality::Good, t(1)).is_none());
        let m = state(&mut p, "y", Quality::Good, t(11)).unwrap();
        assert_eq!(json(&m)["seq"], 1);
    }

    #[test]
    fn state_is_retained_and_carries_source_unit_and_model() {
        let mut p = Publisher::default();
        let mut a = attr();
        a.unit = Some("C".into());
        let m = state_message(&mut p, &a, &Value::Int(3), Quality::Good, t(0), None, "m7").unwrap();
        assert_eq!(m.topic, "plant/line1/cell1/state/mode");
        assert!(m.retain);
        let j = json(&m);
        assert_eq!(j["source"], "raw/gw1/plc1/ns=2;s=Mode");
        assert_eq!(j["unit"], "C");
        assert_eq!(j["model"], "m7");
        assert_eq!(j["value"], 3);
    }

    #[test]
    fn a_recomputed_kpi_for_the_same_window_republishes_with_a_higher_seq() {
        let mut p = Publisher::default();
        let a = kpi_message(&mut p, &kpi(), &kv(5, 100), &win(2, 0), "m1").unwrap();
        let b = kpi_message(&mut p, &kpi(), &kv(6, 100), &win(2, 0), "m1").unwrap();
        assert_eq!(a.topic, b.topic);
        assert!(a.retain && b.retain);
        assert_eq!(json(&b)["value"], 6);
        assert!(json(&b)["seq"].as_u64() > json(&a)["seq"].as_u64());
    }

    #[test]
    fn a_kpi_for_an_older_window_never_replaces_a_newer_ones_retained_value() {
        let mut p = Publisher::default();
        assert!(
            kpi_message(&mut p, &kpi(), &kv(5, 100), &win(3, 0), "m1")
                .unwrap()
                .retain
        );
        // Older by date: produced, not retained.
        let old = kpi_message(&mut p, &kpi(), &kv(9, 50), &win(2, 1), "m1").unwrap();
        assert!(!old.retain);
        // Same window as the newest: its revision replaces the retained value.
        assert!(
            kpi_message(&mut p, &kpi(), &kv(9, 60), &win(3, 0), "m1")
                .unwrap()
                .retain
        );
        // A newer window moves the mark, and then the same date's earlier
        // position in the day is the older one.
        assert!(
            kpi_message(&mut p, &kpi(), &kv(5, 200), &win(3, 1), "m1")
                .unwrap()
                .retain
        );
        assert!(
            !kpi_message(&mut p, &kpi(), &kv(9, 150), &win(3, 0), "m1")
                .unwrap()
                .retain
        );
        // The older revisions did not move the mark: the newest is still 3/1.
        assert_eq!(p.last_window["plant/line1/cell1/kpi/good_count"], win(3, 1));
    }

    #[test]
    fn a_revision_of_an_older_window_is_still_produced_with_a_new_seq() {
        let mut p = Publisher::default();
        kpi_message(&mut p, &kpi(), &kv(5, 100), &win(3, 0), "m1").unwrap();
        let old = kpi_message(&mut p, &kpi(), &kv(9, 50), &win(2, 1), "m1").unwrap();
        assert_eq!(json(&old)["value"], 9);
        assert_eq!(json(&old)["seq"], 1, "the topic's seq still counts it");
    }

    #[test]
    fn a_newer_window_replaces_an_older_one() {
        let mut p = Publisher::default();
        assert!(kpi_message(&mut p, &kpi(), &kv(5, 100), &win(2, 1), "m1").is_some());
        assert!(kpi_message(&mut p, &kpi(), &kv(1, 200), &win(3, 0), "m1").is_some());
    }

    #[test]
    fn an_older_window_is_judged_by_identity_not_by_its_timestamp() {
        // The older window's value carries a LATER ts than the newer window's;
        // only the window identity says it is old.
        let mut p = Publisher::default();
        assert!(kpi_message(&mut p, &kpi(), &kv(5, 100), &win(3, 0), "m1").is_some());
        assert!(
            !kpi_message(&mut p, &kpi(), &kv(9, 999), &win(2, 0), "m1")
                .unwrap()
                .retain
        );
    }

    #[test]
    fn kpi_ts_comes_from_the_value() {
        let mut p = Publisher::default();
        let m = kpi_message(&mut p, &kpi(), &kv(5, 77), &win(2, 0), "m1").unwrap();
        let e: contracts::uns_envelope::UnsEnvelope = serde_json::from_slice(&m.payload).unwrap();
        assert_eq!(e.ts, t(77));
        assert_eq!(json(&m)["unit"], "pcs");
    }

    #[test]
    fn a_kpi_value_without_a_unit_falls_back_to_the_models() {
        let mut p = Publisher::default();
        let mut k = kv(5, 1);
        k.unit = None;
        let m = kpi_message(&mut p, &kpi(), &k, &win(2, 0), "m1").unwrap();
        assert_eq!(json(&m)["unit"], "pcs");
    }

    #[test]
    fn a_kpi_values_own_unit_wins_over_the_models() {
        let mut p = Publisher::default();
        let mut k = kv(5, 1);
        k.unit = Some("per_h".into());
        let m = kpi_message(&mut p, &kpi(), &k, &win(2, 0), "m1").unwrap();
        assert_eq!(json(&m)["unit"], "per_h");
    }

    #[test]
    fn an_event_is_never_dropped_for_being_old() {
        let mut p = Publisher::default();
        let a = event_message(
            &mut p,
            "plant/line1/cell1",
            &emission(t(10)),
            t(9),
            RAW,
            "m1",
        );
        let b = event_message(
            &mut p,
            "plant/line1/cell1",
            &emission(t(5)),
            t(9),
            RAW,
            "m1",
        );
        let c = event_message(
            &mut p,
            "plant/line1/cell1",
            &emission(t(5)),
            t(9),
            RAW,
            "m1",
        );
        assert_eq!(a.topic, "plant/line1/cell1/events/done");
        // Lineage is the raw topic, not the event's own.
        assert_eq!(json(&a)["source"], RAW);
        assert!(!a.retain && !b.retain);
        assert_eq!(json(&b)["ts"], json(&c)["ts"]);
        assert_ne!(json(&b)["seq"], json(&c)["seq"]);
        assert!(json(&b)["seq"].as_u64() > json(&a)["seq"].as_u64());
    }

    #[test]
    fn seq_is_counted_per_topic() {
        let mut p = Publisher::default();
        assert_eq!(next_seq(&mut p, "a"), 0);
        assert_eq!(next_seq(&mut p, "a"), 1);
        assert_eq!(next_seq(&mut p, "b"), 0);
    }

    #[test]
    fn every_message_validates_against_the_uns_envelope_schema() {
        let schema: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../schemas/uns-envelope.schema.json"
            ))
            .unwrap(),
        )
        .unwrap();
        let v = jsonschema::validator_for(&schema).unwrap();
        let mut p = Publisher::default();
        let mut msgs = vec![];
        for (i, val) in [
            Value::Bool(true),
            Value::Int(i64::MAX),
            Value::Real(1.5),
            Value::Text("x".into()),
            Value::Null,
        ]
        .iter()
        .enumerate()
        {
            let q = if matches!(val, Value::Null) {
                Quality::Bad
            } else {
                Quality::Good
            };
            msgs.push(
                state_message(&mut p, &attr(), val, q, t(i as i64), Some(t(9)), "m1").unwrap(),
            );
        }
        msgs.push(kpi_message(&mut p, &kpi(), &kv(5, 1), &win(2, 0), "m1").unwrap());
        let mut nu = kpi();
        nu.unit = None;
        let mut k = kv(5, 1);
        k.unit = None;
        msgs.push(kpi_message(&mut p, &nu, &k, &win(3, 0), "m1").unwrap());
        msgs.push(event_message(&mut p, "r", &emission(t(0)), t(9), RAW, "m1"));
        for m in &msgs {
            let j = json(m);
            assert!(v.is_valid(&j), "{j}");
            assert!(j.get("seq").is_some());
        }
    }

    #[test]
    fn unmapped_topics_are_counted_and_reported_at_most_once_per_interval() {
        let mut u = Unmapped::default();
        let t0 = Instant::now();
        // The first one reports at once, with what it has seen.
        assert_eq!(u.note(t0), Some(1));
        for i in 1..100 {
            assert_eq!(u.note(t0 + Duration::from_millis(i)), None);
        }
        // One tick short of the interval: still quiet.
        let edge = t0 + UNMAPPED_REPORT_EVERY;
        assert_eq!(u.note(edge - Duration::from_nanos(1)), None);
        // Exactly the interval: reports everything swallowed since.
        assert_eq!(u.note(edge), Some(101));
        // And the clock restarts from that report.
        assert_eq!(u.note(edge + Duration::from_secs(1)), None);
        assert_eq!(u.note(edge + UNMAPPED_REPORT_EVERY), Some(2));
    }

    #[test]
    fn next_seq_never_leaves_the_i64_range() {
        let mut p = Publisher::default();
        p.seq.insert("a".into(), i64::MAX - 2);
        assert_eq!(next_seq(&mut p, "a"), i64::MAX - 1);
        assert_eq!(next_seq(&mut p, "a"), i64::MAX);
        // Exhausted: stays in range rather than wrapping or going negative.
        assert_eq!(next_seq(&mut p, "a"), i64::MAX);
        assert_eq!(next_seq(&mut p, "a"), i64::MAX);
    }
}
