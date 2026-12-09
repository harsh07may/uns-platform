//! The response shape, written down so the console's types cannot drift from it.
//!
//! `web/src/types/api.ts` is hand-written, so no generator holds the two
//! together. This test writes a sample response to a file that the console's
//! own `tsc` then type-checks against `Overview` -- see `web/src/types/wire-check.ts`.
//! A field renamed on this side fails the console's build, which is the only
//! gate that notices.

use std::collections::BTreeMap;

use chrono::{Duration, TimeZone, Utc};
use control::cache::Cache;
use control::overview::{assemble, Inputs, DEFAULT_STALENESS_HORIZON};
use control::store::{Attribute, ModelRow, StoredValue};
use serde_json::json;

/// Writes `web/src/data/wire-sample.generated.json`.
///
/// A test rather than a build script: it has to run against the same
/// `assemble` the service runs, and anything else would be a second
/// implementation of the shape, which is the thing being guarded against.
#[test]
fn the_served_shape_is_written_for_the_console_to_type_check() {
    let now = Utc.with_ymd_and_hms(2026, 12, 9, 12, 0, 0).unwrap();

    let mut cache = Cache::default();
    cache.apply(
        "config/gw_lab_1/desired",
        json!({
            "revision": 7,
            "sources": [{
                "source_id": "rig_plc",
                "protocol": "opcua",
                "settings": {"endpoint": "opc.tcp://rig:4840"},
                "tags": [{"node_id": "ns=2;s=Conveyor.Speed"}],
            }],
        })
        .to_string()
        .as_bytes(),
    );
    cache.apply(
        "config/gw_lab_1/reported",
        json!({"revision": 6, "sources": [{"source_id": "rig_plc"}]})
            .to_string()
            .as_bytes(),
    );
    cache.apply(
        "_meta/gw_lab_1/health",
        json!({
            "status": "online",
            "ts": (now - Duration::seconds(2)).to_rfc3339(),
            "version": "0.9.3",
            "sources": {"rig_plc": {"connected": true, "since": "2026-12-09T08:00:00Z"}},
            "clock_skew_ms": 12,
            "config_revision": 6,
        })
        .to_string()
        .as_bytes(),
    );

    let mut values = BTreeMap::new();
    values.insert(
        "demo/lab/assembly/line1/conveyor/state/speed".to_string(),
        StoredValue {
            value: json!(4957.5),
            quality: 0,
            time: now - Duration::milliseconds(2200),
            seq: 41,
        },
    );
    let mut stored_health = BTreeMap::new();
    stored_health.insert("historian".to_string(), now - Duration::milliseconds(420));

    let body = assemble(Inputs {
        site: "plant-1".into(),
        cache: &cache,
        models: &[ModelRow {
            revision: "rig-2026-12-02".into(),
            root: "demo/lab/assembly/line1".into(),
            rule_count: 9,
            events: vec!["cycle_completed".into(), "part_rejected".into()],
        }],
        attributes: &[Attribute {
            model_revision: "rig-2026-12-02".into(),
            path: "demo/lab/assembly/line1/conveyor/state/speed".into(),
            raw_topic: "raw/gw_lab_1/rig_plc/ns=2;s=Conveyor.Speed".into(),
            unit: Some("mm/s".into()),
        }],
        values: &values,
        stored_health: &stored_health,
        now,
        horizon: DEFAULT_STALENESS_HORIZON,
    });

    let out = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../web/src/data/wire-sample.generated.json"
    );
    let text = format!("{}\n", serde_json::to_string_pretty(&body).unwrap());

    // Only rewrite on a change, so a passing test leaves the tree clean and
    // CI's drift check means what it says.
    if std::fs::read_to_string(out).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(out, &text).expect("writing the wire sample");
    }

    // The fields the console reads by name, asserted here too, so a rename
    // fails on this side as well rather than only in the console's build.
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    for key in ["site", "gateways", "readings", "models", "freshness"] {
        assert!(v.get(key).is_some(), "the response has no {key}");
    }
    for key in [
        "gateway_id",
        "health",
        "desired_revision",
        "reported_revision",
        "config_mismatch",
        "mismatch_detail",
        "sources",
    ] {
        assert!(
            v["gateways"][0].get(key).is_some(),
            "a gateway has no {key}"
        );
    }
    for key in [
        "path", "value", "unit", "quality", "ts", "age_s", "source", "model", "seq",
    ] {
        assert!(
            v["readings"][0].get(key).is_some(),
            "a reading has no {key}"
        );
    }
    for key in ["historian_lag_s", "served_at"] {
        assert!(v["freshness"].get(key).is_some(), "freshness has no {key}");
    }
}
