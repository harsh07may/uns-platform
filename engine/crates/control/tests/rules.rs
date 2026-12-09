//! The three rules the read API must never break.
//!
//! `docs/superpowers/specs/2026-12-09-ui-and-three-protocols-design.md` names
//! them as what must fail when this increment is broken:
//!
//! > a tree value served without its age; a gateway reported online whose
//! > health row is older than the staleness horizon; a source in `reported`
//! > but not `desired`, or the reverse, not surfaced as a mismatch.
//!
//! Each is a way the console could lie about a plant while looking perfectly
//! healthy, which is the failure mode this project is most exposed to. Every
//! test here was run against a deliberately broken `assemble` to confirm it
//! fails -- a test that cannot fail is not a test.

use std::collections::BTreeMap;

use chrono::{Duration, TimeZone, Utc};
use control::api::Quality;
use control::cache::Cache;
use control::overview::{
    address_of, assemble, mismatch_detail, tag_count, Inputs, DEFAULT_STALENESS_HORIZON,
};
use control::store::{Attribute, ModelRow, StoredValue};
use serde_json::{json, Value};

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 9, 12, 0, 0).unwrap()
}

fn health(status: &str, age: Duration, sources: Value) -> Value {
    json!({
        "status": status,
        "ts": (now() - age).to_rfc3339(),
        "version": "0.9.3",
        "sources": sources,
        "clock_skew_ms": 12,
        "config_revision": 7,
    })
}

/// A desired configuration shaped as `gateway-config.schema.json` really
/// shapes one: a `protocol` discriminator with the settings in a nested object
/// of that name. Inventing a shape here is how the first version of these
/// tests agreed with two bugs at once, so
/// `a_sources_address_is_read_from_the_shape_the_schema_defines` checks this
/// helper against the schema's own example rather than trusting it.
fn desired(revision: i64, source_ids: &[&str]) -> Value {
    json!({
        "revision": revision,
        "gateway_id": "gw_lab_1",
        "sources": source_ids.iter().map(|id| json!({
            "source_id": id,
            "protocol": "opcua",
            "opcua": {
                "endpoint": "opc.tcp://rig-plc.lab:4840",
                "security_policy": "None",
                "security_mode": "None",
                "tags": ["ns=2;s=A", "ns=2;s=B"],
            },
        })).collect::<Vec<_>>(),
    })
}

/// A gateway's answer, shaped as `config-reported.schema.json` really shapes
/// one: `revision`, `status`, `ts`, and an optional `error`. **No source
/// list** -- which is the whole reason the source-set comparison could not be
/// the mismatch rule.
fn reported(revision: i64, status: &str, error: Option<&str>) -> Value {
    let mut doc = json!({
        "revision": revision,
        "status": status,
        "ts": "2026-12-09T11:59:00Z",
    });
    if let Some(e) = error {
        doc["error"] = json!(e);
    }
    doc
}

struct Fixture {
    cache: Cache,
    models: Vec<ModelRow>,
    attributes: Vec<Attribute>,
    values: BTreeMap<String, StoredValue>,
    stored_health: BTreeMap<String, chrono::DateTime<Utc>>,
}

impl Fixture {
    fn new() -> Self {
        let mut cache = Cache::default();
        cache.apply(
            "config/gw_lab_1/desired",
            desired(7, &["rig_plc"]).to_string().as_bytes(),
        );
        cache.apply(
            "config/gw_lab_1/reported",
            reported(7, "applied", None).to_string().as_bytes(),
        );
        cache.apply(
            "_meta/gw_lab_1/health",
            health(
                "online",
                Duration::seconds(2),
                json!({"rig_plc": {"connected": true, "since": "2026-12-09T08:00:00Z"}}),
            )
            .to_string()
            .as_bytes(),
        );

        let mut values = BTreeMap::new();
        values.insert(
            "demo/lab/assembly/line1/conveyor/state/speed".to_string(),
            StoredValue {
                value: json!(4957.5),
                quality: 0,
                time: now() - Duration::milliseconds(2200),
                seq: 41,
            },
        );

        Fixture {
            cache,
            models: vec![ModelRow {
                revision: "rig-2026-12-02".into(),
                root: "demo/lab/assembly/line1".into(),
                rule_count: 9,
                events: vec!["cycle_completed".into()],
            }],
            attributes: vec![Attribute {
                model_revision: "rig-2026-12-02".into(),
                path: "demo/lab/assembly/line1/conveyor/state/speed".into(),
                raw_topic: "raw/gw_lab_1/rig_plc/ns=2;s=Conveyor.Speed".into(),
                unit: Some("mm/s".into()),
            }],
            values,
            stored_health: BTreeMap::new(),
        }
    }

    fn assemble(&self) -> control::api::Overview {
        assemble(Inputs {
            site: "plant-1".into(),
            cache: &self.cache,
            models: &self.models,
            attributes: &self.attributes,
            values: &self.values,
            stored_health: &self.stored_health,
            now: now(),
            horizon: DEFAULT_STALENESS_HORIZON,
        })
    }
}

// ---------------------------------------------------------------------------
// Rule 1: a tree value is never served without its age.
// ---------------------------------------------------------------------------

/// The failure this prevents: a console showing yesterday's number in the
/// place where today's belongs, with nothing on screen to tell them apart.
#[test]
fn every_reading_carries_its_age() {
    let f = Fixture::new();
    let o = f.assemble();

    assert!(
        !o.readings.is_empty(),
        "the fixture serves a reading at all"
    );
    for r in &o.readings {
        let json = serde_json::to_value(r).unwrap();
        let age = json
            .get("age_s")
            .unwrap_or_else(|| panic!("the reading for {} was served with no age_s field", r.path));
        assert!(
            age.is_number(),
            "the age on {} is {age}, which is not a number a console can render",
            r.path
        );
    }
}

/// The age has to be the real one, not a constant that satisfies the field.
#[test]
fn the_age_is_measured_from_the_stored_event_time() {
    let mut f = Fixture::new();
    let path = "demo/lab/assembly/line1/conveyor/state/speed";
    f.values.get_mut(path).unwrap().time = now() - Duration::seconds(140);

    let o = f.assemble();
    let r = o.readings.iter().find(|r| r.path == path).unwrap();
    assert!(
        (r.age_s - 140.0).abs() < 0.001,
        "a value stored 140 seconds ago was served with age {}; an age that \
         does not track the event time is decoration, not information",
        r.age_s
    );
}

/// A source clock ahead of ours would otherwise produce a negative age, which
/// renders as a reading from the future.
#[test]
fn a_future_timestamp_does_not_produce_a_negative_age() {
    let mut f = Fixture::new();
    let path = "demo/lab/assembly/line1/conveyor/state/speed";
    f.values.get_mut(path).unwrap().time = now() + Duration::seconds(30);

    let o = f.assemble();
    let r = o.readings.iter().find(|r| r.path == path).unwrap();
    assert!(
        r.age_s >= 0.0,
        "a clock 30s ahead produced an age of {}; a negative age renders as \
         a value from the future",
        r.age_s
    );
}

// ---------------------------------------------------------------------------
// Rule 2: a gateway whose health is past the horizon is never online.
// ---------------------------------------------------------------------------

/// The failure this prevents, and the one most particular to MQTT: a retained
/// message outlives its publisher. A gateway that was unplugged an hour ago
/// still has `{"status":"online"}` sitting on the broker, and a console that
/// renders it is reporting a dead gateway as live.
#[test]
fn a_gateway_past_the_staleness_horizon_is_not_reported_online() {
    let mut f = Fixture::new();
    f.cache.apply(
        "_meta/gw_lab_1/health",
        health(
            "online",
            DEFAULT_STALENESS_HORIZON + Duration::seconds(1),
            json!({"rig_plc": {"connected": true, "since": "2026-12-09T08:00:00Z"}}),
        )
        .to_string()
        .as_bytes(),
    );

    let o = f.assemble();
    let gw = &o.gateways[0];

    assert!(
        gw.health.is_none(),
        "a health message {}s old was still served: {:?}. It says \
         \"online\" and it has said so since whenever the gateway stopped \
         publishing -- that is what a retained message does.",
        (DEFAULT_STALENESS_HORIZON + Duration::seconds(1)).num_seconds(),
        gw.health
    );

    for s in &gw.sources {
        assert_eq!(
            s.connected, None,
            "source {} was reported as connected={:?} from a health message \
             past the horizon",
            s.source_id, s.connected
        );
    }
}

/// The boundary itself, from both sides, so the horizon is a real threshold
/// rather than a number no test depends on.
#[test]
fn the_horizon_is_the_boundary_and_a_fresh_gateway_still_reports() {
    for (age, expect_health) in [
        (DEFAULT_STALENESS_HORIZON - Duration::seconds(1), true),
        (DEFAULT_STALENESS_HORIZON, true),
        (DEFAULT_STALENESS_HORIZON + Duration::seconds(1), false),
    ] {
        let mut f = Fixture::new();
        f.cache.apply(
            "_meta/gw_lab_1/health",
            health("online", age, json!({"rig_plc": {"connected": true}}))
                .to_string()
                .as_bytes(),
        );
        let o = f.assemble();
        assert_eq!(
            o.gateways[0].health.is_some(),
            expect_health,
            "health {}s old: served={}, expected={}",
            age.num_seconds(),
            o.gateways[0].health.is_some(),
            expect_health
        );
    }
}

/// A health document with no timestamp cannot be aged. Believing it would mean
/// believing it forever, which is the stale-forever bug with extra steps.
#[test]
fn health_without_a_timestamp_is_never_believed() {
    let mut f = Fixture::new();
    f.cache.apply(
        "_meta/gw_lab_1/health",
        br#"{"status":"online","sources":{"rig_plc":{"connected":true}}}"#,
    );
    assert!(
        f.assemble().gateways[0].health.is_none(),
        "a health message with no ts was served; it can never be aged out"
    );
}

// ---------------------------------------------------------------------------
// Rule 3: desired and reported disagreeing is surfaced.
// ---------------------------------------------------------------------------

/// The revision case: the gateway has applied an older revision than the one
/// waiting for it.
#[test]
fn a_revision_disagreement_is_a_mismatch() {
    let mut f = Fixture::new();
    f.cache.apply(
        "config/gw_lab_1/reported",
        reported(6, "applied", None).to_string().as_bytes(),
    );

    let gw = &f.assemble().gateways[0];
    assert!(gw.config_mismatch, "revision 6 applied against 7 desired");
    assert!(
        gw.mismatch_detail
            .iter()
            .any(|d| d.contains('6') && d.contains('7')),
        "the mismatch was flagged but not explained: {:?}",
        gw.mismatch_detail
    );
}

/// The case a revision comparison alone cannot see, and the reason `status`
/// is read at all: a gateway that **rejected** a revision reports that same
/// revision number. The numbers agree perfectly while the gateway runs
/// something else entirely.
#[test]
fn a_rejected_revision_is_a_mismatch_though_the_numbers_agree() {
    let mut f = Fixture::new();
    f.cache.apply(
        "config/gw_lab_1/reported",
        reported(
            7,
            "rejected",
            Some("gateway_id \"gw2\" does not match this gateway"),
        )
        .to_string()
        .as_bytes(),
    );

    let gw = &f.assemble().gateways[0];
    assert_eq!(
        gw.desired_revision, gw.reported_revision,
        "the premise: a rejection reports the revision it rejected"
    );
    assert!(
        gw.config_mismatch,
        "revision 7 was rejected and the gateway is running something else; a \
         revision-only comparison shows this gateway as fine"
    );
    assert!(
        gw.mismatch_detail.iter().any(|d| d.contains("rejected")),
        "the rejection was not explained: {:?}",
        gw.mismatch_detail
    );
}

/// Same shape, different cause: valid, but the gateway could not bring it up.
/// The error names the source that would not come, which is the most useful
/// sentence on the page, so it has to survive into the detail.
#[test]
fn a_failed_apply_is_a_mismatch_and_keeps_the_gateways_own_reason() {
    let mut f = Fixture::new();
    f.cache.apply(
        "config/gw_lab_1/reported",
        reported(7, "failed", Some("source plc1: endpoint unreachable"))
            .to_string()
            .as_bytes(),
    );

    let gw = &f.assemble().gateways[0];
    assert!(gw.config_mismatch);
    assert!(
        gw.mismatch_detail
            .iter()
            .any(|d| d.contains("endpoint unreachable")),
        "the gateway said why and the console dropped it: {:?}",
        gw.mismatch_detail
    );
}

/// A status this build has never seen must not be read as agreement. The
/// entire purpose of the field is that a gateway can be running something
/// other than what it was handed.
#[test]
fn an_unknown_or_missing_status_is_a_mismatch() {
    for doc in [
        json!({"revision": 7, "status": "halfway", "ts": "2026-12-09T11:59:00Z"}),
        json!({"revision": 7, "ts": "2026-12-09T11:59:00Z"}),
    ] {
        let mut f = Fixture::new();
        f.cache
            .apply("config/gw_lab_1/reported", doc.to_string().as_bytes());
        let gw = &f.assemble().gateways[0];
        assert!(
            gw.config_mismatch,
            "{doc} was read as agreement; an unrecognised status must not be \
             assumed to mean applied"
        );
    }
}

/// A gateway that never reported back is not "matching by default".
#[test]
fn a_gateway_that_has_never_reported_is_a_mismatch() {
    let mut f = Fixture::new();
    f.cache.apply("config/gw_lab_1/reported", b"");

    let gw = &f.assemble().gateways[0];
    assert!(
        gw.config_mismatch,
        "a gateway with a desired configuration and no report at all was \
         shown as matching"
    );
}

/// The negative case, and the regression that matters most here.
///
/// `config-reported` carries no source list. An earlier `mismatch_detail`
/// compared the two source sets anyway, so against every real gateway the
/// desired sources were all "missing" and every healthy gateway on the page
/// carried a red notice saying it was collecting nothing. Without this test
/// every other assertion in this section is satisfied by a function that
/// returns a mismatch unconditionally.
#[test]
fn a_gateway_in_agreement_is_not_flagged() {
    let f = Fixture::new();
    let gw = &f.assemble().gateways[0];
    assert!(
        !gw.config_mismatch,
        "an applied configuration at the desired revision was flagged: {:?}",
        gw.mismatch_detail
    );
    assert!(gw.mismatch_detail.is_empty());
    assert_eq!(
        mismatch_detail(
            Some(&desired(7, &["rig_plc"])),
            Some(&reported(7, "applied", None))
        ),
        Vec::<String>::new(),
        "the real pair of documents, as the schemas define them, must agree"
    );
}

/// The real documents from `schemas/examples/valid/`, so this cannot drift
/// from the contract the gateway actually publishes. Reading them here is
/// what turns "I believe the shape is X" into "the shape is X".
#[test]
fn the_schemas_own_examples_are_read_the_way_the_console_needs() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../schemas/examples/valid");
    let read = |p: &str| -> Value {
        let path = dir.join(p);
        serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display())),
        )
        .expect("valid JSON")
    };

    let cfg = read("gateway-config/minimal.json");

    // The examples are independent documents, not a matched pair: the config
    // is revision 1 and the applied report is revision 3. What is being
    // checked here is the *shape*, so the revision is aligned first and the
    // rest of the document left exactly as the schema's example has it.
    let mut applied = read("config-reported/applied.json");
    applied["revision"] = cfg["revision"].clone();
    assert_eq!(
        mismatch_detail(Some(&cfg), Some(&applied)),
        Vec::<String>::new(),
        "the schemas' own applied example, at the desired revision, was read \
         as a mismatch"
    );
    // And unaligned it is a mismatch, which is the other half of the claim.
    assert!(
        !mismatch_detail(Some(&cfg), Some(&read("config-reported/applied.json"))).is_empty(),
        "revision 3 applied against revision 1 desired is a disagreement"
    );

    // Rejected and failed: both mismatches, both keeping the gateway's reason.
    for (example, want) in [
        ("config-reported/rejected-with-error.json", "does not match"),
        (
            "config-reported/failed-with-error.json",
            "endpoint unreachable",
        ),
    ] {
        let detail = mismatch_detail(Some(&cfg), Some(&read(example)));
        assert!(!detail.is_empty(), "{example} was read as agreement");
        assert!(
            detail.iter().any(|d| d.contains(want)),
            "{example}: the gateway's own reason was dropped: {detail:?}"
        );
    }
}

/// Reading a source's address from a shape the schema does not have returns an
/// empty string, and the console renders every source with a blank address.
/// That shipped once: `address_of` looked inside a `settings` object that the
/// contract has never had, invisible to unit tests that had invented it and
/// obvious the moment the service ran against the broker.
///
/// So this test does not use the fixture's own source. It reads the schema's
/// examples, asserts the address and tag count come out of them, and only then
/// checks that the fixture agrees -- which is what keeps every other test in
/// this file honest.
#[test]
fn a_sources_address_is_read_from_the_shape_the_schema_defines() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../schemas/examples/valid");

    for (example, want_address, want_tags) in [
        (
            "gateway-config/minimal.json",
            "opc.tcp://testserver:4840",
            1,
        ),
        (
            "gateway-config/secure-with-user.json",
            "opc.tcp://plc1.example:4840",
            2,
        ),
    ] {
        let path = dir.join(example);
        let cfg: Value = serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display())),
        )
        .expect("valid JSON");
        let source = &cfg["sources"][0];

        assert_eq!(
            address_of(source),
            want_address,
            "{example}: the address was read from somewhere the schema does not put it"
        );
        assert_eq!(
            tag_count(source),
            want_tags,
            "{example}: the tag count was read from somewhere the schema does not put it"
        );
    }

    // A document written before the protocol discriminator existed is still
    // sitting retained on brokers, and the console may be the first thing to
    // read it. It had `endpoint` and `tags` on the source itself.
    let legacy = json!({
        "source_id": "plc1",
        "endpoint": "opc.tcp://old.example:4840",
        "tags": ["ns=2;s=A"],
    });
    assert_eq!(address_of(&legacy), "opc.tcp://old.example:4840");
    assert_eq!(tag_count(&legacy), 1);

    // `protocol` is what decides which object is read, not "whichever nested
    // object turns up first". A retained `config/` message is whatever a
    // gateway last published, and contracts::ValidateSource runs in the
    // gateway, not here -- so the console can be handed a source carrying two
    // settings objects, and showing the wrong one would misreport which device
    // a source is talking to.
    for (protocol, want) in [("opcua", "opc.tcp://both:4840"), ("modbus_tcp", "10.9.9.9")] {
        let two_blocks = json!({
            "source_id": "plc1",
            "protocol": protocol,
            "modbus_tcp": { "host": "10.9.9.9", "tags": [{ "name": "a" }] },
            "opcua": { "endpoint": "opc.tcp://both:4840", "tags": ["ns=2;s=A", "ns=2;s=B"] },
        });
        assert_eq!(
            address_of(&two_blocks),
            want,
            "protocol {protocol} must decide which settings object is read"
        );
        assert_eq!(
            tag_count(&two_blocks),
            if protocol == "opcua" { 2 } else { 1 },
            "protocol {protocol} must decide where the tags are counted"
        );
    }

    // And the fixture the other tests use is the current shape, read the same
    // way, so none of them is passing through the fallback above.
    let f = Fixture::new();
    let s = &f.assemble().gateways[0].sources[0];
    assert_eq!(s.address, "opc.tcp://rig-plc.lab:4840");
    assert_eq!(s.tag_count, 2);
    assert_eq!(s.protocol, "opcua");
}

// ---------------------------------------------------------------------------
// The rest of the response.
// ---------------------------------------------------------------------------

#[test]
fn a_reading_carries_its_unit_lineage_model_and_quality() {
    let f = Fixture::new();
    let r = &f.assemble().readings[0];
    assert_eq!(r.unit.as_deref(), Some("mm/s"));
    assert_eq!(r.source, "raw/gw_lab_1/rig_plc/ns=2;s=Conveyor.Speed");
    assert_eq!(r.model, "rig-2026-12-02");
    assert_eq!(r.quality, Quality::Good);
    assert_eq!(r.seq, Some(41));
}

/// Rows that carry no sequence number store -1 for the dedup index. Serving
/// that to a console would put "-1" on screen as though it meant something.
#[test]
fn the_placeholder_sequence_number_is_not_served_as_a_value() {
    let mut f = Fixture::new();
    f.values
        .get_mut("demo/lab/assembly/line1/conveyor/state/speed")
        .unwrap()
        .seq = -1;
    assert_eq!(f.assemble().readings[0].seq, None);
}

/// An attribute the model defines but which has never been stored is left out
/// rather than served as a null value. A null reading on the page is
/// indistinguishable from a tag reading zero.
#[test]
fn an_attribute_with_no_stored_value_is_omitted_not_nulled() {
    let mut f = Fixture::new();
    f.attributes.push(Attribute {
        model_revision: "rig-2026-12-02".into(),
        path: "demo/lab/assembly/line1/conveyor/state/never_seen".into(),
        raw_topic: "raw/gw_lab_1/rig_plc/ns=2;s=Nope".into(),
        unit: None,
    });

    let o = f.assemble();
    assert_eq!(o.readings.len(), 1);
    assert!(!o.readings.iter().any(|r| r.path.ends_with("never_seen")));
}

#[test]
fn the_historian_lag_is_the_age_of_the_newest_stored_health_row() {
    let mut f = Fixture::new();
    f.stored_health
        .insert("historian".into(), now() - Duration::milliseconds(420));
    f.stored_health
        .insert("gw_lab_1".into(), now() - Duration::seconds(9));

    let lag = f.assemble().freshness.historian_lag_s;
    assert!(
        (lag - 0.42).abs() < 0.001,
        "lag was {lag}; it must come from the newest row, not the oldest"
    );
}

/// With nothing stored there is no lag to report, and zero would be a claim
/// that history is perfectly current.
#[test]
fn an_empty_history_reports_an_unknown_lag_rather_than_zero() {
    let mut f = Fixture::new();
    f.stored_health.clear();
    assert!(
        f.assemble().freshness.historian_lag_s < 0.0,
        "an empty historian reported a lag of zero, which reads as caught up"
    );
}

#[test]
fn the_model_summary_counts_what_the_model_actually_has() {
    let f = Fixture::new();
    let m = &f.assemble().models[0];
    assert_eq!(m.revision, "rig-2026-12-02");
    assert_eq!(m.root, "demo/lab/assembly/line1");
    assert_eq!(m.attribute_count, 1);
    assert_eq!(m.rule_count, 9);
}
