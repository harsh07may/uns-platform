//! Service tests: the wiring layer, where every cross-module seam lives.
//!
//! Almost all of these need no database and no broker, because the router is a
//! pure function of the messages it is fed and the clock it is handed. The two
//! that do need a database are `#[ignore]`d, as the rest of this crate's
//! database tests are; run them with
//! `cargo test -p modelling --test service -- --ignored` once the stack is up.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Duration, NaiveTime, TimeZone, Utc};
use modelling::broker;
use modelling::checkpoint::Checkpoint;
use modelling::metrics::{Kind, Metrics, Readiness, EXPORTED};
use modelling::model::{
    AttrId, AttrKind, Attribute, Kpi, KpiId, KpiInput, KpiKind, Model, Rule, RuleId, RuleKind,
    ShiftCalendar, SourceId, Transform, Tz, Value,
};
use modelling::publish::Message;
use modelling::replay::StoredRow;
use modelling::router::{Config, Router};
use modelling::service::{BootStep, BOOT_SEQUENCE};
use modelling::window::Watermark;

// --- fixtures --------------------------------------------------------------

/// A model with no plant vocabulary at all: two gateways, two sources, one
/// counter rule, a `count` KPI and a `time_in_state` KPI, and two twelve-hour
/// windows a day so the boundary tests have a boundary at noon.
fn model() -> Model {
    Model {
        revision: "m1".into(),
        root: "site/area/line".into(),
        attributes: vec![
            Attribute {
                id: AttrId(1),
                path: "site/area/line/u1/state/running".into(),
                raw_topic: "raw/gw1/src1/ns=2;s=Running".into(),
                gateway: "gw1".into(),
                source: "src1".into(),
                kind: AttrKind::Boolean,
                transform: Transform::None,
                unit: None,
            },
            Attribute {
                id: AttrId(2),
                path: "site/area/line/u1/state/produced".into(),
                raw_topic: "raw/gw1/src1/ns=2;s=Produced".into(),
                gateway: "gw1".into(),
                source: "src1".into(),
                kind: AttrKind::Integer,
                transform: Transform::None,
                unit: Some("pcs".into()),
            },
            Attribute {
                id: AttrId(3),
                path: "site/area/line/u2/state/level".into(),
                raw_topic: "raw/gw2/src2/ns=2;s=Level".into(),
                gateway: "gw2".into(),
                source: "src2".into(),
                kind: AttrKind::Real,
                transform: Transform::None,
                unit: Some("mm".into()),
            },
        ],
        rules: vec![Rule {
            id: RuleId(1),
            attr: AttrId(2),
            kind: RuleKind::CounterDelta { max_step: 1000 },
            event: "produced".into(),
        }],
        kpis: vec![
            Kpi {
                id: KpiId(1),
                path: "site/area/line/u1/kpi/produced".into(),
                kind: KpiKind::Count,
                inputs: vec![KpiInput::Event("produced".into())],
                unit: Some("pcs".into()),
                ideal_cycle_time_s: None,
            },
            Kpi {
                id: KpiId(2),
                path: "site/area/line/u1/kpi/uptime".into(),
                kind: KpiKind::TimeInState,
                inputs: vec![KpiInput::Attr {
                    attr: AttrId(1),
                    equals: Some(Value::Bool(true)),
                }],
                unit: Some("s".into()),
                ideal_cycle_time_s: None,
            },
        ],
        shifts: ShiftCalendar {
            tz: Tz::UTC,
            starts: vec![
                NaiveTime::from_hms_opt(0, 0, 0).unwrap(),
                NaiveTime::from_hms_opt(12, 0, 0).unwrap(),
            ],
        },
        sealing_fallback_s: None,
    }
}

/// 2026-12-02 in UTC, the day the window tests run on.
fn at(h: u32, m: u32, s: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 2, h, m, s).unwrap()
}

/// The same clock, one day on.
fn next_day(h: u32, m: u32, s: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 3, h, m, s).unwrap()
}

fn router_with(models: Vec<Model>, restored: HashMap<String, Checkpoint>) -> Router {
    Router::new(
        models,
        restored,
        Config::default(),
        Arc::new(Metrics::new()),
    )
}

fn live(models: Vec<Model>) -> Router {
    let mut r = router_with(models, HashMap::new());
    r.set_publishing(true);
    r
}

/// A raw envelope as the gateway publishes it.
fn raw(value: serde_json::Value, declared: &str, ts: DateTime<Utc>, seq: u64) -> Vec<u8> {
    serde_json::json!({
        "value": value,
        "type": declared,
        "quality": "good",
        "ts": ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "gw_ts": ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "seq": seq,
    })
    .to_string()
    .into_bytes()
}

fn health(status: &str, sources: &[(&str, bool)]) -> Vec<u8> {
    let map: serde_json::Map<String, serde_json::Value> = sources
        .iter()
        .map(|(s, c)| {
            (
                s.to_string(),
                serde_json::json!({"connected": c, "since": "2026-12-01T00:00:00Z"}),
            )
        })
        .collect();
    serde_json::json!({
        "status": status,
        "ts": "2026-12-02T00:00:00Z",
        "version": "test",
        "sources": map,
    })
    .to_string()
    .into_bytes()
}

fn gw_metrics(buffer_depth: u64) -> Vec<u8> {
    serde_json::json!({
        "ts": "2026-12-02T00:00:00Z",
        "values": { "buffer_depth": buffer_depth as f64, "published_total": 1.0 },
    })
    .to_string()
    .into_bytes()
}

fn body(m: &Message) -> serde_json::Value {
    serde_json::from_slice(&m.payload).expect("a published payload is JSON")
}

/// The value published on `topic`, or `None` if nothing was.
fn value_on(msgs: &[Message], topic: &str) -> Option<serde_json::Value> {
    msgs.iter()
        .rev()
        .find(|m| m.topic == topic)
        .map(|m| body(m)["value"].clone())
}

fn topics(msgs: &[Message]) -> Vec<String> {
    msgs.iter().map(|m| m.topic.clone()).collect()
}

/// Feed one boolean sample for attribute 1.
fn running(r: &mut Router, on: bool, ts: DateTime<Utc>, now: DateTime<Utc>) -> Vec<Message> {
    r.on_raw(
        "raw/gw1/src1/ns=2;s=Running",
        &raw(serde_json::json!(on), "Boolean", ts, 1),
        now,
    )
}

/// Feed one counter sample for attribute 2.
fn produced(
    r: &mut Router,
    n: serde_json::Value,
    declared: &str,
    ts: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Vec<Message> {
    r.on_raw(
        "raw/gw1/src1/ns=2;s=Produced",
        &raw(n, declared, ts, 1),
        now,
    )
}

// --- /healthz and /metrics -------------------------------------------------

#[test]
fn healthz_is_503_until_the_first_model_has_loaded() {
    let m = Metrics::new();
    assert_eq!(m.readiness(), Readiness::Starting);
    assert_eq!(m.readiness().status(), 503);

    m.set_models_loaded(1);
    assert_eq!(m.readiness(), Readiness::Ready);
    assert_eq!(m.readiness().status(), 200);
}

#[test]
fn healthz_is_503_while_a_checkpoint_cannot_be_saved() {
    let m = Metrics::new();
    m.set_models_loaded(2);
    assert_eq!(m.readiness().status(), 200);

    m.set_checkpoint_failing(true);
    assert_eq!(m.readiness(), Readiness::CheckpointFailing);
    assert_eq!(m.readiness().status(), 503);

    // One good save is enough to recover: the state is current, not historical.
    m.set_checkpoint_failing(false);
    assert_eq!(m.readiness().status(), 200);
}

#[test]
fn healthz_stays_200_through_a_replay() {
    // A replay of 90 days takes far longer than any container healthcheck's
    // start period. Answering 503 through it would have the orchestrator
    // restart the engine into the same replay, for good.
    let m = Metrics::new();
    m.set_models_loaded(1);
    m.set_replaying(true);
    assert_eq!(m.readiness().status(), 200);
    assert!(m.prometheus().contains("replaying 1"));
}

#[test]
fn metrics_name_counters_as_counters() {
    let text = Metrics::new().prometheus();
    for e in EXPORTED {
        let want = match e.kind {
            Kind::Counter => "counter",
            Kind::Gauge => "gauge",
        };
        assert!(
            text.contains(&format!("# TYPE {} {want}\n", e.name)),
            "/metrics does not declare {} as a {want}:\n{text}",
            e.name
        );
        // A counter served as a gauge makes rate() and increase() quietly
        // wrong, and a gauge named _total invites exactly that mistake. The
        // name and the type are one decision.
        assert_eq!(
            e.name.ends_with("_total"),
            matches!(e.kind, Kind::Counter),
            "{} is a {want} but its name says otherwise",
            e.name
        );
    }
}

#[test]
fn metrics_render_from_one_snapshot_per_scrape() {
    // Six GaugeFuncs took six separate snapshots for one scrape in the
    // gateway, so two metrics in one response could describe two instants.
    let m = Metrics::new();
    let before = m.snapshots_taken();
    let _ = m.prometheus();
    assert_eq!(
        m.snapshots_taken() - before,
        1,
        "one scrape must read the counters once, so every value in it \
         describes the same instant"
    );

    let before = m.snapshots_taken();
    let _ = m.values();
    assert_eq!(m.snapshots_taken() - before, 1);
}

#[test]
fn the_metrics_message_is_a_flat_map_of_numbers() {
    let values = Metrics::new().values();
    let object = values.as_object().expect("an object");
    assert_eq!(object.len(), EXPORTED.len());
    for (name, v) in object {
        assert!(v.is_number(), "{name} is not a number: {v}");
    }
}

// --- the boot sequence -----------------------------------------------------

#[test]
fn ensure_schema_comes_before_restore_in_the_boot_sequence() {
    // `restore` does not create its own table. A fresh install that restored
    // first would fail at boot with "relation engine_checkpoints does not
    // exist" instead of getting None and starting clean -- a first start that
    // fails for a reason that looks nothing like its cause.
    let schema = BOOT_SEQUENCE
        .iter()
        .position(|s| *s == BootStep::EnsureSchema)
        .expect("the boot sequence ensures the schema");
    let restore = BOOT_SEQUENCE
        .iter()
        .position(|s| *s == BootStep::Restore)
        .expect("the boot sequence restores the checkpoint");
    assert!(
        schema < restore,
        "ensure_schema must run before restore, but the sequence is \
         {BOOT_SEQUENCE:?}"
    );

    // Replay reads the watermark the restore produced, and publishing is only
    // enabled once the replay is done.
    let replay = BOOT_SEQUENCE
        .iter()
        .position(|s| *s == BootStep::Replay)
        .expect("the boot sequence replays");
    let publish = BOOT_SEQUENCE
        .iter()
        .position(|s| *s == BootStep::EnablePublishing)
        .expect("the boot sequence enables publishing");
    assert!(restore < replay && replay < publish, "{BOOT_SEQUENCE:?}");
}

// --- replay: one `from`, a per-source watermark ----------------------------

/// Three sources across two gateways, for the replay-leg decision.
fn three_source_model() -> Model {
    let mut m = model();
    m.revision = "m3".into();
    m.attributes.push(Attribute {
        id: AttrId(4),
        path: "site/area/line/u3/state/level".into(),
        raw_topic: "raw/gw2/src3/ns=2;s=Level".into(),
        gateway: "gw2".into(),
        source: "src3".into(),
        kind: AttrKind::Real,
        transform: Transform::None,
        unit: None,
    });
    m
}

fn checkpoint_with(watermark: Watermark, saved_at: DateTime<Utc>) -> Checkpoint {
    Checkpoint {
        watermark,
        windows: HashMap::new(),
        rules: HashMap::new(),
        seq: HashMap::new(),
        last_ts: HashMap::new(),
        last_window: HashMap::new(),
        last_value: HashMap::new(),
        saved_at,
        reopened: Default::default(),
    }
}

#[test]
fn each_source_replays_from_its_own_watermark() {
    // The decision the plan left open. Passing the minimum would re-feed the
    // fast source's rows into restored rule and window state and double-count
    // them; passing the maximum would silently lose the slow source's rows.
    // Neither: one leg per source, each from its own watermark.
    let mut w = Watermark::default();
    w.per_source.insert(SourceId("src1".into()), at(1, 0, 0));
    w.per_source.insert(SourceId("src2".into()), at(5, 0, 0));
    w.per_source.insert(SourceId("src3".into()), at(9, 0, 0));

    let r = router_with(
        vec![three_source_model()],
        HashMap::from([("m3".to_string(), checkpoint_with(w, at(10, 0, 0)))]),
    );

    let legs: HashMap<String, DateTime<Utc>> = r
        .replay_legs()
        .into_iter()
        .map(|l| (l.source.0.clone(), l.from))
        .collect();
    assert_eq!(legs.len(), 3, "one leg per source: {legs:?}");
    assert_eq!(legs["src1"], at(1, 0, 0));
    assert_eq!(legs["src2"], at(5, 0, 0));
    assert_eq!(legs["src3"], at(9, 0, 0));

    // And each leg carries only its own source's topics, so a leg cannot
    // re-feed another source's rows.
    for leg in r.replay_legs() {
        for topic in &leg.topics {
            assert!(
                topic.contains(&format!("/{}/", leg.source.0)),
                "leg for {} carries {topic}",
                leg.source.0
            );
        }
    }
}

#[test]
fn a_source_the_checkpoint_never_saw_replays_from_the_oldest_watermark() {
    // A source added to the model since the last checkpoint has no watermark
    // of its own. Nothing of it was ever folded, so re-reading it cannot
    // double-count; the oldest watermark bounds how far back that reaches.
    let mut w = Watermark::default();
    w.per_source.insert(SourceId("src1".into()), at(3, 0, 0));
    w.per_source.insert(SourceId("src2".into()), at(7, 0, 0));

    let r = router_with(
        vec![three_source_model()],
        HashMap::from([("m3".to_string(), checkpoint_with(w, at(10, 0, 0)))]),
    );
    let legs: HashMap<String, DateTime<Utc>> = r
        .replay_legs()
        .into_iter()
        .map(|l| (l.source.0.clone(), l.from))
        .collect();
    assert_eq!(legs["src3"], at(3, 0, 0), "{legs:?}");
    assert_eq!(legs["src1"], at(3, 0, 0));
    assert_eq!(legs["src2"], at(7, 0, 0));
}

#[test]
fn no_checkpoint_means_no_replay() {
    // A first start has no watermark, so there is no gap to recover and
    // nothing to re-run. Replaying 90 days of history on a fresh install
    // would be a surprise, not a recovery.
    let r = router_with(vec![model()], HashMap::new());
    assert!(r.replay_legs().is_empty());
}

#[test]
fn a_replay_publishes_nothing_but_still_builds_the_window_it_rebuilds() {
    // Events are not retained, so re-emitting them would fire every
    // consumer's webhook again for things that happened days ago.
    let mut r = router_with(vec![model()], HashMap::new());
    let rows = [
        (at(1, 0, 0), 100i64),
        (at(2, 0, 0), 140),
        (at(3, 0, 0), 150),
    ];
    for (ts, n) in rows {
        let out = r.on_replay_row(
            &StoredRow {
                topic: "raw/gw1/src1/ns=2;s=Produced".into(),
                time: ts,
                num: Some(n as f64),
                num_i64: Some(n),
                txt: None,
                quality: 0,
                seq: 1,
                read_at: ts,
            },
            at(4, 0, 0),
        );
        assert!(out.is_empty(), "a replay published {:?}", topics(&out));
    }

    // The counts are in the window all the same: 40 + 10 = 50.
    r.set_publishing(true);
    produced(
        &mut r,
        serde_json::json!(150),
        "Int64",
        at(13, 0, 0),
        at(13, 0, 1),
    );
    let sealed = r.tick(at(13, 0, 2));
    assert_eq!(
        value_on(&sealed, "site/area/line/u1/kpi/produced"),
        Some(serde_json::json!(50)),
        "the replay rebuilt no window state: {:?}",
        topics(&sealed)
    );
}

#[test]
fn a_replay_consumes_no_publication_seq() {
    // seq tells a redelivery from a recomputation. A suppressed publication
    // must not burn one, or every topic's numbering jumps by the size of the
    // replay and a consumer sees gaps it cannot explain.
    let mut r = router_with(vec![model()], HashMap::new());
    for (ts, on) in [(at(1, 0, 0), true), (at(2, 0, 0), false)] {
        r.on_replay_row(
            &StoredRow {
                topic: "raw/gw1/src1/ns=2;s=Running".into(),
                time: ts,
                num: Some(if on { 1.0 } else { 0.0 }),
                num_i64: None,
                txt: None,
                quality: 0,
                seq: 1,
                read_at: ts,
            },
            at(3, 0, 0),
        );
    }
    r.set_publishing(true);
    let out = running(&mut r, true, at(4, 0, 0), at(4, 0, 1));
    let state = out
        .iter()
        .find(|m| m.topic == "site/area/line/u1/state/running")
        .expect("the first live sample publishes");
    assert_eq!(body(state)["seq"], 0);
}

// --- windows: the three items Task 9 routed here ---------------------------

#[test]
fn a_sample_past_the_window_end_is_folded_into_the_next_window() {
    // fold_attr holds the last state to the window end, so a sample from
    // after the end folded into this window pushes time_in_state -- and OEE
    // availability -- past the window's own length.
    let mut r = live(vec![model()]);
    running(&mut r, true, at(11, 59, 0), at(11, 59, 1));
    running(&mut r, false, at(13, 0, 0), at(13, 0, 1));

    let sealed = r.tick(at(13, 0, 2));
    // The morning window is [00:00, 12:00): running from 11:59 to 12:00.
    assert_eq!(
        value_on(&sealed, "site/area/line/u1/kpi/uptime"),
        Some(serde_json::json!(60.0)),
        "the 13:00 sample belongs to the afternoon window, not this one"
    );
}

#[test]
fn a_window_that_begins_mid_state_counts_from_its_start() {
    // The attribute was already running when the window opened. Without the
    // last state carried across the boundary, the window's first sample seeds
    // the tracking and everything before it is lost.
    let mut r = live(vec![model()]);
    running(&mut r, true, at(11, 59, 0), at(11, 59, 1));
    running(&mut r, false, at(13, 0, 0), at(13, 0, 1));
    r.tick(at(13, 0, 2)); // seals the morning window

    // Push event time past midnight so the afternoon window seals too.
    running(&mut r, true, next_day(0, 30, 0), next_day(0, 30, 1));
    let sealed = r.tick(next_day(0, 30, 2));
    assert_eq!(
        value_on(&sealed, "site/area/line/u1/kpi/uptime"),
        Some(serde_json::json!(3600.0)),
        "the afternoon window ran from 12:00 until the 13:00 sample stopped it"
    );
}

#[test]
fn a_sealed_window_is_not_finished_again() {
    let mut r = live(vec![model()]);
    running(&mut r, true, at(11, 59, 0), at(11, 59, 1));
    running(&mut r, false, at(13, 0, 0), at(13, 0, 1));

    let first = r.tick(at(13, 0, 2));
    assert!(!first.is_empty());
    let again = r.tick(at(13, 0, 3));
    assert!(
        again.is_empty(),
        "the window sealed once; re-finishing it republishes the same number \
         and repeats every warning it logged: {:?}",
        topics(&again)
    );
}

#[test]
fn a_sample_arriving_after_its_window_sealed_is_counted_and_not_folded() {
    // Sealed is not closed: it is the lateness horizon, past which the
    // accumulator is discarded to bound memory. Only then is data dropped.
    let mut r = live(vec![model()]);
    produced(
        &mut r,
        serde_json::json!(10),
        "Int64",
        at(1, 0, 0),
        at(1, 0, 1),
    );
    produced(
        &mut r,
        serde_json::json!(15),
        "Int64",
        at(2, 0, 0),
        at(2, 0, 1),
    );
    produced(
        &mut r,
        serde_json::json!(15),
        "Int64",
        at(13, 0, 0),
        at(13, 0, 1),
    );
    let closed = r.tick(at(13, 0, 2));
    assert_eq!(
        value_on(&closed, "site/area/line/u1/kpi/produced"),
        Some(serde_json::json!(5))
    );

    // Past the horizon the morning window is sealed.
    let sealed_at = at(12, 0, 0) + Config::default().lateness_horizon;
    r.tick(sealed_at);

    let before = r.metrics().snapshot().get("late_dropped_total");
    produced(
        &mut r,
        serde_json::json!(25),
        "Int64",
        at(3, 0, 0),
        sealed_at,
    );
    assert!(
        r.tick(sealed_at + Duration::seconds(1)).is_empty(),
        "a sealed window must not be reopened and republished"
    );
    assert_eq!(
        r.metrics().snapshot().get("late_dropped_total") - before,
        1.0,
        "a dropped late sample has to be counted, not swallowed"
    );
}

#[test]
fn late_data_reopens_a_window_the_fallback_closed_and_republishes_it_with_a_new_seq() {
    // The drill's shape. A window closes on the quiet fallback because
    // nothing is arriving; then the gateway delivers an hour of buffered
    // readings, stamped inside it. The window is recomputed and republished,
    // and `seq` is what makes the revision visible.
    let mut r = live(vec![model()]);
    produced(
        &mut r,
        serde_json::json!(10),
        "Int64",
        at(1, 0, 0),
        at(1, 0, 1),
    );
    produced(
        &mut r,
        serde_json::json!(15),
        "Int64",
        at(2, 0, 0),
        at(2, 0, 1),
    );

    // Nothing since 02:00, so the morning window closes on the fallback.
    let first = r.tick(at(12, 1, 0));
    let m = first
        .iter()
        .find(|m| m.topic == "site/area/line/u1/kpi/produced")
        .expect("the window closed on the fallback");
    assert_eq!(body(m)["value"], 5);
    assert_eq!(body(m)["seq"], 0);

    // Buffered readings arrive, stamped at 11:00, inside the closed window.
    let late = produced(
        &mut r,
        serde_json::json!(20),
        "Int64",
        at(11, 0, 0),
        at(12, 2, 0),
    );
    assert!(
        !late.iter().any(|m| m.topic.contains("/kpi/")),
        "a reopened window waits for the next tick, so a drain republishes once"
    );
    assert_eq!(r.metrics().snapshot().get("late_dropped_total"), 0.0);

    let second = r.tick(at(12, 2, 30));
    let m = second
        .iter()
        .find(|m| m.topic == "site/area/line/u1/kpi/produced")
        .expect("the reopened window is republished");
    assert_eq!(
        body(m)["value"],
        10,
        "5 from the first readings and 5 from the late one"
    );
    assert_eq!(body(m)["seq"], 1, "a revision, visibly");
    assert_eq!(r.metrics().snapshot().get("windows_reopened_total"), 1.0);
    // Closed once: a reopened window is a revision, not a second close.
    assert_eq!(r.metrics().snapshot().get("windows_closed_total"), 1.0);

    // And it is published once: nothing new has arrived since.
    assert!(r
        .tick(at(12, 3, 0))
        .iter()
        .all(|m| m.topic != "site/area/line/u1/kpi/produced"));
}

#[test]
fn a_reopened_window_waits_for_a_draining_gateway() {
    // Republishing on every buffered message would be a revision per message.
    let mut r = live(vec![model()]);
    produced(
        &mut r,
        serde_json::json!(10),
        "Int64",
        at(1, 0, 0),
        at(1, 0, 1),
    );
    produced(
        &mut r,
        serde_json::json!(15),
        "Int64",
        at(2, 0, 0),
        at(2, 0, 1),
    );
    r.tick(at(12, 1, 0));

    r.on_metrics("gw1", &gw_metrics(5_000), at(12, 2, 0));
    produced(
        &mut r,
        serde_json::json!(20),
        "Int64",
        at(11, 0, 0),
        at(12, 2, 1),
    );
    assert!(r.tick(at(12, 2, 2)).is_empty());
    r.on_metrics("gw1", &gw_metrics(0), at(12, 2, 10));
    assert!(!r.tick(at(12, 2, 11)).is_empty());
}

#[test]
fn a_window_with_a_carried_in_state_and_no_samples_publishes_for_the_whole_window() {
    // A change-of-value feed says nothing while a state holds. The pump that
    // was on all shift is on for all of it.
    let mut r = live(vec![model()]);
    running(&mut r, true, at(11, 0, 0), at(11, 0, 1));

    let out = r.tick(next_day(12, 1, 0));
    let uptime: Vec<serde_json::Value> = out
        .iter()
        .filter(|m| m.topic == "site/area/line/u1/kpi/uptime")
        .map(|m| body(m)["value"].clone())
        .collect();
    // Dec 2 morning (on from 11:00), Dec 2 afternoon and Dec 3 morning (on
    // throughout, the last two with no sample in them at all).
    assert_eq!(
        uptime,
        vec![
            serde_json::json!(3600.0),
            serde_json::json!(43200.0),
            serde_json::json!(43200.0)
        ]
    );
    // Only the state KPI has a basis in a window nothing happened in: a count
    // would be a zero for a shift the engine knows nothing about.
    let counts = out
        .iter()
        .filter(|m| m.topic == "site/area/line/u1/kpi/produced")
        .count();
    assert_eq!(counts, 1, "only the window that had a sample");
}

#[test]
fn a_window_with_no_samples_and_no_carried_in_state_publishes_nothing() {
    // The other half, on its own: an attribute never seen has no state to
    // carry, so a window it never spoke in has no basis. Same time, same
    // calendar, same KPI; only the carried state differs. Another attribute
    // does speak, so the windows exist and are known.
    let mut r = live(vec![model()]);
    r.on_raw(
        "raw/gw2/src2/ns=2;s=Level",
        &raw(serde_json::json!(1.5), "Double", at(11, 0, 0), 1),
        at(11, 0, 1),
    );
    let out = r.tick(next_day(12, 1, 0));
    assert!(
        !out.iter()
            .any(|m| m.topic == "site/area/line/u1/kpi/uptime"),
        "uptime published with nothing to base it on: {:?}",
        topics(&out)
    );
}

#[test]
fn a_reading_older_than_the_newest_does_not_go_through_a_rule() {
    // A rule's last value is the newest reading. An older one read as a reset
    // would re-seed it, and the next in-order reading would then step from the
    // wrong value: 50 then 110 counts 60 where the counter moved 10.
    let mut r = live(vec![model()]);
    produced(
        &mut r,
        serde_json::json!(100),
        "Int64",
        at(2, 0, 0),
        at(2, 0, 1),
    );
    produced(
        &mut r,
        serde_json::json!(50),
        "Int64",
        at(1, 0, 0),
        at(2, 0, 2),
    );
    let out = produced(
        &mut r,
        serde_json::json!(110),
        "Int64",
        at(3, 0, 0),
        at(3, 0, 1),
    );
    let event = out
        .iter()
        .find(|m| m.topic == "site/area/line/events/produced")
        .expect("the counter stepped");
    assert_eq!(body(event)["value"], 10);
}

#[test]
fn a_retained_message_ahead_of_the_backlog_does_not_make_the_backlog_late() {
    // The shape the broker outage drill found. On a reconnect the broker
    // hands over the retained message first, and it is the newest reading
    // there is; the persistent session's backlog follows, all of it older. If
    // the retained one drove the rules, every reading of the backlog would be
    // "older than the newest" and skipped, and an outage's data would be lost
    // while its window was republished unchanged.
    //
    // The retained reading is stamped after noon, which is what makes the
    // numbers tell the two implementations apart rather than only the topics.
    // Within one window they could not: a counter's deltas telescope, so the
    // skipped readings and the one big step from the retained copy sum to the
    // same total. Across the noon boundary they do not. Read as state, the
    // retained copy counts for nothing and the backlog puts 5 + 5 in the
    // morning it reopens and 5 in the afternoon. Driven through the rules, its
    // whole 15 lands in the afternoon -- 12:30 is when the retained copy was
    // stamped -- and the morning keeps the 5 it closed with. Each window pins
    // the other's mistake.
    let mut r = live(vec![model()]);
    produced(
        &mut r,
        serde_json::json!(10),
        "Int64",
        at(1, 0, 0),
        at(1, 0, 1),
    );
    produced(
        &mut r,
        serde_json::json!(15),
        "Int64",
        at(2, 0, 0),
        at(2, 0, 1),
    );
    let first = r.tick(at(12, 1, 0));
    let m = first
        .iter()
        .find(|m| m.topic == "site/area/line/u1/kpi/produced")
        .expect("the window closed on the fallback");
    assert_eq!(body(m)["value"], 5);

    // The reconnect: the retained message, stamped 12:30, then the backlog,
    // which ends on the same reading the retained copy holds. Nothing here is
    // out of order by value; only by arrival.
    let retained = r.on_raw_retained(
        "raw/gw1/src1/ns=2;s=Produced",
        &raw(serde_json::json!(30), "Int64", at(12, 30, 0), 4),
        at(13, 2, 0),
    );
    assert_eq!(
        value_on(&retained, "site/area/line/u1/state/produced"),
        Some(serde_json::json!(30)),
        "the retained message still says what the state is"
    );
    assert!(
        retained.iter().all(|m| !m.topic.contains("/events/")),
        "and is not something that happened"
    );
    produced(
        &mut r,
        serde_json::json!(20),
        "Int64",
        at(11, 0, 0),
        at(13, 2, 1),
    );
    produced(
        &mut r,
        serde_json::json!(25),
        "Int64",
        at(11, 30, 0),
        at(13, 2, 2),
    );
    produced(
        &mut r,
        serde_json::json!(30),
        "Int64",
        at(12, 30, 0),
        at(13, 2, 3),
    );

    // Past midnight, so the afternoon window closes too: both numbers are on
    // the table at once.
    let second = r.tick(next_day(0, 1, 0));
    assert_eq!(
        produced_kpi_for_window_ending(&second, at(12, 0, 0)),
        serde_json::json!(15),
        "the reopened morning: 5 before the outage, and 15 -> 20 -> 25 from \
         the backlog"
    );
    assert_eq!(
        produced_kpi_for_window_ending(&second, next_day(0, 0, 0)),
        serde_json::json!(5),
        "and the afternoon, which holds only the backlog's last step, 25 -> 30"
    );
    let morning = second
        .iter()
        .find(|m| m.topic == "site/area/line/u1/kpi/produced")
        .expect("the reopened window is republished");
    assert_eq!(body(morning)["seq"], 1);
}

/// The `produced` KPI published for the window that ended at `end`. The topic
/// carries one window's number per message and a tick can close two, so the
/// window's end -- which is the KPI's event time -- is what tells them apart.
fn produced_kpi_for_window_ending(msgs: &[Message], end: DateTime<Utc>) -> serde_json::Value {
    let stamp = end.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    msgs.iter()
        .find(|m| m.topic == "site/area/line/u1/kpi/produced" && body(m)["ts"] == stamp)
        .map(|m| body(m)["value"].clone())
        .unwrap_or_else(|| {
            panic!(
                "no produced KPI for the window ending {stamp}; published: {:?}",
                topics(msgs)
            )
        })
}

#[test]
fn a_backlog_drained_after_the_gateways_will_fired_is_counted() {
    // The other half of the broker outage drill. Stopping the broker fires the
    // gateway's last will, so the engine is told `offline` for the whole of an
    // outage during which the gateway was alive and buffering. Its `online`
    // follows, with the source `connected` since before the outage, up to ten
    // seconds after the drain has started. The buffered readings were taken
    // while the source was connected, and a KPI counts only good readings:
    // treating them as stale because of the will lost the whole outage.
    let mut r = live(vec![model()]);
    produced(
        &mut r,
        serde_json::json!(10),
        "Int64",
        at(1, 0, 0),
        at(1, 0, 1),
    );
    produced(
        &mut r,
        serde_json::json!(15),
        "Int64",
        at(2, 0, 0),
        at(2, 0, 1),
    );

    // The broker goes down at 02:30 and the will fires; the window closes on
    // the fallback while the gateway is still buffering.
    r.on_health("gw1", &health("offline", &[]), at(2, 30, 0));
    r.tick(at(12, 1, 0));

    // The broker returns; the drain begins before the gateway's `online`.
    let drained = produced(
        &mut r,
        serde_json::json!(20),
        "Int64",
        at(11, 0, 0),
        at(12, 2, 1),
    );
    assert_eq!(
        body(
            drained
                .iter()
                .find(|m| m.topic.ends_with("/events/produced"))
                .unwrap()
        )["quality"],
        "good"
    );
    produced(
        &mut r,
        serde_json::json!(25),
        "Int64",
        at(11, 30, 0),
        at(12, 2, 2),
    );
    r.on_health("gw1", &health("online", &[("src1", true)]), at(12, 2, 10));

    let kpi = r.tick(at(12, 2, 30));
    let m = kpi
        .iter()
        .find(|m| m.topic == "site/area/line/u1/kpi/produced")
        .expect("the reopened window is republished");
    assert_eq!(
        body(m)["value"],
        15,
        "5 before, then 15 -> 20 -> 25 from the backlog"
    );
    assert_eq!(body(m)["quality"], "good");
}

/// The uptime KPI's messages in a tick, with whether each was retained.
fn uptime_msgs(msgs: &[Message]) -> Vec<(serde_json::Value, bool)> {
    msgs.iter()
        .filter(|m| m.topic == "site/area/line/u1/kpi/uptime")
        .map(|m| (body(m)["value"].clone(), m.retain))
        .collect()
}

#[test]
fn a_revision_of_the_newest_window_is_retained() {
    // The retained topic shows the current value, which is the newest
    // window's: a correction to it must replace what is shown.
    let mut r = live(vec![model()]);
    running(&mut r, true, at(1, 0, 0), at(1, 0, 1));
    let first = r.tick(at(12, 1, 0));
    assert_eq!(
        uptime_msgs(&first),
        vec![(serde_json::json!(39600.0), true)]
    );

    running(&mut r, false, at(2, 0, 0), at(12, 2, 0));
    let second = r.tick(at(12, 2, 30));
    assert_eq!(
        uptime_msgs(&second),
        vec![(serde_json::json!(3600.0), true)]
    );
}

#[test]
fn a_revision_of_an_older_window_is_produced_but_not_retained() {
    // A past window's correction is a historical fact, not a current value:
    // it reaches subscribers and the historian, and the retained topic goes on
    // showing the newest window.
    let mut r = live(vec![model()]);
    running(&mut r, true, at(1, 0, 0), at(1, 0, 1));
    running(&mut r, false, at(13, 0, 0), at(13, 0, 1));
    let first = r.tick(next_day(12, 1, 0));
    // Each the newest when it was published, so each retained.
    assert_eq!(
        uptime_msgs(&first),
        vec![
            (serde_json::json!(39600.0), true),
            // On from noon, the state carried in, until the 13:00 reading.
            (serde_json::json!(3600.0), true),
            // The next morning, off throughout, with no reading in it.
            (serde_json::json!(0.0), true)
        ]
    );

    // A late reading inside the morning window, which is no longer the newest.
    running(&mut r, false, at(2, 0, 0), next_day(12, 2, 0));
    let second = r.tick(next_day(12, 2, 30));
    assert_eq!(
        uptime_msgs(&second),
        vec![(serde_json::json!(3600.0), false)],
        "the correction must be produced, and must not be retained"
    );
    let m = second
        .iter()
        .find(|m| m.topic == "site/area/line/u1/kpi/uptime")
        .unwrap();
    assert_eq!(body(m)["seq"], 3, "the fourth publication on the topic");
}

#[test]
fn a_window_reopened_before_a_crash_is_still_republished_after_the_restore() {
    let mut r = live(vec![model()]);
    produced(
        &mut r,
        serde_json::json!(10),
        "Int64",
        at(1, 0, 0),
        at(1, 0, 1),
    );
    produced(
        &mut r,
        serde_json::json!(15),
        "Int64",
        at(2, 0, 0),
        at(2, 0, 1),
    );
    r.tick(at(12, 1, 0));
    // Reopened, and not yet republished: the checkpoint is taken here.
    produced(
        &mut r,
        serde_json::json!(20),
        "Int64",
        at(11, 0, 0),
        at(12, 2, 0),
    );
    let saved = r.checkpoints(at(12, 2, 1));
    assert_eq!(saved[0].1.reopened.len(), 1);

    let restore = |cp: Checkpoint| {
        let mut r = router_with(vec![model()], HashMap::from([("m1".to_string(), cp)]));
        r.set_publishing(true);
        r.tick(at(12, 3, 0))
    };
    let out = restore(saved[0].1.clone());
    let m = out
        .iter()
        .find(|m| m.topic == "site/area/line/u1/kpi/produced")
        .expect("the revision survived the crash");
    assert_eq!(body(m)["value"], 10);
    assert_eq!(body(m)["seq"], 1);

    // Control: without the flag the restored window is closed and quiet,
    // which is the silent loss.
    let mut without = saved[0].1.clone();
    without.reopened.clear();
    assert!(restore(without)
        .iter()
        .all(|m| m.topic != "site/area/line/u1/kpi/produced"));
}

#[test]
fn late_data_for_a_window_nothing_was_ever_recorded_in_opens_it() {
    // A source with no history before an outage: no sample in the morning and
    // no state carried into it, so the morning never got an accumulator. Then
    // the afternoon closes, and the morning's buffered data arrives. It is
    // within the lateness horizon, so it is a revision of a window that was
    // passed over, and not data for a sealed one.
    let mut r = live(vec![model()]);
    running(&mut r, true, at(13, 0, 0), at(13, 0, 1));
    r.tick(next_day(12, 1, 0));
    let dropped = r.metrics().snapshot().get("late_dropped_total");

    running(&mut r, true, at(3, 0, 0), next_day(12, 2, 0));
    assert_eq!(
        r.metrics().snapshot().get("late_dropped_total"),
        dropped,
        "a window nobody recorded in is not a sealed one"
    );
    let out = r.tick(next_day(12, 2, 30));
    assert_eq!(
        uptime_msgs(&out),
        vec![(serde_json::json!(32400.0), false)],
        "on from 03:00 to the 12:00 end, produced and not retained"
    );
}

#[test]
fn a_window_nothing_was_recorded_in_is_dropped_once_past_the_horizon() {
    // The other side of the same condition: age, and only age.
    let mut r = live(vec![model()]);
    running(&mut r, true, at(13, 0, 0), at(13, 0, 1));
    let far = at(12, 0, 0) + Config::default().lateness_horizon;
    r.tick(far);
    running(&mut r, true, at(3, 0, 0), far);
    assert_eq!(r.metrics().snapshot().get("late_dropped_total"), 1.0);
}

#[test]
fn validating_a_counter_delta_rule_warns_and_does_not_reject() {
    use std::io::Write;
    #[derive(Clone, Default)]
    struct Capture(Arc<std::sync::Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
        type Writer = Capture;
        fn make_writer(&'a self) -> Capture {
            self.clone()
        }
    }
    let cap = Capture::default();
    let sub = tracing_subscriber::fmt().with_writer(cap.clone()).finish();
    tracing::subscriber::with_default(sub, || {
        modelling::model::validate(&model()).expect("a counter_delta model is still valid");
    });
    let log = String::from_utf8(cap.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.contains("WARN") && log.contains("i64::MAX"),
        "no warning about the unsigned gap: {log:?}"
    );
}

// --- lineage ---------------------------------------------------------------

#[test]
fn an_event_carries_the_raw_topic_that_produced_it() {
    // The design says every published value has lineage. An event comes from
    // exactly one rule over exactly one attribute, so there is exactly one
    // raw topic to carry and no excuse for carrying its own.
    let mut r = live(vec![model()]);
    produced(
        &mut r,
        serde_json::json!(10),
        "Int64",
        at(1, 0, 0),
        at(1, 0, 1),
    );
    let out = produced(
        &mut r,
        serde_json::json!(12),
        "Int64",
        at(1, 0, 5),
        at(1, 0, 6),
    );
    let event = out
        .iter()
        .find(|m| m.topic == "site/area/line/events/produced")
        .expect("the counter stepped, so the rule emitted");
    assert_eq!(body(event)["source"], "raw/gw1/src1/ns=2;s=Produced");
    assert_eq!(body(event)["value"], 2);
    assert!(!event.retain, "events are not retained");
}

#[test]
fn a_kpi_carries_its_own_path_because_it_aggregates_many_raw_topics() {
    let mut r = live(vec![model()]);
    running(&mut r, true, at(11, 59, 0), at(11, 59, 1));
    running(&mut r, false, at(13, 0, 0), at(13, 0, 1));
    let sealed = r.tick(at(13, 0, 2));
    let kpi = sealed
        .iter()
        .find(|m| m.topic == "site/area/line/u1/kpi/uptime")
        .expect("the window sealed");
    assert_eq!(body(kpi)["source"], "site/area/line/u1/kpi/uptime");
}

// --- the draining signal ---------------------------------------------------

/// Brings a router to the point where the morning window would seal.
fn ready_to_seal() -> Router {
    let mut r = live(vec![model()]);
    running(&mut r, true, at(11, 59, 0), at(11, 59, 1));
    running(&mut r, false, at(13, 0, 0), at(13, 0, 1));
    r
}

#[test]
fn a_gateway_reporting_a_backlog_blocks_sealing_until_it_drains() {
    let mut r = ready_to_seal();
    r.on_metrics("gw1", &gw_metrics(5_000), at(13, 0, 2));
    assert!(
        r.tick(at(13, 0, 3)).is_empty(),
        "a draining gateway is about to deliver event time inside this window"
    );
    r.on_metrics("gw1", &gw_metrics(0), at(13, 0, 4));
    assert!(!r.tick(at(13, 0, 5)).is_empty());
}

#[test]
fn a_draining_gateway_that_stops_reporting_stops_blocking() {
    // A gateway that reports a backlog and then dies would otherwise block
    // every window seal for good: a silent no-KPI failure with nothing in the
    // log. The depth reading expires.
    let mut r = ready_to_seal();
    r.on_metrics("gw1", &gw_metrics(5_000), at(13, 0, 0));

    let stale_after = Config::default().drain_stale_after;
    assert!(
        r.tick(at(13, 0, 0) + stale_after - Duration::seconds(1))
            .is_empty(),
        "one second short of the bound, the reading still blocks"
    );
    assert!(
        !r.tick(at(13, 0, 0) + stale_after).is_empty(),
        "at the bound, a depth reading nobody has refreshed stops blocking"
    );
}

#[test]
fn a_gateway_this_model_does_not_use_cannot_block_its_windows() {
    // `sealable` blocks on any draining gateway in the watermark, which is
    // only correct if the caller feeds it this model's gateways alone.
    let mut r = ready_to_seal();
    r.on_metrics("gw9", &gw_metrics(5_000), at(13, 0, 2));
    assert!(
        !r.tick(at(13, 0, 3)).is_empty(),
        "another model's gateway draining is not this model's problem"
    );
}

#[test]
fn the_engines_own_meta_topics_are_ignored() {
    // The engine subscribes to `_meta/+/metrics` and publishes its own, so it
    // receives its own reports. Reading them as a gateway's would let the
    // engine block its own windows. The model here names a gateway "modelling"
    // -- the only way the engine's own reports could reach a model at all --
    // so that the guard is what is being tested and not the fact that no model
    // uses that name.
    let mut m = model();
    for a in &mut m.attributes {
        if a.gateway == "gw1" {
            a.gateway = broker::SERVICE.into();
            a.raw_topic = a.raw_topic.replacen("raw/gw1/", "raw/modelling/", 1);
        }
    }
    let mut r = live(vec![m]);
    r.on_raw(
        "raw/modelling/src1/ns=2;s=Running",
        &raw(serde_json::json!(true), "Boolean", at(11, 59, 0), 1),
        at(11, 59, 1),
    );
    r.on_raw(
        "raw/modelling/src1/ns=2;s=Running",
        &raw(serde_json::json!(false), "Boolean", at(13, 0, 0), 2),
        at(13, 0, 1),
    );
    r.on_metrics(broker::SERVICE, &gw_metrics(5_000), at(13, 0, 2));
    r.on_health(broker::SERVICE, &health("offline", &[]), at(13, 0, 2));
    assert!(!r.tick(at(13, 0, 3)).is_empty());
    assert!(
        r.on_raw(
            "raw/modelling/src1/ns=2;s=Running",
            &raw(serde_json::json!(true), "Boolean", at(13, 0, 4), 3),
            at(13, 0, 5),
        )
        .iter()
        .all(|m| body(m)["quality"] == "good"),
        "the engine's own offline report must not mark a model's attributes stale"
    );
}

#[test]
fn every_gateway_holds_its_windows_until_it_has_reported_a_depth() {
    // The gateway publishes `buffer_depth` every ten seconds, so for up to ten
    // seconds after a reconnection the engine cannot tell a draining gateway
    // from a quiet one. Assuming the worst until each has spoken is what stops
    // an hour-old window sealing in that gap.
    let mut r = ready_to_seal();
    r.on_connected(at(13, 0, 2));
    assert!(r.tick(at(13, 0, 3)).is_empty());
    r.on_metrics("gw1", &gw_metrics(0), at(13, 0, 4));
    assert!(
        r.tick(at(13, 0, 5)).is_empty(),
        "gw2 has not reported yet, and it feeds this model too"
    );
    r.on_metrics("gw2", &gw_metrics(0), at(13, 0, 6));
    assert!(!r.tick(at(13, 0, 7)).is_empty());
}

// --- the per-model sealing fallback ---------------------------------------

#[test]
fn a_model_can_set_its_own_closing_fallback() {
    let mut m = model();
    m.sealing_fallback_s = Some(5.0);
    let mut r = live(vec![m]);
    running(&mut r, true, at(11, 59, 0), at(11, 59, 1));
    running(&mut r, false, at(13, 0, 0), at(13, 0, 1));
    r.tick(at(13, 0, 2)); // the morning window seals on event time

    // Nothing has arrived since 13:00, so by the next day the only source has
    // idled out and the afternoon window can only seal on the fallback. Its
    // end is midnight.
    let end = next_day(0, 0, 0);
    assert!(
        r.tick(end + Duration::seconds(4)).is_empty(),
        "four seconds is inside this model's five-second fallback"
    );
    assert!(
        !r.tick(end + Duration::seconds(5)).is_empty(),
        "at five seconds the model's own fallback seals it; the 60-second \
         default would hold it another 55"
    );
}

// --- staleness, the seam between Task 7 and Task 8 ------------------------

#[test]
fn a_gateway_going_offline_republishes_its_attributes_as_stale() {
    // on_health returns AttrIds, state_message needs a Value, and the last
    // published value is the only thing that joins them.
    let mut r = live(vec![model()]);
    running(&mut r, true, at(1, 0, 0), at(1, 0, 1));

    let out = r.on_health("gw1", &health("offline", &[]), at(1, 0, 2));
    let m = out
        .iter()
        .find(|m| m.topic == "site/area/line/u1/state/running")
        .expect("the attribute gw1 feeds is republished");
    let j = body(m);
    assert_eq!(j["quality"], "stale");
    assert_eq!(j["value"], true, "the value is the last one published");
    assert_eq!(
        j["ts"],
        at(1, 0, 0).to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "a stale republish keeps the event time; `now` would invent one"
    );
    assert!(m.retain);

    // gw2's attribute is untouched, and nothing is published for an attribute
    // that has never had a value.
    assert!(!topics(&out).contains(&"site/area/line/u2/state/level".to_string()));
    assert!(!topics(&out).contains(&"site/area/line/u1/state/produced".to_string()));

    // Recovery marks it good again.
    let back = r.on_health("gw1", &health("online", &[("src1", true)]), at(1, 0, 3));
    assert_eq!(
        body(
            back.iter()
                .find(|m| m.topic == "site/area/line/u1/state/running")
                .expect("recovery republishes")
        )["quality"],
        "good"
    );
}

#[test]
fn a_disconnected_source_stops_holding_its_window_open() {
    // health's `connected` flag is the hard signal: a source the gateway says
    // is gone cannot be waited for. Every other way a source can stop holding
    // a window is kept out of this test, so only the flag can explain the
    // change: src2 is recent, so the idle timeout has not fired, and src1 has
    // gone past the end, so the window is waiting on src2 alone. One the
    // gateway no longer speaks of was turned off, and is as gone.
    for gone in [&[("src2", false)][..], &[]] {
        let mut r = live(vec![model()]);
        running(&mut r, true, at(11, 0, 0), at(11, 0, 1));
        r.on_raw(
            "raw/gw2/src2/ns=2;s=Level",
            &raw(serde_json::json!(1.5), "Double", at(11, 58, 0), 1),
            at(11, 58, 1),
        );
        running(&mut r, false, at(12, 0, 30), at(12, 0, 31));

        let now = at(12, 0, 35);
        assert!(
            now - at(11, 58, 0) < Config::default().idle_after,
            "the premise: src2 has not idled out"
        );
        assert!(
            r.tick(now).is_empty(),
            "src2 is connected and recent, so it still holds the window"
        );

        r.on_health("gw2", &health("online", gone), at(12, 0, 36));
        assert!(!r.tick(at(12, 0, 37)).is_empty());
    }
}

#[test]
fn a_reading_that_arrives_keeps_the_quality_it_was_published_with() {
    // `offline` on a gateway's health is its connection to the broker, which
    // a broker restart drops for every client at once. A reading that arrives
    // from a gateway the engine has been told is offline was taken while the
    // gateway was collecting, and is as good as it was published. What a
    // gateway that is genuinely gone gets is the republish of its attributes
    // as stale (see the test of that), and it sends no readings.
    let mut r = live(vec![model()]);
    r.on_health("gw1", &health("offline", &[]), at(1, 0, 1));
    let out = running(&mut r, true, at(1, 0, 2), at(1, 0, 3));
    assert_eq!(body(&out[0])["quality"], "good");

    // And one the gateway itself published as stale stays stale.
    let stale = serde_json::json!({
        "value": false, "type": "Boolean", "quality": "stale",
        "ts": at(1, 0, 5).to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "gw_ts": at(1, 0, 5).to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "seq": 2,
    });
    let out = r.on_raw(
        "raw/gw1/src1/ns=2;s=Running",
        stale.to_string().as_bytes(),
        at(1, 0, 6),
    );
    assert_eq!(body(&out[0])["quality"], "stale");
}

#[test]
fn event_time_is_never_allowed_past_wall_clock() {
    // A PLC with an unsynchronised clock can stamp a reading hours ahead. If
    // that advanced the watermark every open window would seal at once, and if
    // it opened a window of its own the reading would be filed under a shift
    // that has not begun. It is recorded as the present, and counted.
    let mut r = live(vec![model()]);
    let out = running(&mut r, true, at(13, 0, 0), at(11, 0, 0));
    assert_eq!(
        body(&out[0])["ts"],
        at(11, 0, 0).to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    );
    assert_eq!(r.metrics().snapshot().get("future_timestamps_total"), 1.0);
    let cps = r.checkpoints(at(11, 0, 1));
    assert_eq!(
        cps[0].1.watermark.per_source[&SourceId("src1".into())],
        at(11, 0, 0)
    );
    assert_eq!(cps[0].1.windows.len(), 1);
    let (key, _) = cps[0].1.windows.iter().next().unwrap();
    assert_eq!(
        *key,
        modelling::window::window_for(&model().shifts, at(11, 0, 0))
    );
}

// --- the unsigned counter gap ---------------------------------------------

#[test]
fn a_counter_at_i64_max_still_counts() {
    // The top of the signed range. i64::MAX - 5 and i64::MAX both round to
    // 2^63 as doubles, so a counter read through `num` sees a delta of zero
    // here; an exact read sees five. This is the control for the unsigned test
    // below: it shows the signed range is exact right up to its edge.
    let mut r = live(vec![model()]);
    produced(
        &mut r,
        serde_json::json!(i64::MAX - 5),
        "Int64",
        at(1, 0, 0),
        at(1, 0, 1),
    );
    let out = produced(
        &mut r,
        serde_json::json!(i64::MAX),
        "Int64",
        at(1, 0, 1),
        at(1, 0, 2),
    );
    let event = out
        .iter()
        .find(|m| m.topic == "site/area/line/events/produced")
        .expect("a five-step delta at the top of the range still counts");
    assert_eq!(body(event)["value"], 5);
}

#[test]
fn an_unsigned_counter_above_i64_max_is_counted_rather_than_silently_dropped() {
    // Value has no unsigned variant, so such a reading cannot become an Int
    // and counter_delta never matches it. It is a real gap; what is not
    // acceptable is that it is invisible.
    let mut r = live(vec![model()]);
    produced(
        &mut r,
        serde_json::json!(9_223_372_036_854_775_808u64),
        "UInt64",
        at(1, 0, 0),
        at(1, 0, 1),
    );
    let out = produced(
        &mut r,
        serde_json::json!(9_223_372_036_854_775_818u64),
        "UInt64",
        at(1, 0, 2),
        at(1, 0, 3),
    );
    assert!(
        !topics(&out).contains(&"site/area/line/events/produced".to_string()),
        "the gap is real: no delta can be computed"
    );
    assert_eq!(
        r.metrics().snapshot().get("unrepresentable_values_total"),
        2.0,
        "both readings have to be counted so an operator can find the gap"
    );
}

#[test]
fn counters_above_two_to_the_53_count_exactly() {
    // 2^53 + 1 is the first integer a double cannot hold: it rounds to 2^53,
    // and 2^53 + 3 rounds to 2^53 + 4. A counter read through `num` therefore
    // steps by 4 where the true step is 2, and a boundary at i64::MAX cannot
    // see it, because there the wrong read and the right one saturate alike.
    let base = 9_007_199_254_740_993i64;
    let mut r = live(vec![model()]);
    produced(
        &mut r,
        serde_json::json!(base),
        "Int64",
        at(1, 0, 0),
        at(1, 0, 1),
    );
    let out = produced(
        &mut r,
        serde_json::json!(base + 2),
        "Int64",
        at(1, 0, 2),
        at(1, 0, 3),
    );
    let event = out
        .iter()
        .find(|m| m.topic == "site/area/line/events/produced")
        .expect("the counter stepped");
    assert_eq!(body(event)["value"], 2);
}

// --- unmapped topics ------------------------------------------------------

#[test]
fn shutdown_reports_the_unmapped_remainder() {
    // Most of raw/# maps to nothing, so unmapped topics are counted and
    // reported on an interval. Without a flush the last interval's count is
    // lost whenever unmapped traffic stops -- which is exactly what a
    // shutdown is.
    let mut r = live(vec![model()]);
    for i in 0..4 {
        let out = r.on_raw(
            "raw/gw1/src1/ns=2;s=NotInTheModel",
            &raw(serde_json::json!(i), "Int64", at(1, 0, i as u32), 1),
            at(1, 0, 10),
        );
        assert!(out.is_empty());
    }
    // The first one reported immediately; three are still held.
    assert_eq!(r.shutdown(), Some(3));
    assert_eq!(r.shutdown(), None, "a second shutdown has nothing left");
}

// --- the envelope contract ------------------------------------------------

#[test]
fn every_message_the_router_publishes_validates_against_the_envelope_schema() {
    let schema: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../schemas/uns-envelope.schema.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();

    let mut r = live(vec![model()]);
    let mut all = Vec::new();
    all.extend(running(&mut r, true, at(11, 0, 0), at(11, 0, 1)));
    all.extend(produced(
        &mut r,
        serde_json::json!(10),
        "Int64",
        at(11, 0, 2),
        at(11, 0, 3),
    ));
    all.extend(produced(
        &mut r,
        serde_json::json!(14),
        "Int64",
        at(11, 0, 4),
        at(11, 0, 5),
    ));
    all.extend(r.on_raw(
        "raw/gw2/src2/ns=2;s=Level",
        &raw(serde_json::json!(1.5), "Double", at(11, 0, 6), 1),
        at(11, 0, 7),
    ));
    all.extend(running(&mut r, false, at(13, 0, 0), at(13, 0, 1)));
    // Sealed while the gateway is still online, so a KPI is in the set: an
    // offline gateway would leave nothing contributing and the window waiting
    // on the fallback instead.
    let sealed = r.tick(at(13, 0, 2));
    assert!(
        sealed.iter().any(|m| m.topic.contains("/kpi/")),
        "the scenario must seal a window, or the KPI envelope is never checked"
    );
    all.extend(sealed);
    all.extend(r.on_health("gw1", &health("offline", &[]), at(13, 0, 3)));

    for kind in ["/state/", "/events/", "/kpi/"] {
        assert!(
            all.iter().any(|m| m.topic.contains(kind)),
            "the scenario published no {kind} message, so that envelope is unchecked"
        );
    }
    assert!(
        all.iter().any(|m| body(m)["quality"] == "stale"),
        "no stale republish was validated"
    );
    for m in &all {
        let j = body(m);
        assert!(validator.is_valid(&j), "{} published {j}", m.topic);
        assert!(j.get("seq").is_some(), "{} has no seq", m.topic);
        assert_eq!(j["model"], "m1", "{} carries no model revision", m.topic);
    }
}

// --- several models on one binary ----------------------------------------

#[test]
fn two_models_with_disjoint_roots_and_sources_stay_disjoint() {
    // Named for the configuration it exercises, not the property it suggests.
    // It was called `two_models_run_side_by_side_without_touching_each_other`,
    // which reads as though model isolation were settled — and a reviewer
    // scanning the suite crossed it off on that basis. Every assertion here is
    // real, but the two models are given disjoint roots, gateways and sources,
    // which is isolation in the configuration where isolation is easy. The one
    // interference that actually happens in operation is two revisions of the
    // SAME model, sharing every topic; that is
    // `two_revisions_of_one_model_do_not_both_publish_to_its_topics` below.
    let mut other = model();
    other.revision = "m2".into();
    other.root = "other/area/line".into();
    for a in &mut other.attributes {
        a.path = a.path.replacen("site/", "other/", 1);
        a.gateway = "gw3".into();
        a.raw_topic = a.raw_topic.replacen("raw/gw1/", "raw/gw3/", 1);
        a.raw_topic = a.raw_topic.replacen("raw/gw2/", "raw/gw3/", 1);
        a.source = "src9".into();
        a.raw_topic = a
            .raw_topic
            .replacen("/src1/", "/src9/", 1)
            .replacen("/src2/", "/src9/", 1);
    }
    for k in &mut other.kpis {
        k.path = k.path.replacen("site/", "other/", 1);
    }

    let mut r = live(vec![model(), other]);
    let out = running(&mut r, true, at(1, 0, 0), at(1, 0, 1));
    assert_eq!(topics(&out), vec!["site/area/line/u1/state/running"]);

    let out = r.on_raw(
        "raw/gw3/src9/ns=2;s=Running",
        &raw(serde_json::json!(true), "Boolean", at(1, 0, 2), 1),
        at(1, 0, 3),
    );
    assert_eq!(topics(&out), vec!["other/area/line/u1/state/running"]);
    assert_eq!(body(&out[0])["model"], "m2");
}

// --- checkpointing -------------------------------------------------------

#[test]
fn a_checkpoint_is_captured_for_every_model_under_its_revision() {
    let mut other = model();
    other.revision = "m2".into();
    other.root = "other/area/line".into();
    for a in &mut other.attributes {
        a.path = a.path.replacen("site/", "other/", 1);
    }
    for k in &mut other.kpis {
        k.path = k.path.replacen("site/", "other/", 1);
    }
    let mut r = live(vec![model(), other]);
    running(&mut r, true, at(1, 0, 0), at(1, 0, 1));

    let saved = r.checkpoints(at(1, 0, 2));
    let names: Vec<&str> = saved.iter().map(|(m, _)| m.as_str()).collect();
    assert_eq!(names, vec!["m1", "m2"]);
    let (_, cp) = &saved[0];
    assert_eq!(
        cp.watermark.per_source[&SourceId("src1".into())],
        at(1, 0, 0)
    );
    assert_eq!(cp.saved_at, at(1, 0, 2));
    assert!(cp
        .last_value
        .contains_key("site/area/line/u1/state/running"));
}

#[test]
fn a_restored_checkpoint_resumes_seq_and_the_drop_if_older_memory() {
    let mut cp = checkpoint_with(Watermark::default(), at(1, 0, 0));
    cp.seq.insert("site/area/line/u1/state/running".into(), 41);
    cp.last_ts
        .insert("site/area/line/u1/state/running".into(), at(1, 0, 0));
    cp.last_value
        .insert("site/area/line/u1/state/running".into(), Value::Bool(true));

    let mut r = router_with(vec![model()], HashMap::from([("m1".to_string(), cp)]));
    r.set_publishing(true);
    // Older than the restored event time: dropped, as before the restart.
    assert!(running(&mut r, false, at(0, 30, 0), at(2, 0, 0)).is_empty());
    let out = running(&mut r, false, at(1, 30, 0), at(2, 0, 0));
    assert_eq!(body(&out[0])["seq"], 42);
}

#[test]
fn a_restored_checkpoint_seeds_the_state_a_window_begins_in() {
    // The last published value is the only memory of what the plant was doing
    // before the restart, and a window that opens after it must start from
    // that state rather than from nothing.
    let mut cp = checkpoint_with(Watermark::default(), at(11, 0, 0));
    cp.last_ts
        .insert("site/area/line/u1/state/running".into(), at(11, 0, 0));
    cp.last_value
        .insert("site/area/line/u1/state/running".into(), Value::Bool(true));

    let mut r = router_with(vec![model()], HashMap::from([("m1".to_string(), cp)]));
    r.set_publishing(true);
    // The first sample after the restart arrives in the afternoon window.
    running(&mut r, false, at(13, 0, 0), at(13, 0, 1));
    running(&mut r, true, next_day(0, 30, 0), next_day(0, 30, 1));
    let sealed = r.tick(next_day(0, 30, 2));
    assert_eq!(
        value_on(&sealed, "site/area/line/u1/kpi/uptime"),
        Some(serde_json::json!(3600.0)),
        "it was running when the window opened at noon"
    );
}

// --- the broker's own settings -------------------------------------------

#[test]
fn the_engine_subscribes_to_raw_and_both_meta_namespaces() {
    let filters: Vec<&str> = broker::SUBSCRIBE_FILTERS.to_vec();
    assert!(filters.contains(&"raw/#"));
    assert!(filters.contains(&"_meta/+/health"));
    assert!(filters.contains(&"_meta/+/metrics"));
    assert!(
        !filters.contains(&"#"),
        "subscribing to everything would feed the engine its own output"
    );
}

#[test]
fn a_topic_is_classified_by_namespace() {
    use broker::Inbound;
    assert!(matches!(
        broker::classify("raw/gw1/src1/ns=2;s=X"),
        Inbound::Raw
    ));
    assert!(matches!(
        broker::classify("_meta/gw1/health"),
        Inbound::Health("gw1")
    ));
    assert!(matches!(
        broker::classify("_meta/gw1/metrics"),
        Inbound::Metrics("gw1")
    ));
    assert!(matches!(
        broker::classify("site/area/line/u1/state/running"),
        Inbound::Ignore
    ));
    assert!(matches!(
        broker::classify("config/gw1/desired"),
        Inbound::Ignore
    ));
}

#[test]
fn a_retained_raw_delivery_is_dispatched_to_the_retained_path() {
    use broker::Dispatch;
    // The retain flag on a delivered publish is the only thing that tells the
    // broker's retained copy from a live forward or one the persistent session
    // queued, and reading it is the whole production wiring of
    // `Router::on_raw_retained`: a retained delivery arrives ahead of the
    // backlog and must not drive the rules. It lived in one line of the
    // binary, where no unit test could reach it -- deleting it failed nothing
    // short of the broker-outage drill.
    assert_eq!(
        broker::dispatch("raw/gw1/src1/ns=2;s=X", true),
        Dispatch::RawRetained
    );
    assert_eq!(
        broker::dispatch("raw/gw1/src1/ns=2;s=X", false),
        Dispatch::Raw,
        "a live forward, and one the persistent session queued, carry the true \
         sequence and must drive the rules"
    );
    // The gateways publish health and metrics retained, so the flag is set on
    // every one the broker hands over at a reconnect. It must change nothing
    // there: a gateway's health read as "state only" would never be acted on.
    assert_eq!(
        broker::dispatch("_meta/gw1/health", true),
        Dispatch::Health("gw1")
    );
    assert_eq!(
        broker::dispatch("_meta/gw1/metrics", true),
        Dispatch::Metrics("gw1")
    );
    assert_eq!(
        broker::dispatch("site/area/line/u1/state/running", true),
        Dispatch::Ignore,
        "the engine's own retained output is not fed back in"
    );
}

#[test]
fn the_engines_session_outlives_an_outage() {
    let options = broker::options(broker::Settings {
        host: "mosquitto".into(),
        port: 8883,
        ca: Vec::new(),
        cert: Vec::new(),
        key: Vec::new(),
        will_payload: br#"{"status":"offline"}"#.to_vec(),
    });
    assert!(
        !options.clean_start(),
        "a clean start would discard everything published while the engine \
         was down, and the live stream is its primary source"
    );
    let expiry = options
        .connect_properties()
        .and_then(|p| p.session_expiry_interval)
        .expect("a session expiry is set");
    assert!(expiry >= 86_400, "session expiry is {expiry} s");
    assert!(
        options.max_packet_size().expect("a packet limit") >= 1024 * 1024,
        "an oversized retained message is redelivered on every reconnect, so \
         the failure is a permanent loop rather than one dropped message"
    );
}

#[test]
fn the_meta_topics_name_the_service() {
    assert_eq!(broker::health_topic(), "_meta/modelling/health");
    assert_eq!(broker::metrics_topic(), "_meta/modelling/metrics");
}

// --- model validation the follow-ups asked for ---------------------------

#[test]
fn more_shift_starts_than_a_window_key_can_hold_is_rejected() {
    // WindowKey.seq_in_day is a u8, so it numbers 0..=255: 256 windows fit and
    // the 257th start on a local date would collide with the first, two
    // windows silently sharing one key.
    let starts = |n: i64| -> Vec<NaiveTime> {
        (0..n)
            .map(|i| NaiveTime::from_hms_opt(0, 0, 0).unwrap() + Duration::minutes(i * 5))
            .collect()
    };

    let mut m = model();
    m.shifts.starts = starts(257);
    let problems = modelling::model::validate(&m).expect_err("257 starts is one too many");
    assert!(
        problems.iter().any(|p| p.contains("shifts")),
        "the problem must name the calendar: {problems:?}"
    );

    // 256 is the last count that fits, so it must still be accepted. The
    // boundary is tested from both sides: a cap of 255 or of 257 fails one.
    let mut ok = model();
    ok.shifts.starts = starts(256);
    assert_eq!(ok.shifts.starts.len(), 256);
    modelling::model::validate(&ok).expect("256 starts still key uniquely");
}

#[test]
fn an_unusable_sealing_fallback_is_rejected() {
    for bad in [0.0, -1.0, f64::NAN] {
        let mut m = model();
        m.sealing_fallback_s = Some(bad);
        let problems =
            modelling::model::validate(&m).expect_err("a fallback of {bad} is not a horizon");
        assert!(
            problems.iter().any(|p| p.contains("sealing_fallback_s")),
            "{problems:?}"
        );
    }
    let mut m = model();
    m.sealing_fallback_s = Some(5.0);
    modelling::model::validate(&m).expect("five seconds is a horizon");
}

// --- replay, with two models and a redelivery -----------------------------

fn replay_row(topic: &str, ts: DateTime<Utc>, n: i64, seq: i64) -> StoredRow {
    StoredRow {
        topic: topic.into(),
        time: ts,
        num: Some(n as f64),
        num_i64: Some(n),
        txt: None,
        quality: 0,
        seq,
        read_at: ts,
    }
}

const PRODUCED: &str = "raw/gw1/src1/ns=2;s=Produced";

/// An engine that was running until `from`, and starts again.
fn restarted(from: DateTime<Utc>) -> Router {
    let mut w = Watermark::default();
    w.per_source.insert(SourceId("src1".into()), from);
    let mut cp = checkpoint_with(w, from);
    cp.seq.insert("site/area/line/u1/state/produced".into(), 6);
    router_with(vec![model()], HashMap::from([("m1".to_string(), cp)]))
}

#[test]
fn a_restart_publishes_what_happened_meanwhile_once_and_in_order() {
    let mut r = restarted(at(1, 0, 0));
    for (s, n) in [(1, 100), (2, 140), (3, 150), (4, 0)] {
        let row = replay_row(PRODUCED, at(2, 0, s), n, i64::from(s));
        assert!(r.on_replay_row(&row, at(3, 0, 0)).is_empty());
    }
    r.set_publishing(true);
    let out = r.flush_replayed();
    let said: Vec<_> = out
        .iter()
        .map(|m| {
            let b = body(m);
            let name = m.topic.rsplit('/').nth(1).unwrap().to_string();
            (
                name,
                b["value"].as_i64().unwrap(),
                b["seq"].as_i64().unwrap(),
            )
        })
        .collect();
    let said: Vec<_> = said.iter().map(|(n, v, s)| (n.as_str(), *v, *s)).collect();
    assert_eq!(
        said,
        [
            ("state", 100, 7),
            ("state", 140, 8),
            ("events", 40, 0),
            ("state", 150, 9),
            ("events", 10, 1),
            ("state", 0, 10),
        ]
    );
    assert_eq!(body(&out[2])["ts"], "2026-12-02T02:00:02.000Z");
    assert!(r.flush_replayed().is_empty(), "it is published once");
}

#[test]
fn more_than_can_be_held_still_leaves_every_topic_its_newest_value() {
    let mut r = restarted(at(1, 0, 0));
    let mut on = replay_row("raw/gw1/src1/ns=2;s=Running", at(1, 0, 1), 1, 1);
    on.num_i64 = None;
    r.on_replay_row(&on, at(23, 0, 0));
    for n in 0..60_000 {
        let ts = at(2, 0, 0) + chrono::Duration::milliseconds(n);
        r.on_replay_row(&replay_row(PRODUCED, ts, n, n), at(23, 0, 0));
    }
    let lost = r.metrics().snapshot().get("replay_unpublished_total");
    assert_eq!(
        lost, 20_000.0,
        "a state and an event each, but for the first"
    );
    r.set_publishing(true);
    let out = r.flush_replayed();
    let last = |topic: &str| out.iter().rfind(|m| m.topic == topic).map(body);
    let running = last("site/area/line/u1/state/running").expect("the one that was dropped");
    assert_eq!(running["value"], true);
    let produced = last("site/area/line/u1/state/produced").unwrap();
    assert_eq!(produced["value"], 59_999);
}

#[test]
fn what_is_rebuilt_without_a_checkpoint_announces_no_old_event() {
    let mut r = router_with(vec![model()], HashMap::new());
    for (s, n) in [(1, 100), (2, 140), (3, 150)] {
        r.on_replay_row(&replay_row(PRODUCED, at(2, 0, s), n, 1), at(3, 0, 0));
    }
    r.set_publishing(true);
    let out = r.flush_replayed();
    assert_eq!(topics(&out), ["site/area/line/u1/state/produced"]);
    assert_eq!(body(&out[0])["value"], 150);
}

/// The device's clock is two hours behind, and nothing is late.
#[test]
fn a_value_says_when_it_was_read_and_not_only_what_the_device_says() {
    let mut r = live(vec![model()]);
    let mut reading: serde_json::Value =
        serde_json::from_slice(&raw(serde_json::json!(5), "Int64", at(1, 0, 0), 1)).unwrap();
    reading["gw_ts"] = serde_json::json!("2026-12-02T03:00:00.000Z");
    let out = r.on_raw(PRODUCED, reading.to_string().as_bytes(), at(3, 0, 1));
    assert_eq!(body(&out[0])["ts"], "2026-12-02T01:00:00.000Z");
    assert_eq!(body(&out[0])["gw_ts"], "2026-12-02T03:00:00.000Z");
    let stale = r.on_health("gw1", &health("offline", &[]), at(3, 5, 0));
    assert_eq!(body(&stale[0])["quality"], "stale");
    assert_eq!(body(&stale[0])["gw_ts"], "2026-12-02T03:00:00.000Z");
}

#[test]
fn a_models_replay_does_not_feed_another_model_what_it_already_folded() {
    // Two models read one raw topic. Each leg reads from its own model's
    // watermark, but a row read for the older one reaches every model that
    // maps the topic. The model whose checkpoint is later has folded it
    // already, and taking it again would count it twice.
    let mut other = model();
    other.revision = "m2".into();
    other.root = "other/area/line".into();
    for a in &mut other.attributes {
        a.path = a.path.replacen("site/", "other/", 1);
    }
    for k in &mut other.kpis {
        k.path = k.path.replacen("site/", "other/", 1);
    }
    let cp = |from: DateTime<Utc>| {
        let mut w = Watermark::default();
        w.per_source.insert(SourceId("src1".into()), from);
        checkpoint_with(w, at(5, 0, 0))
    };
    let mut r = router_with(
        vec![model(), other],
        HashMap::from([
            ("m1".to_string(), cp(at(1, 0, 0))),
            ("m2".to_string(), cp(at(3, 0, 0))),
        ]),
    );
    for (ts, n, seq) in [(at(2, 0, 0), 100, 1), (at(4, 0, 0), 110, 2)] {
        r.on_replay_row(&replay_row(PRODUCED, ts, n, seq), at(5, 0, 0));
    }
    r.set_publishing(true);
    produced(
        &mut r,
        serde_json::json!(110),
        "Int64",
        at(13, 0, 0),
        at(13, 0, 1),
    );
    let sealed = r.tick(at(13, 0, 2));

    // m1 read both rows: 100 seeds the rule, 110 steps it by 10.
    assert_eq!(
        value_on(&sealed, "site/area/line/u1/kpi/produced"),
        Some(serde_json::json!(10))
    );
    // m2's checkpoint was at 03:00, so the 02:00 row was never its to take:
    // it sees only 110, which seeds its rule and counts nothing.
    assert_eq!(
        value_on(&sealed, "other/area/line/u1/kpi/produced"),
        Some(serde_json::json!(0)),
        "m2 folded a row that was older than its own watermark"
    );
}

#[test]
fn a_message_the_replay_already_folded_is_not_folded_again_when_it_arrives_live() {
    // The broker's persistent session can deliver again what the historian
    // stored and the replay read. A counter rule would count it twice: an
    // older reading looks like a reset and re-seeds the rule, and the newer one
    // that follows then steps from the old value all over again.
    let mut r = router_with(vec![model()], HashMap::new());
    r.on_replay_row(&replay_row(PRODUCED, at(1, 0, 0), 100, 1), at(4, 0, 0));
    r.on_replay_row(&replay_row(PRODUCED, at(2, 0, 0), 140, 2), at(4, 0, 0));
    r.set_publishing(true);

    for (ts, n, seq) in [(at(1, 0, 0), 100, 1), (at(2, 0, 0), 140, 2)] {
        let out = r.on_raw(
            PRODUCED,
            &raw(serde_json::json!(n), "Int64", ts, seq),
            at(4, 0, 1),
        );
        // What this test is for: the row must not be folded a second time.
        // The count KPI is fed by `produced` events and nothing else, so a
        // second fold reaches it as an emission here.
        assert!(
            !out.iter().any(|m| m.topic.contains("/events/")),
            "the redelivery was folded a second time: {:?}",
            topics(&out)
        );
        // And nothing is republished on the retained state topic: the value
        // and its event time are the ones already published, and a second
        // retained message with a fresh `seq` is a stored row saying the
        // value changed when it did not.
        assert!(
            !out.iter().any(|m| m.topic.contains("/state/")),
            "the redelivery republished the retained state: {:?}",
            topics(&out)
        );
    }
    assert_eq!(
        r.metrics().snapshot().get("duplicates_dropped_total"),
        2.0,
        "a dropped redelivery has to be counted"
    );

    // A genuinely new reading still goes through, and steps from 140.
    r.on_raw(
        PRODUCED,
        &raw(serde_json::json!(150), "Int64", at(3, 0, 0), 3),
        at(4, 0, 2),
    );
    produced(
        &mut r,
        serde_json::json!(150),
        "Int64",
        at(13, 0, 0),
        at(13, 0, 1),
    );
    let sealed = r.tick(at(13, 0, 2));
    assert_eq!(
        value_on(&sealed, "site/area/line/u1/kpi/produced"),
        Some(serde_json::json!(50)),
        "40 from the replay and 10 live, and nothing twice"
    );
}

#[test]
fn nothing_seals_while_publishing_is_off_and_everything_due_seals_once_it_is_on() {
    // Replay does not seal: that is how the lateness horizon stays off through
    // it. The windows it rebuilt are sealed and published afterwards, which is
    // right, since the engine was down when they should have sealed.
    let mut r = router_with(vec![model()], HashMap::new());
    r.on_replay_row(&replay_row(PRODUCED, at(1, 0, 0), 10, 1), at(14, 0, 0));
    r.on_replay_row(&replay_row(PRODUCED, at(2, 0, 0), 15, 2), at(14, 0, 0));
    r.on_replay_row(&replay_row(PRODUCED, at(13, 0, 0), 15, 3), at(14, 0, 0));

    assert!(
        r.tick(at(14, 0, 1)).is_empty(),
        "the morning window is past its end, but a replay publishes nothing"
    );
    r.set_publishing(true);
    let sealed = r.tick(at(14, 0, 2));
    assert_eq!(
        value_on(&sealed, "site/area/line/u1/kpi/produced"),
        Some(serde_json::json!(5))
    );
}

#[test]
fn a_change_that_happened_during_the_replay_reaches_the_retained_topic() {
    // Replay publishes nothing, so a state that changed while the engine was
    // down would sit unannounced until the next change -- which, for a state
    // that changes once a shift, is the next shift.
    let mut r = router_with(vec![model()], HashMap::new());
    for (ts, on) in [(at(1, 0, 0), true), (at(2, 0, 0), false)] {
        r.on_replay_row(
            &StoredRow {
                topic: "raw/gw1/src1/ns=2;s=Running".into(),
                time: ts,
                num: Some(if on { 1.0 } else { 0.0 }),
                num_i64: None,
                txt: None,
                quality: 0,
                seq: 1,
                read_at: ts,
            },
            at(3, 0, 0),
        );
    }
    assert!(r.flush_replayed().is_empty(), "publishing is still off");
    r.set_publishing(true);
    let out = r.flush_replayed();
    assert_eq!(out.len(), 1, "{:?}", topics(&out));
    assert_eq!(out[0].topic, "site/area/line/u1/state/running");
    assert_eq!(
        body(&out[0])["value"],
        false,
        "the latest state, not the first"
    );
    assert_eq!(body(&out[0])["seq"], 0);
    assert!(r.flush_replayed().is_empty(), "it is published once");
}

// --- restoring --------------------------------------------------------------

#[test]
fn a_restored_checkpoint_remembers_what_was_already_sealed() {
    // A KPI is published once, when its window seals, and last_window records
    // the newest. A sample from inside that window arriving after a restart
    // must be dropped and counted, not folded into a window that would then
    // be published again from a fraction of its data.
    let morning = modelling::window::window_for(&model().shifts, at(3, 0, 0));
    let mut cp = checkpoint_with(Watermark::default(), at(13, 0, 0));
    cp.last_window
        .insert("site/area/line/u1/kpi/produced".into(), morning);

    let mut r = router_with(vec![model()], HashMap::from([("m1".to_string(), cp)]));
    r.set_publishing(true);
    // Past the lateness horizon, which is what makes a window with no
    // accumulator sealed rather than merely unrecorded.
    let later = at(12, 0, 0) + Config::default().lateness_horizon;
    produced(&mut r, serde_json::json!(10), "Int64", at(3, 0, 0), later);
    assert_eq!(r.metrics().snapshot().get("late_dropped_total"), 1.0);

    // The afternoon is not sealed, so it still takes samples.
    produced(&mut r, serde_json::json!(10), "Int64", at(13, 0, 0), later);
    assert_eq!(r.metrics().snapshot().get("late_dropped_total"), 1.0);
}

#[test]
fn a_restored_draining_flag_does_not_block_sealing() {
    // The flag described the gateway when the checkpoint was taken. A restore
    // that kept it would hold every window until something cleared it.
    let mut w = Watermark::default();
    w.per_source.insert(SourceId("src1".into()), at(13, 0, 0));
    w.draining.insert(modelling::model::GatewayId("gw1".into()));
    w.disconnected.insert(SourceId("src2".into()));
    let mut r = router_with(
        vec![model()],
        HashMap::from([("m1".to_string(), checkpoint_with(w, at(13, 0, 0)))]),
    );
    r.set_publishing(true);
    running(&mut r, true, at(11, 59, 0), at(13, 0, 1));
    running(&mut r, false, at(13, 0, 0), at(13, 0, 2));
    assert!(!r.tick(at(13, 0, 3)).is_empty());
    let cps = r.checkpoints(at(13, 0, 4));
    assert!(cps[0].1.watermark.draining.is_empty());
}

// --- gateway going offline holds nothing -----------------------------------

#[test]
fn a_gateway_that_goes_offline_stops_holding_its_models_windows() {
    // The gateway's own status is as hard a signal as a source's flag: every
    // source behind an offline gateway is gone. Same timeline as the source
    // test, so that only the status can explain the change.
    let mut r = live(vec![model()]);
    running(&mut r, true, at(11, 0, 0), at(11, 0, 1));
    r.on_raw(
        "raw/gw2/src2/ns=2;s=Level",
        &raw(serde_json::json!(1.5), "Double", at(11, 58, 0), 1),
        at(11, 58, 1),
    );
    running(&mut r, false, at(12, 0, 30), at(12, 0, 31));
    assert!(r.tick(at(12, 0, 35)).is_empty());

    r.on_health("gw2", &health("offline", &[]), at(12, 0, 36));
    assert!(!r.tick(at(12, 0, 37)).is_empty());
}

// --- what the router refuses to guess --------------------------------------

#[test]
fn a_message_that_is_not_a_raw_envelope_is_counted_and_published_as_nothing() {
    let mut r = live(vec![model()]);
    for payload in [
        &b"not json"[..],
        br#"{"value": 1}"#,
        br#"{"value":1,"type":"Int64","quality":"great","ts":"2026-12-02T01:00:00Z","seq":1}"#,
        br#"{"value":1,"type":"Int64","quality":"good","ts":"yesterday","seq":1}"#,
    ] {
        assert!(r.on_raw(PRODUCED, payload, at(1, 0, 1)).is_empty());
    }
    assert_eq!(r.metrics().snapshot().get("decode_errors_total"), 4.0);
}

#[test]
fn a_bad_reading_is_published_as_bad_and_is_not_an_unrepresentable_value() {
    // A bad reading carries a null by contract. That null is the fault being
    // reported, so it must not be mistaken for a value the engine cannot hold.
    let mut r = live(vec![model()]);
    let payload = serde_json::json!({
        "value": null, "type": "Int64", "quality": "bad",
        "ts": "2026-12-02T01:00:00.000Z", "gw_ts": "2026-12-02T01:00:00.000Z", "seq": 1,
    })
    .to_string();
    let out = r.on_raw(PRODUCED, payload.as_bytes(), at(1, 0, 1));
    assert_eq!(body(&out[0])["quality"], "bad");
    assert_eq!(body(&out[0])["value"], serde_json::Value::Null);
    assert_eq!(
        r.metrics().snapshot().get("unrepresentable_values_total"),
        0.0
    );
}

// --- the poll task ---------------------------------------------------------

/// A source that delivers `n` publishes and then waits for ever, as a quiet
/// broker does.
struct Script {
    left: usize,
}

impl modelling::service::EventSource for Script {
    async fn next_event(&mut self) -> Result<rumqttc::v5::Event, String> {
        use rumqttc::v5::mqttbytes::v5::{Packet, Publish};
        use rumqttc::v5::mqttbytes::QoS;
        if self.left == 0 {
            std::future::pending::<()>().await;
        }
        self.left -= 1;
        let mut p = Publish::new(
            "raw/gw1/src1/ns=2;s=Produced",
            QoS::AtLeastOnce,
            Vec::new(),
            None,
        );
        p.pkid = 1;
        Ok(rumqttc::v5::Event::Incoming(Packet::Publish(p)))
    }
}

#[tokio::test]
async fn the_poll_task_does_not_wait_for_the_task_that_processes() {
    // The hard requirement. The processing end of the channel here is held and
    // never read, which is a processing task parked inside a call that does
    // not return -- the historian's deadlock. The poll task must still take
    // every event off the source, because if it waited on the processor it
    // could never again drain the request channel the processor is waiting on.
    const N: usize = 50_000;
    let metrics = Arc::new(Metrics::new());
    let (tx, _rx_held_and_never_read) = tokio::sync::mpsc::unbounded_channel();
    let task = tokio::spawn(modelling::service::pump(
        Script { left: N },
        tx,
        metrics.clone(),
        || {},
    ));

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while metrics.snapshot().get("queue_depth") < N as f64 {
        assert!(
            std::time::Instant::now() < deadline,
            "the poll task stalled at {} of {N} events with nobody processing",
            metrics.snapshot().get("queue_depth")
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert!(!task.is_finished(), "it keeps polling after the burst");
    task.abort();
}

#[tokio::test]
async fn the_poll_task_stops_when_nothing_is_left_to_process() {
    let metrics = Arc::new(Metrics::new());
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    drop(rx);
    let task = tokio::spawn(modelling::service::pump(
        Script { left: 10 },
        tx,
        metrics,
        || {},
    ));
    tokio::time::timeout(std::time::Duration::from_secs(5), task)
        .await
        .expect("a poll task with no consumer must end, not spin")
        .unwrap();
}

// --- the database boot path ----------------------------------------------

const DATABASE_URL: &str = "postgres://uns:uns@localhost:5432/uns";

/// The boot tests drop and rewrite `engine_checkpoints`, which is shared, so
/// they take turns. Without it one drops the table under the other's save.
static BOOT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn unique() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

async fn connect() -> tokio_postgres::Client {
    let (client, connection) = tokio_postgres::connect(DATABASE_URL, tokio_postgres::NoTls)
        .await
        .unwrap_or_else(|e| panic!("connect to {DATABASE_URL}: {e}"));
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            eprintln!("database connection closed: {e}");
        }
    });
    client
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn boot_creates_the_checkpoint_table_before_it_restores() {
    // The failure this pins is a first start on a fresh install: `restore`
    // does not create its own table, so without `ensure_schema` first the
    // engine dies with "relation engine_checkpoints does not exist" instead
    // of getting None and starting clean. The table is dropped here rather
    // than assumed absent, so the test is not green only on a fresh database.
    //
    // And a model is seeded, because `restore` is called once per model: boot
    // onto a database with no models never reaches it, and the test would be
    // green with the fix deleted.
    let _turn = BOOT.lock().await;
    let client = connect().await;
    client
        .batch_execute("DROP TABLE IF EXISTS engine_checkpoints")
        .await
        .expect("drop the checkpoint table");

    let mut m = model();
    m.revision = format!("test-boot-{}", unique());
    let path = std::env::temp_dir().join(format!("{}.json", m.revision));
    std::fs::write(&path, serde_json::to_string(&m).unwrap()).unwrap();

    let metrics = Arc::new(Metrics::new());
    let booted = modelling::service::boot(
        &client,
        std::slice::from_ref(&path),
        Config::default(),
        metrics.clone(),
        64,
    )
    .await;
    let _ = client
        .execute("DELETE FROM models WHERE revision = $1", &[&m.revision])
        .await;
    let _ = std::fs::remove_file(&path);
    let router = booted.expect("a boot onto a database with no checkpoint table starts clean");

    assert!(router.model_count() >= 1, "the seeded model must have run");
    assert!(router.replay_legs().is_empty());
    assert_eq!(metrics.readiness(), Readiness::Ready);

    let exists: bool = client
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM information_schema.tables
                            WHERE table_name = 'engine_checkpoints')",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(exists, "boot must leave the table it needs behind it");
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_models_sealing_fallback_survives_a_round_trip_through_postgres() {
    // The follow-up needed a column on `models` as well as a field in the
    // fixture schema; a field that does not reach the database is a field the
    // running engine never sees.
    let client = connect().await;
    modelling::schema::ensure_schema(&client)
        .await
        .expect("ensure schema");

    let mut m = model();
    m.revision = format!("test-fallback-{}", unique());
    m.sealing_fallback_s = Some(12.5);
    let dir = std::env::temp_dir().join(format!("{}.json", m.revision));
    std::fs::write(&dir, serde_json::to_string(&m).unwrap()).unwrap();

    modelling::schema::seed_from_json(&client, &dir)
        .await
        .expect("seed");
    let loaded = modelling::schema::load_models(&client)
        .await
        .expect("load")
        .into_iter()
        .find(|l| l.revision == m.revision)
        .expect("the seeded model loads");
    assert_eq!(loaded.sealing_fallback_s, Some(12.5));

    let _ = client
        .execute("DELETE FROM models WHERE revision = $1", &[&m.revision])
        .await;
    let _ = std::fs::remove_file(&dir);
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn boot_replays_each_source_from_its_own_watermark() {
    // The decision, end to end through a database. Two sources, each with a
    // counter, one watermark apiece. The fast source's counter sits at 110
    // when its checkpoint is taken; its table holds 100 @t0, 110 @t1, 130 @t2.
    //
    // Replayed from the minimum watermark (t0) it would be fed 100, which
    // reads as a reset and re-seeds the rule, and then 110 again, which counts
    // ten that were already counted: 30. Replayed from its own (t1) it counts
    // only what happened since: 20. The slow source is behind, at 5 @t0 with
    // 8 @t1 and 9 @t2 still to come, and a single `from` at the maximum would
    // skip its t1 row; per-source it takes both.
    let _turn = BOOT.lock().await;
    let client = connect().await;
    let tag = unique();
    let (fast, slow) = (format!("fast{tag}"), format!("slow{tag}"));
    let topic = |src: &str| format!("raw/gw1/{src}/ns=2;s=N");

    let attr = |id: u32, src: &str, path: &str| Attribute {
        id: AttrId(id),
        path: path.into(),
        raw_topic: topic(src),
        gateway: "gw1".into(),
        source: src.into(),
        kind: AttrKind::Integer,
        transform: Transform::None,
        unit: None,
    };
    let rule = |id: u32, a: u32, event: &str| Rule {
        id: RuleId(id),
        attr: AttrId(a),
        kind: RuleKind::CounterDelta { max_step: 1000 },
        event: event.into(),
    };
    let kpi = |id: u32, event: &str| Kpi {
        id: KpiId(id),
        path: format!("site/area/line/kpi/{event}"),
        kind: KpiKind::Count,
        inputs: vec![KpiInput::Event(event.into())],
        unit: None,
        ideal_cycle_time_s: None,
    };
    let mut m = model();
    m.revision = format!("test-legs-{tag}");
    m.attributes = vec![
        attr(1, &fast, "site/area/line/state/fast"),
        attr(2, &slow, "site/area/line/state/slow"),
    ];
    m.rules = vec![rule(1, 1, "fast_done"), rule(2, 2, "slow_done")];
    m.kpis = vec![kpi(1, "fast_done"), kpi(2, "slow_done")];
    m.shifts.starts = Vec::new();

    // Yesterday, so the window those rows fall in is over by the time live
    // data arrives and can be sealed by it.
    let day = Utc::now().date_naive().pred_opt().unwrap();
    let t = |h: u32| Utc.from_utc_datetime(&day.and_hms_opt(h, 0, 0).unwrap());
    for (src, rows) in [
        (&fast, [(1, 100i64), (2, 110), (3, 130)]),
        (&slow, [(1, 5), (2, 8), (3, 9)]),
    ] {
        client
            .execute(
                "INSERT INTO topics (topic, kind) VALUES ($1, 'raw') ON CONFLICT DO NOTHING",
                &[&topic(src)],
            )
            .await
            .unwrap();
        for (h, n) in rows {
            client
                .execute(
                    "INSERT INTO samples (time, topic_id, num, num_i64, quality, seq)
                     SELECT $2, id, $3, $4, 0, $5 FROM topics WHERE topic = $1",
                    &[&topic(src), &t(h), &(n as f64), &n, &(h as i64)],
                )
                .await
                .unwrap();
        }
    }

    let path = std::env::temp_dir().join(format!("{}.json", m.revision));
    std::fs::write(&path, serde_json::to_string(&m).unwrap()).unwrap();
    modelling::checkpoint::ensure_schema(&client).await.unwrap();
    let mut w = Watermark::default();
    w.per_source.insert(SourceId(fast.clone()), t(2));
    w.per_source.insert(SourceId(slow.clone()), t(1));
    let mut cp = checkpoint_with(w, t(2));
    cp.rules.insert(
        RuleId(1),
        modelling::rule::RuleState {
            last: Some(Value::Int(110)),
        },
    );
    cp.rules.insert(
        RuleId(2),
        modelling::rule::RuleState {
            last: Some(Value::Int(5)),
        },
    );
    modelling::checkpoint::save(&client, &m.revision, &cp)
        .await
        .unwrap();

    let metrics = Arc::new(Metrics::new());
    let booted = modelling::service::boot(
        &client,
        std::slice::from_ref(&path),
        Config::default(),
        metrics.clone(),
        2, // a small batch, so the legs page
    )
    .await;

    // Clean up before asserting, so a failure leaves nothing behind.
    let _ = client
        .execute("DELETE FROM models WHERE revision = $1", &[&m.revision])
        .await;
    let _ = client
        .execute(
            "DELETE FROM engine_checkpoints WHERE model = $1",
            &[&m.revision],
        )
        .await;
    let _ = std::fs::remove_file(&path);
    let pattern = format!("raw/gw1/%{tag}/%");
    let _ = client
        .execute(
            "DELETE FROM samples WHERE topic_id IN (SELECT id FROM topics WHERE topic LIKE $1)",
            &[&pattern],
        )
        .await;
    let _ = client
        .execute("DELETE FROM topics WHERE topic LIKE $1", &[&pattern])
        .await;

    let mut r = booted.expect("boot with a checkpoint replays");
    assert_eq!(
        metrics.snapshot().get("replayed_rows_total"),
        3.0,
        "fast from t1 reads one row, slow from t1 reads two, nothing is read twice"
    );

    // Live data for both, today, so the yesterday window seals on event time.
    let now = Utc::now();
    for src in [&fast, &slow] {
        let n = if *src == fast { 130 } else { 9 };
        r.on_raw(
            &topic(src),
            &raw(serde_json::json!(n), "Int64", now, 10),
            now,
        );
    }
    let sealed = r.tick(now);
    assert_eq!(
        value_on(&sealed, "site/area/line/kpi/fast_done"),
        Some(serde_json::json!(20)),
        "the fast source counted something it had already counted, or lost something"
    );
    assert_eq!(
        value_on(&sealed, "site/area/line/kpi/slow_done"),
        Some(serde_json::json!(4))
    );
}

/// Two models must not both publish to one topic.
///
/// Each keeps its own `seq`, so they emit identical (topic, time, seq)
/// triples: the historian's dedup drops whichever lands second, silently and
/// not reliably the same one, and the retained state topic flaps between two
/// models' values. Observed before the fix, two revisions of this fixture:
///
/// ```text
/// STATE topic=site/area/line/u1/state/produced retain=true seq=0 model="rev-1"
/// STATE topic=site/area/line/u1/state/produced retain=true seq=0 model="rev-2"
/// ```
///
/// **Two revisions of one line no longer reach this check**, and that is the
/// lifecycle's doing rather than this refusal's: `models_one_active_per_root`
/// makes the collision unwritable, seeding stores the second revision as a
/// draft, and `load_models` returns only active revisions. What is still
/// reachable, and what this test uses, is two *different* lines -- one root
/// nested under another -- whose published paths meet. No index can prevent
/// that, because neither row is a duplicate of the other, so the boot-time
/// refusal is still the only thing standing between it and corrupted history.
/// `control`'s reachability check refuses the same collision at write time
/// (`modelling::reach::Finding::TopicCollision`); this is the backstop for a
/// pair that was written before that check existed.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn two_models_do_not_both_publish_to_one_topic() {
    let _turn = BOOT.lock().await;
    let client = connect().await;
    // `boot` loads every row in `models`, so revisions left behind by earlier
    // e2e runs are loaded too: asserting an absolute model count here passed
    // only on a clean database, which is this project's second way a test
    // proved unable to fail. The table is cleared instead, and the assertions
    // below name revisions rather than counting them. Whoever needs a model
    // next seeds it (the e2e drills do, and restart the engine to pick it up).
    client
        .batch_execute("DELETE FROM models")
        .await
        .expect("clear the models table");

    let stamp = unique();
    let first = format!("test-collide-a-{stamp}");
    let second = format!("test-collide-b-{stamp}");
    let mut paths = Vec::new();
    for revision in [&first, &second] {
        let mut m = model();
        m.revision = revision.to_string();
        if revision == &second {
            // A second line, whose root encloses the first's, with one
            // attribute on a path the first already publishes. Two lines, so
            // both are seeded active; one topic, so one of them must not run.
            m.root = "site/area".into();
            m.rules.clear();
            m.kpis.clear();
            m.attributes.truncate(1);
            m.attributes[0].path = "site/area/line/u1/state/produced".into();
            m.attributes[0].kind = AttrKind::Integer;
            m.attributes[0].transform = Transform::None;
        }
        let path = std::env::temp_dir().join(format!("{revision}.json"));
        std::fs::write(&path, serde_json::to_string(&m).unwrap()).unwrap();
        paths.push(path);
    }

    let metrics = Arc::new(Metrics::new());
    let booted =
        modelling::service::boot(&client, &paths, Config::default(), metrics.clone(), 64).await;
    for revision in [&first, &second] {
        let _ = client
            .execute("DELETE FROM models WHERE revision = $1", &[&revision])
            .await;
    }
    for path in &paths {
        let _ = std::fs::remove_file(path);
    }
    let mut router = booted.expect("a topic collision is refused, not fatal");

    // One of them runs, and it is the lower revision: models arrive ordered by
    // revision and the first to claim a topic keeps it. Deterministic, and not
    // a guess about which revision was meant -- a revision string is not
    // ordered by age, so "the newest" cannot be inferred from it.
    assert_eq!(
        router.revisions(),
        vec![first.as_str()],
        "the second model must not run beside the first"
    );
    assert_eq!(
        metrics.snapshot().get("models_rejected"),
        1.0,
        "the refusal has to be counted, not merely logged"
    );

    // And the survivor publishes alone. Before the fix this returned two
    // messages on one topic, each carrying its own model and its own seq.
    let out = router.on_raw(
        PRODUCED,
        &raw(serde_json::json!(5), "Int64", at(1, 0, 0), 1),
        at(1, 0, 1),
    );
    assert_eq!(
        topics(&out),
        vec!["site/area/line/u1/state/produced"],
        "one topic, published once"
    );
    assert_eq!(
        body(&out[0])["model"],
        first,
        "the surviving revision is the one that publishes"
    );
}

/// A new install has no models, and that is a healthy engine with nothing to
/// do. An engine whose every stored model was refused also runs nothing, and
/// that is not healthy: somebody asked for a model and is not getting it.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn booting_on_no_models_is_healthy_and_booting_on_only_bad_ones_is_not() {
    let _turn = BOOT.lock().await;
    let client = connect().await;
    modelling::schema::ensure_schema(&client)
        .await
        .expect("ensure the model tables");
    client
        .batch_execute("DELETE FROM models")
        .await
        .expect("clear the models table");

    let metrics = Arc::new(Metrics::new());
    modelling::service::boot(&client, &[], Config::default(), metrics.clone(), 64)
        .await
        .expect("an empty database boots");
    assert_eq!(metrics.readiness(), Readiness::Ready);

    let mut m = model();
    m.revision = format!("test-only-bad-{}", unique());
    let path = std::env::temp_dir().join(format!("{}.json", m.revision));
    std::fs::write(&path, serde_json::to_string(&m).unwrap()).unwrap();
    modelling::schema::seed_from_json(&client, &path)
        .await
        .expect("seed the model");
    let _ = std::fs::remove_file(&path);
    client
        .execute(
            "UPDATE models SET root = '' WHERE revision = $1",
            &[&m.revision],
        )
        .await
        .expect("corrupt the stored row");

    let metrics = Arc::new(Metrics::new());
    let booted =
        modelling::service::boot(&client, &[], Config::default(), metrics.clone(), 64).await;
    let _ = client
        .execute("DELETE FROM models WHERE revision = $1", &[&m.revision])
        .await;
    booted.expect("a bad row is refused, not fatal");
    assert_eq!(metrics.readiness(), Readiness::AllModelsRejected);
}

/// A stored model that fails validation is left out, and the valid ones still
/// run. The behaviour is deliberate -- the control API writes these tables and
/// one bad row must not stop the others -- and it was the single mutation, out
/// of around forty-eight, that survived this crate's whole suite: making `boot`
/// push a model whatever `validate` said broke no test. `models_rejected` is a
/// published metric that nothing asserted on, so "never reported" and
/// "reported correctly" read the same.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn an_invalid_stored_model_is_skipped_and_the_valid_one_still_runs() {
    let _turn = BOOT.lock().await;
    let client = connect().await;
    modelling::schema::ensure_schema(&client)
        .await
        .expect("ensure the model tables");
    // Cleared because `boot` loads every stored row and `models_rejected` is an
    // absolute count, so a revision left behind by an earlier e2e run would
    // make this pass or fail for reasons unrelated to the behaviour under test.
    client
        .batch_execute("DELETE FROM models")
        .await
        .expect("clear the models table");

    let stamp = unique();
    let good = format!("test-valid-{stamp}");
    let bad = format!("test-invalid-{stamp}");

    // Both are seeded valid, because `seed_from_json` validates and fails hard
    // -- an operator's bad file is refused at the door, which is right. The
    // skip under test is for a row that is already in the tables and invalid,
    // which is what the control API will be able to write. So one row is
    // corrupted in place afterwards: an empty root, which `check_root`
    // rejects. Seeding it invalid could not reach this path at all.
    for (revision, root) in [(&good, "site/area/line"), (&bad, "elsewhere/area/line")] {
        let mut m = model();
        m.revision = revision.to_string();
        m.root = root.to_string();
        for a in &mut m.attributes {
            a.path = a.path.replacen("site/area/line", root, 1);
        }
        for k in &mut m.kpis {
            k.path = k.path.replacen("site/area/line", root, 1);
        }
        let path = std::env::temp_dir().join(format!("{revision}.json"));
        std::fs::write(&path, serde_json::to_string(&m).unwrap()).unwrap();
        modelling::schema::seed_from_json(&client, &path)
            .await
            .unwrap_or_else(|e| panic!("seed {revision}: {e}"));
        let _ = std::fs::remove_file(&path);
    }
    client
        .execute("UPDATE models SET root = '' WHERE revision = $1", &[&bad])
        .await
        .expect("corrupt the stored row");

    let metrics = Arc::new(Metrics::new());
    let booted =
        modelling::service::boot(&client, &[], Config::default(), metrics.clone(), 64).await;
    for revision in [&good, &bad] {
        let _ = client
            .execute("DELETE FROM models WHERE revision = $1", &[&revision])
            .await;
    }
    let mut router = booted.expect("one bad row must not stop the others");

    assert_eq!(
        router.revisions(),
        vec![good.as_str()],
        "only the valid model runs"
    );
    assert_eq!(
        metrics.snapshot().get("models_rejected"),
        1.0,
        "the skip has to be counted"
    );

    // The valid model works, and the invalid one publishes nothing at all.
    let out = router.on_raw(
        PRODUCED,
        &raw(serde_json::json!(5), "Int64", at(1, 0, 0), 1),
        at(1, 0, 1),
    );
    assert_eq!(body(&out[0])["model"], good);
    assert!(
        !topics(&out).iter().any(|t| t.starts_with("elsewhere/")),
        "the invalid model must publish nothing: {:?}",
        topics(&out)
    );
}

// --- the shipped fixtures, driven through the router -------------------------

/// A value the attribute's kind and transform will accept, and the OPC UA type
/// name a gateway would declare for it. `step` picks between two readings, so a
/// caller can produce a change — which is what a rule needs to fire.
///
/// It is derived from the model rather than written per fixture, so a fixture
/// that gains an attribute is driven without this test being edited.
fn reading_for(a: &Attribute, step: u8) -> (serde_json::Value, &'static str) {
    match &a.transform {
        // An unmapped code is an error, not a passthrough, so the value has to
        // come out of the fixture's own map.
        Transform::EnumToText(map) => {
            let mut keys = map.keys();
            let first = *keys.next().expect("validate rejects an empty enum map");
            let other = keys.next().copied().unwrap_or(first);
            (
                serde_json::json!(if step == 0 { first } else { other }),
                "Int64",
            )
        }
        Transform::BitToState { bit, .. } => (
            serde_json::json!(if step == 0 { 0i64 } else { 1i64 << bit }),
            "Int64",
        ),
        _ => match a.kind {
            AttrKind::Boolean => (serde_json::json!(step != 0), "Boolean"),
            AttrKind::Integer => (serde_json::json!(if step == 0 { 0 } else { 10 }), "Int64"),
            AttrKind::Real => (
                serde_json::json!(if step == 0 { 0.0 } else { 10.0 }),
                "Double",
            ),
            AttrKind::Text => (
                serde_json::json!(if step == 0 { "a" } else { "b" }),
                "String",
            ),
        },
    }
}

/// The shipped fixtures publish a tree of states and events, and never a KPI
/// topic.
///
/// This is the unit-test counterpart of `TestModellingRunsBothModelsOnOneBinary`
/// in `e2e/`, which needs the compose stack. The e2e test checks exact
/// hand-computed values against a real broker and historian; this one checks
/// the shape the fixtures produce, with no database and no broker, so a change
/// that empties the tree or quietly reintroduces a KPI fails `cargo test`
/// rather than waiting for someone to bring the stack up.
///
/// Both halves matter. "No KPI topic" alone would pass for a model that
/// published nothing at all.
#[test]
fn the_shipped_fixtures_publish_states_and_events_and_never_a_kpi_topic() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/models");
    for name in ["rig.json", "water-treatment.json"] {
        let path = dir.join(name);
        let json = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let m: Model =
            Model::from_json(&json).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));

        let mut r = live(vec![m.clone()]);
        let base = at(10, 0, 0);
        let mut published = Vec::new();
        // Two readings per attribute, a minute apart, so every rule sees a
        // change to act on. `now` tracks the reading, so nothing is held back
        // as being in the future.
        for step in 0..2u8 {
            for a in &m.attributes {
                let ts = base + Duration::seconds(i64::from(step) * 60);
                let (value, declared) = reading_for(a, step);
                published.extend(r.on_raw(&a.raw_topic, &raw(value, declared, ts, 1), ts));
            }
        }
        // Then one reading per attribute two days on, so the window those
        // readings fell in is behind every source that feeds it and seals.
        // Every attribute, not one: the watermark is the oldest active source,
        // so a single late reading would leave the window open.
        //
        // Without this the "no KPI topic" assertion below could not fail. A KPI
        // is published when its window closes, so a test that never closes one
        // would pass for a fixture that configured six.
        let closing = base + Duration::days(2);
        for a in &m.attributes {
            let (value, declared) = reading_for(a, 0);
            published.extend(r.on_raw(&a.raw_topic, &raw(value, declared, closing, 2), closing));
        }
        published.extend(r.tick(closing));

        let got = topics(&published);
        for a in &m.attributes {
            assert!(
                got.contains(&a.path),
                "{name}: nothing published on {}, which is an attribute of the model",
                a.path
            );
        }
        let events: Vec<&String> = got
            .iter()
            .filter(|t| t.contains(&format!("{}/events/", m.root)))
            .collect();
        assert!(
            !events.is_empty(),
            "{name}: no event was announced, though the model carries {} rule(s): topics were {got:?}",
            m.rules.len()
        );
        let kpis: Vec<&String> = got.iter().filter(|t| t.contains("/kpi/")).collect();
        assert!(
            kpis.is_empty(),
            "{name}: published a KPI topic: {kpis:?}. The shipped fixtures configure no KPI; \
             testdata/models-kpi/ is where the KPI-bearing copies live."
        );
    }
}

/// What `boot` and the watcher both rely on, without a database.
#[test]
fn accept_refuses_a_second_writer_to_a_topic() {
    let mut second = model();
    second.revision = "m2".into();
    let mut broken = model();
    broken.revision = "m3".into();
    broken.root = "site/other/line".into();

    let (runs, rejected) = modelling::service::accept(vec![model(), second, broken]);
    let runs: Vec<&str> = runs.iter().map(|m| m.revision.as_str()).collect();
    assert_eq!(runs, ["m1"]);
    assert_eq!(rejected, 2);
}

/// A line of its own for a test that shares the database, with one tag.
fn small_line(revision: &str, name: &str) -> Model {
    let mut m = model();
    m.revision = revision.into();
    m.root = format!("site/area/{name}");
    m.rules.clear();
    m.kpis.clear();
    m.attributes.truncate(1);
    m.attributes[0].path = format!("{}/u1/state/running", m.root);
    m
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn activating_a_line_is_noticed_once() {
    let _turn = BOOT.lock().await;
    let client = connect().await;
    modelling::schema::ensure_schema(&client).await.unwrap();
    modelling::checkpoint::ensure_schema(&client).await.unwrap();
    client.batch_execute("DELETE FROM models").await.unwrap();

    let stamp = unique();
    let (r1, r2) = (format!("watch-1-{stamp}"), format!("watch-2-{stamp}"));
    let topic = "site/area/watched/u1/state/running";
    let names = |a: &modelling::service::Adoption| -> Vec<String> {
        a.models.iter().map(|m| m.revision.clone()).collect()
    };

    let mut watcher = modelling::service::Watcher::default();
    let first = watcher
        .poll(&client)
        .await
        .unwrap()
        .expect("the first look");
    assert!(first.models.is_empty());
    assert!(watcher.poll(&client).await.unwrap().is_none());

    // A draft is nobody's business but its author's.
    modelling::schema::store_draft(&client, &small_line(&r1, "watched"), None)
        .await
        .unwrap();
    assert!(watcher.poll(&client).await.unwrap().is_none());

    modelling::schema::activate(&client, &r1, None)
        .await
        .unwrap();
    let found = watcher.poll(&client).await.unwrap().expect("activated");
    assert_eq!(names(&found), std::slice::from_ref(&r1));
    assert!(watcher.poll(&client).await.unwrap().is_none());

    // What an engine ran and stored comes back with the line.
    let mut router = live(found.models);
    router.on_raw(
        &small_line(&r1, "watched").attributes[0].raw_topic,
        &raw(serde_json::json!(true), "Boolean", at(1, 0, 0), 1),
        at(1, 0, 0),
    );
    let metrics = Metrics::new();
    assert!(modelling::service::save_checkpoints(&client, &router, &metrics).await);

    modelling::schema::store_draft(&client, &small_line(&r2, "watched"), None)
        .await
        .unwrap();
    modelling::schema::activate(&client, &r2, None)
        .await
        .unwrap();
    let found = watcher.poll(&client).await.unwrap().expect("replaced");
    assert_eq!(names(&found), std::slice::from_ref(&r2));
    assert!(modelling::service::adopt(&mut router, found, &metrics, at(1, 0, 1)).is_some());
    assert_eq!(router.revisions(), [r2.as_str()]);

    modelling::schema::activate(&client, &r1, None)
        .await
        .unwrap();
    let back = watcher.poll(&client).await.unwrap().expect("brought back");
    assert_eq!(back.seqs.get(topic), Some(&0), "its stored numbering");

    client.batch_execute("DELETE FROM models").await.unwrap();
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_line_that_cannot_run_does_not_stop_the_others() {
    let _turn = BOOT.lock().await;
    let client = connect().await;
    modelling::schema::ensure_schema(&client).await.unwrap();
    modelling::checkpoint::ensure_schema(&client).await.unwrap();
    client.batch_execute("DELETE FROM models").await.unwrap();
    let stamp = unique();
    let (good, bad) = (format!("watch-a-{stamp}"), format!("watch-b-{stamp}"));
    modelling::schema::store_draft(&client, &small_line(&good, "good"), None)
        .await
        .unwrap();
    modelling::schema::activate(&client, &good, None)
        .await
        .unwrap();
    // Written past the API, as an older version of it might have.
    client
        .execute(
            "INSERT INTO models (revision, root) VALUES ($1, '/site/area/bad')",
            &[&bad],
        )
        .await
        .unwrap();

    let mut watcher = modelling::service::Watcher::default();
    let metrics = Metrics::new();
    let mut router = live(vec![]);
    let found = watcher
        .poll(&client)
        .await
        .unwrap()
        .expect("two are active");
    assert!(modelling::service::adopt(&mut router, found, &metrics, at(1, 0, 0)).is_some());
    client.batch_execute("DELETE FROM models").await.unwrap();

    assert_eq!(router.revisions(), [good.as_str()]);
    assert_eq!(metrics.snapshot().get("models_rejected"), 1.0);
    assert_eq!(metrics.snapshot().get("models_loaded"), 1.0);
}
