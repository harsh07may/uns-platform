//! `GET /v1/runtimes`, and the decisions about a runtime's configuration that
//! need neither a database nor a broker.

mod support;

use std::collections::BTreeMap;
use std::path::Path as FsPath;

use chrono::{Duration, Utc};
use control::cache::Cache;
use control::runtimes::{lagging, model_warnings, summarise, Floor};
use modelling::model::Model;
use modelling::reach::Configs;
use serde_json::{json, Value};
use support::{app_with, call, isolated, BOOTSTRAP};

fn cache_with(entries: &[(&str, &str, Value)]) -> Cache {
    let mut cache = Cache::default();
    for (ns, gw, doc) in entries {
        let map: &mut BTreeMap<String, Value> = match *ns {
            "desired" => &mut cache.desired,
            "reported" => &mut cache.reported,
            "health" => &mut cache.health,
            other => panic!("no namespace {other}"),
        };
        map.insert((*gw).to_string(), doc.clone());
    }
    cache
}

/// The schema's own example, re-addressed and re-revisioned: a document the
/// gateway would accept, which is what makes a refusal in these tests mean
/// something.
fn good_config(gateway: &str, revision: i64) -> Value {
    let path = FsPath::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../schemas/examples/valid/gateway-config/minimal.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path:?}: {e}"));
    let mut doc: Value = serde_json::from_str(&text).expect("the example is json");
    doc["gateway_id"] = json!(gateway);
    doc["revision"] = json!(revision);
    doc
}

fn model(revision: &str, root: &str, attributes: Value) -> Model {
    // `path` arrives relative to the root, because a path that does not start
    // at the root is a different test's problem.
    let attributes: Vec<Value> = attributes
        .as_array()
        .expect("the attributes are a list")
        .iter()
        .map(|a| {
            let mut a = a.clone();
            a["path"] = json!(format!("{root}/{}", a["path"].as_str().expect("a path")));
            a
        })
        .collect();
    let doc = json!({ "revision": revision, "root": root, "attributes": attributes });
    Model::from_json(&doc.to_string()).unwrap_or_else(|e| panic!("{revision} parses: {e}"))
}

fn health(revision: i64, ts: chrono::DateTime<Utc>) -> Value {
    json!({
        "service": "gateway",
        "status": "ok",
        "ts": ts.to_rfc3339(),
        "config_revision": revision,
    })
}

/// A runtime ignores a revision at or below the one it has and says nothing,
/// so the next one has to be above both what it runs and what waits for it.
#[test]
fn the_floor_is_the_higher_of_what_runs_and_what_waits() {
    let (running, desired) = (json!({"config_revision": 6}), json!({"revision": 7}));
    assert_eq!(Floor::of(Some(&running), Some(&desired)).highest(), Some(7));
    let (running, desired) = (json!({"config_revision": 9}), json!({"revision": 7}));
    assert_eq!(Floor::of(Some(&running), Some(&desired)).highest(), Some(9));
    assert_eq!(Floor::of(Some(&running), None).highest(), Some(9));
    assert_eq!(Floor::of(None, Some(&desired)).highest(), Some(7));
    assert_eq!(Floor::of(None, None).highest(), None);
}

/// Health that carries no `config_revision` says nothing about what is
/// running, and must not be read as revision 0 -- which would block nothing
/// and quietly drop half the rule.
#[test]
fn health_without_a_revision_contributes_no_floor() {
    let silent = json!({"service": "gateway", "status": "ok"});
    let floor = Floor::of(Some(&silent), None);
    assert_eq!(floor.running, None);
    assert_eq!(floor.highest(), None);
}

/// Desired, reported and health are kept apart. A gateway that *rejected*
/// revision 5 reports revision 5, so the revisions agree while it runs
/// something else -- the status is the only thing that says so.
#[test]
fn a_summary_keeps_the_three_views_apart() {
    let desired = json!({"revision": 5, "gateway_id": "gw1", "sources": []});
    let rejected = json!({"revision": 5, "status": "rejected", "ts": Utc::now().to_rfc3339(),
                          "error": "source plc1: no opcua settings"});
    let healthy = health(4, Utc::now());

    let v = summarise(
        "gw1",
        Some(&desired),
        Some(&rejected),
        Some(&healthy),
        Duration::seconds(30),
    );
    assert_eq!(v["id"], "gw1");
    assert_eq!(v["desired_revision"], 5);
    assert_eq!(v["running_revision"], 4);
    assert_eq!(v["reported"]["status"], "rejected");
    assert_eq!(
        v["in_step"], false,
        "a rejected report with matching revisions read as in step: {v}"
    );
    assert!(
        !v["detail"].as_array().unwrap().is_empty(),
        "nothing said why: {v}"
    );
    assert_eq!(v["health"]["current"], true);

    // Stale health is not an up gateway.
    let old = health(4, Utc::now() - Duration::seconds(600));
    let v = summarise(
        "gw1",
        Some(&desired),
        None,
        Some(&old),
        Duration::seconds(30),
    );
    assert_eq!(v["health"]["current"], false);
    assert_eq!(v["reported"], Value::Null);
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_list_names_every_gateway_the_broker_knows_and_no_service() {
    let cache = cache_with(&[
        (
            "desired",
            "gw1",
            json!({"revision": 3, "gateway_id": "gw1", "sources": []}),
        ),
        (
            "reported",
            "gw1",
            json!({"revision": 3, "status": "applied", "ts": Utc::now().to_rfc3339()}),
        ),
        ("health", "gw1", health(3, Utc::now())),
        (
            "reported",
            "gw2",
            json!({"revision": 1, "status": "failed", "ts": Utc::now().to_rfc3339()}),
        ),
        // Not gateways: the other services publish health on the same prefix.
        (
            "health",
            "historian",
            json!({"service": "historian", "status": "ok"}),
        ),
        (
            "health",
            "modelling",
            json!({"service": "modelling", "status": "ok"}),
        ),
    ]);
    let t = isolated().await;
    let auth = format!("Bearer {BOOTSTRAP}");
    let r = call(
        &app_with(&t, cache),
        "GET",
        "/v1/runtimes",
        Some(("authorization", &auth)),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let body: Value = serde_json::from_str(&r.body).unwrap();
    let ids: Vec<&str> = body["runtimes"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|g| g["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec!["gw1", "gw2"],
        "the historian's and the engine's health became gateways: {body}"
    );
    let gw1 = &body["runtimes"][0];
    assert_eq!(gw1["desired_revision"], 3);
    assert_eq!(gw1["running_revision"], 3);
    assert_eq!(gw1["in_step"], true);
    // A gateway that has reported but has no retained configuration is listed,
    // and is not in step.
    assert_eq!(body["runtimes"][1]["desired_revision"], Value::Null);
    assert_eq!(body["runtimes"][1]["in_step"], false);
    t.drop_schema().await;
}

/// A gateway write answers for one gateway. A model's own faults, and trouble
/// with a *different* gateway, are not this document's to report: telling
/// whoever is onboarding `gw1` that `gw2` is misconfigured sends them to fix a
/// file they have never seen, and telling them the model's root is unwritable
/// sends them to a file they cannot fix at all. What is left -- a tag this
/// gateway is not collecting -- is reported, from whichever model needs it.
#[test]
fn only_what_this_gateway_can_answer_for_is_warned_about() {
    // Collected by the example configuration, so no finding of its own.
    let kept = json!({
        "id": 1,
        "path": "press/state/temp",
        "raw_topic": "raw/gw1/plc1/ns=2;s=Temp",
        "gateway": "gw1",
        "source": "plc1",
        "kind": "real",
    });
    let first = model(
        "warn-1",
        "demo/warn/line1",
        json!([
            kept,
            // Nobody collects this, and nobody configures gw2.
            {
                "id": 2,
                "path": "press/state/pressure",
                "raw_topic": "raw/gw2/plc9/ns=2;s=Pressure",
                "gateway": "gw2",
                "source": "plc9",
                "kind": "real",
            },
        ]),
    );
    // The model that has something to say about gw1, and the second of the two
    // -- a check that stopped at the first model would miss it.
    let second = model(
        "warn-2",
        "demo/warn/line2",
        json!([{
            "id": 1,
            "path": "press/state/temp",
            "raw_topic": "raw/gw1/plc1/ns=2;s=NotCollected",
            "gateway": "gw1",
            "source": "plc1",
            "kind": "real",
        }]),
    );
    let active = vec![first, second];
    let proposed = good_config("gw1", 4);

    let only_gw1 = |writable: &[String]| -> Vec<Value> {
        model_warnings(&proposed, "gw1", &active, &Configs::default(), writable)
    };

    let warnings = only_gw1(&["demo".to_string()]);
    assert_eq!(
        warnings.len(),
        1,
        "writing gw1's configuration reported somebody else's trouble: {warnings:?}"
    );
    assert_eq!(warnings[0]["kind"], "tag_not_collected");
    assert_eq!(
        warnings[0]["model"], "warn-2",
        "the warning came from the wrong model: {warnings:?}"
    );

    // With both roots outside what this deployment may publish to, every model
    // has a fault of its own -- and a gateway write still reports neither.
    let warnings = only_gw1(&["somewhere/else".to_string()]);
    assert_eq!(
        warnings.len(),
        1,
        "a gateway write was blamed for the models' own roots: {warnings:?}"
    );
    assert_eq!(warnings[0]["kind"], "tag_not_collected");
}

/// Which gateways are behind, counted from the retained cache.
///
/// Read at scrape time rather than tracked, because the number moves without
/// anybody writing: a gateway that reconnects and applies an hour-old
/// configuration fixes it by itself.
#[test]
fn behind_and_silent_are_counted_apart() {
    let cache = cache_with(&[
        // In step.
        ("desired", "gw1", json!({"revision": 4})),
        (
            "reported",
            "gw1",
            json!({"revision": 4, "status": "applied"}),
        ),
        // Behind.
        ("desired", "gw2", json!({"revision": 9})),
        (
            "reported",
            "gw2",
            json!({"revision": 8, "status": "applied"}),
        ),
        // Never answered.
        ("desired", "gw3", json!({"revision": 1})),
        // Ahead, which is not behind: a gateway reports the revision it
        // rejected, so this happens and is not a lag.
        ("desired", "gw4", json!({"revision": 2})),
        (
            "reported",
            "gw4",
            json!({"revision": 3, "status": "rejected"}),
        ),
        // Reported with nothing desired: not ours to count.
        (
            "reported",
            "gw5",
            json!({"revision": 7, "status": "applied"}),
        ),
    ]);

    assert_eq!(
        lagging(&cache),
        (1, 1),
        "a fleet of silent gateways must not read as a fleet of slow ones"
    );
    assert_eq!(lagging(&Cache::default()), (0, 0));
}
