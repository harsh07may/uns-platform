//! The gateway configuration endpoints, through the real router.
//!
//! `#[ignore]`d because `PUT` reads the active models from Postgres to say
//! what a configuration would cost them. Nothing here needs a broker: the
//! publish is behind `control::publish::Publisher`, and the recorder keeps the
//! exact topic and the exact bytes, which is the part worth asserting --
//! publishing a re-serialised document, or publishing to `reported`, would
//! pass any test that only read status codes.
//!
//! ```text
//! cargo test -p control --test gateway_http -- --ignored --test-threads=1
//! ```

use std::collections::BTreeMap;
use std::path::Path as FsPath;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use chrono::{Duration, Utc};
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tokio_postgres::{Client, NoTls};
use tower::ServiceExt;

use control::cache::Cache;
use control::gateways::{addressed_to, desired_topic, lagging, model_warnings, summarise, Floor};
use control::health::Link;
use control::http::{router, AppState};
use control::metrics::{self, Figures, Id};
use control::publish::{NoPublisher, Publisher, Recorder};
use modelling::model::Model;
use modelling::reach::Configs;
use modelling::schema;

const DATABASE_URL: &str = "postgres://uns:uns@localhost:5432/uns";
/// The actor every audit row these suites write should carry. A row
/// attributed to nobody is a row that cannot answer who did it.
const ACTOR: &str = "token:bootstrap";

const TOKEN: &str = "gateway-path-test-token";

struct Rig {
    app: Router,
    db: Arc<Client>,
    /// The same figures the handlers count on, so a test can read what a
    /// request moved rather than trusting that it moved anything.
    figures: Arc<Figures>,
}

impl Rig {
    async fn send(
        &self,
        method: Method,
        uri: &str,
        token: Option<&str>,
        body: Option<&[u8]>,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(t) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let req = match body {
            Some(v) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(v.to_vec())),
            None => req.body(Body::empty()),
        }
        .expect("build the request");
        let response = self
            .app
            .clone()
            .oneshot(req)
            .await
            .expect("the router answered");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("read the body");
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                panic!(
                    "{status} body was not json ({e}): {}",
                    String::from_utf8_lossy(&bytes)
                )
            })
        };
        (status, value)
    }

    async fn put(&self, gateway: &str, doc: &Value) -> (StatusCode, Value) {
        self.put_raw(gateway, doc.to_string().into_bytes()).await
    }

    /// A `PUT` of bytes rather than of a `Value`, for the one test that cares
    /// which bytes reach the broker.
    async fn put_raw(&self, gateway: &str, body: Vec<u8>) -> (StatusCode, Value) {
        self.send(
            Method::PUT,
            &format!("/v1/gateways/{gateway}/config"),
            Some(TOKEN),
            Some(&body),
        )
        .await
    }

    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.send(Method::GET, uri, Some(TOKEN), None).await
    }

    /// This gateway's audit rows, oldest first.
    async fn trail(&self, gateway: &str) -> Vec<(String, String, Option<String>, Option<Value>)> {
        self.db
            .query(
                "SELECT actor, outcome, detail, document FROM control_audit
                  WHERE subject = $1 AND action = 'publish_config' ORDER BY id",
                &[&gateway],
            )
            .await
            .expect("read the trail")
            .iter()
            .map(|r| {
                (
                    r.get("actor"),
                    r.get("outcome"),
                    r.get("detail"),
                    r.get("document"),
                )
            })
            .collect()
    }
}

async fn connect() -> Client {
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| DATABASE_URL.to_string());
    let (client, connection) = tokio_postgres::connect(&url, NoTls)
        .await
        .unwrap_or_else(|e| panic!("connect to {url} (run `make stack-up`): {e}"));
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client
}

/// A rig whose cache holds exactly what the test puts in it.
async fn rig(cache: Cache, recorder: Arc<Recorder>) -> Rig {
    // The recorder is held by the caller, which is what asserts on it; the rig
    // only needs it inside the state.
    let db = connect().await;
    schema::ensure_schema(&db).await.expect("model schema");
    control::identity::store::ensure_schema(&db)
        .await
        .expect("identity schema");
    control::connections::store::ensure_schema(&db)
        .await
        .expect("connections schema");
    db.execute(
        "DELETE FROM models WHERE revision LIKE 'gwcfg-%' OR root LIKE 'demo/gwcfg%'",
        &[],
    )
    .await
    .expect("clear this suite's rows");
    db.execute(
        "DELETE FROM control_audit WHERE action = 'publish_config' AND subject LIKE 'gw%'",
        &[],
    )
    .await
    .expect("clear this suite's trail");
    let db = Arc::new(db);
    let figures = Arc::new(Figures::new());
    let state = Arc::new(AppState {
        db: Arc::clone(&db),
        transactions: control::transactions::Transactions::on(connect().await),
        cache: Arc::new(RwLock::new(cache)),
        token: TOKEN.to_string(),
        site: "plant-1".to_string(),
        horizon: Duration::seconds(30),
        publisher: Arc::clone(&recorder) as Arc<dyn control::publish::Publisher>,
        writable_roots: vec!["demo".to_string()],
        secure_cookies: false,
        throttle: Default::default(),
        figures: Arc::clone(&figures),
        link: Arc::new(Link::new()),
        pending: Default::default(),
        sealer: None,
    });
    Rig {
        app: router(state),
        db,
        figures,
    }
}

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

// --- the revision floor, with no database or router at all -----------------

/// A gateway ignores a desired revision at or below the one it is running and
/// publishes no report at all. A `202` for such a revision would be followed
/// by silence for ever, which is the failure this whole endpoint exists to
/// turn into a refusal.
#[test]
fn a_revision_at_or_below_what_a_gateway_has_is_blocked() {
    let running = json!({"config_revision": 6});
    let desired = json!({"revision": 7});
    let floor = Floor::of(Some(&running), Some(&desired));
    assert_eq!(floor.highest(), Some(7));

    for revision in [0, 1, 6, 7] {
        let why = floor
            .blocks(revision)
            .unwrap_or_else(|| panic!("revision {revision} was not blocked by {floor:?}"));
        assert!(why.contains("never applied"), "unhelpful message: {why}");
        assert!(
            why.contains('8'),
            "the message does not say what to use: {why}"
        );
    }
    assert_eq!(floor.blocks(8), None, "the next revision was blocked");
    assert_eq!(floor.blocks(99), None);
}

/// Each half of the floor stands alone: a gateway that has reported health but
/// has no retained configuration, and one with configuration that has never
/// reported.
#[test]
fn either_half_of_the_floor_blocks_on_its_own() {
    let running_only = Floor::of(Some(&json!({"config_revision": 4})), None);
    assert_eq!(running_only.highest(), Some(4));
    assert!(running_only.blocks(4).is_some());
    assert!(running_only.blocks(5).is_none());

    let desired_only = Floor::of(None, Some(&json!({"revision": 9})));
    assert_eq!(desired_only.highest(), Some(9));
    assert!(desired_only.blocks(9).is_some());
    assert!(desired_only.blocks(10).is_none());

    // A gateway nobody has heard from has no floor. Refusing here would make a
    // gateway that has never been configured impossible to configure, which is
    // the first thing onboarding does.
    let unknown = Floor::of(None, None);
    assert_eq!(unknown.highest(), None);
    for revision in [1, 7, i64::MAX] {
        assert_eq!(
            unknown.blocks(revision),
            None,
            "revision {revision} was blocked for a gateway with no history"
        );
    }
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

/// A gateway refuses a configuration addressed to another gateway outright, so
/// it would stop collecting entirely rather than miss one change.
#[test]
fn a_document_addressed_elsewhere_is_caught_before_anything_else() {
    assert!(addressed_to(&json!({"gateway_id": "gw1"}), "gw1").is_ok());
    let wrong = addressed_to(&json!({"gateway_id": "gw2"}), "gw1").expect_err("refused");
    assert!(wrong.contains("gw2") && wrong.contains("gw1"), "{wrong}");
    assert!(
        wrong.contains("stop collecting"),
        "the message does not say what it would cost: {wrong}"
    );
    assert!(addressed_to(&json!({"revision": 1}), "gw1").is_err());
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
    assert_eq!(v["gateway_id"], "gw1");
    assert_eq!(v["desired_revision"], 5);
    assert_eq!(v["running_revision"], 4);
    assert_eq!(v["next_revision"], 6);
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

// --- the endpoints ---------------------------------------------------------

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
    let rig = rig(cache, Recorder::shared()).await;

    let (status, body) = rig.get("/v1/gateways").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["gateways"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|g| g["gateway_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec!["gw1", "gw2"],
        "the historian's and the engine's health became gateways: {body}"
    );
    let gw1 = &body["gateways"][0];
    assert_eq!(gw1["desired_revision"], 3);
    assert_eq!(gw1["running_revision"], 3);
    assert_eq!(gw1["in_step"], true);
    // A gateway that has reported but has no retained configuration is listed,
    // and is not in step.
    assert_eq!(body["gateways"][1]["desired_revision"], Value::Null);
    assert_eq!(body["gateways"][1]["in_step"], false);
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn one_gateways_config_is_served_desired_beside_reported() {
    let desired = json!({"revision": 3, "gateway_id": "gw1", "sources": []});
    let reported = json!({"revision": 2, "status": "applied", "ts": Utc::now().to_rfc3339()});
    let cache = cache_with(&[
        ("desired", "gw1", desired.clone()),
        ("reported", "gw1", reported.clone()),
        ("health", "gw1", health(2, Utc::now())),
    ]);
    let rig = rig(cache, Recorder::shared()).await;

    let (status, body) = rig.get("/v1/gateways/gw1/config").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["desired"], desired,
        "the document was not served as retained"
    );
    assert_eq!(body["reported"], reported);
    assert_eq!(body["next_revision"], 4);
    assert!(
        !body["detail"].as_array().unwrap().is_empty(),
        "desired 3 against reported 2 said nothing: {body}"
    );

    // A gateway the broker holds nothing for is unknown, not empty.
    let (status, body) = rig.get("/v1/gateways/gw9/config").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("never have been configured"),
        "{body}"
    );
}

/// A service started without a broker refuses the write. The alternative --
/// a publisher that quietly succeeds -- would answer `202` with the revision
/// published and publish nothing, which is the one failure the whole seam
/// exists to make impossible.
#[tokio::test]
async fn a_service_without_a_broker_refuses_rather_than_dropping_the_write() {
    let why = NoPublisher
        .publish_retained("config/gw1/desired", b"{}".to_vec())
        .await
        .expect_err("a service with no broker connection published");
    assert!(why.contains("no broker connection"), "{why}");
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

/// The happy path, and the thing that makes it a write path at all: the exact
/// bytes the caller sent land retained on `config/<gw>/desired`.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_valid_configuration_is_published_retained_and_answered_202() {
    let recorder = Recorder::shared();
    let rig = rig(Cache::default(), Arc::clone(&recorder)).await;
    let doc = good_config("gw1", 4);
    // Indented, with the fields in the example's own order: bytes that a round
    // trip through the generated types could not reproduce even if it kept
    // every field.
    let wire = serde_json::to_vec_pretty(&doc).expect("serialise the example");

    let (status, body) = rig.put_raw("gw1", wire.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["gateway_id"], "gw1");
    assert_eq!(body["revision"], 4);
    assert_eq!(body["published"], "config/gw1/desired");
    assert!(
        body["applied"].as_str().unwrap().contains("not yet"),
        "a 202 claimed the configuration was applied: {body}"
    );

    let published = recorder.published();
    assert_eq!(published.len(), 1, "published {} messages", published.len());
    assert_eq!(published[0].0, desired_topic("gw1"));
    let sent: Value = serde_json::from_slice(&published[0].1).expect("the payload is json");
    assert_eq!(
        sent, doc,
        "what reached the broker is not what the caller wrote"
    );
    // The caller's own bytes, not a re-serialisation of a decoded struct. The
    // generated types do not model every field a future schema may add, and a
    // round trip through them would drop whatever they do not know about --
    // silently, and only for the fields nobody tested.
    assert_eq!(
        String::from_utf8(published[0].1.clone()).unwrap(),
        String::from_utf8(wire).unwrap(),
        "the published payload was rebuilt rather than passed through"
    );
}

/// Validation runs before the publish, and reports everything wrong at once.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_configuration_the_gateway_would_refuse_is_never_published() {
    let recorder = Recorder::shared();
    let rig = rig(Cache::default(), Arc::clone(&recorder)).await;

    // The discriminator mismatch the whole shape layer exists for, plus a
    // filter pointed at our own namespace.
    let mut doc = good_config("gw1", 4);
    doc["sources"] = json!([{
        "source_id": "ingest",
        "protocol": "modbus_tcp",
        "mqtt": {
            "broker": "mqtts://sensors.example:8883",
            "topic_filter": "raw/#",
            "payload": "json_value",
            "type": "Double"
        }
    }]);

    let (status, body) = rig.put("gw1", &doc).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let problems = body["problems"].as_array().expect("problems is a list");
    assert!(
        problems.len() >= 2,
        "only {} problem(s): {body}",
        problems.len()
    );
    let all = problems
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all.contains("settings object"), "{all}");
    assert!(all.contains("raw/"), "{all}");
    assert!(
        recorder.published().is_empty(),
        "a refused configuration was published anyway"
    );

    // A body that is not JSON at all is the request being wrong, not the
    // configuration.
    let (status, _) = rig.put("gw1", &json!("not a configuration")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(recorder.published().is_empty());
}

/// Addressed to one gateway, written to another: the gateway would refuse it
/// outright and stop collecting, so the API refuses it first.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_configuration_addressed_to_another_gateway_is_refused() {
    let recorder = Recorder::shared();
    let rig = rig(Cache::default(), Arc::clone(&recorder)).await;
    let doc = good_config("gw2", 4);

    let (status, body) = rig.put("gw1", &doc).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let problems = body["problems"].as_array().unwrap();
    assert!(
        problems.iter().any(|p| p.as_str().unwrap().contains("gw2")),
        "{body}"
    );
    assert!(recorder.published().is_empty());
}

/// The quiet failure this endpoint exists to make loud.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_revision_the_gateway_would_ignore_is_refused_before_publishing() {
    let recorder = Recorder::shared();
    let cache = cache_with(&[
        (
            "desired",
            "gw1",
            json!({"revision": 7, "gateway_id": "gw1", "sources": []}),
        ),
        ("health", "gw1", health(6, Utc::now())),
    ]);
    let rig = rig(cache, Arc::clone(&recorder)).await;

    for revision in [1, 6, 7] {
        let (status, body) = rig.put("gw1", &good_config("gw1", revision)).await;
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "revision {revision} was accepted: {body}"
        );
        assert_eq!(body["next_revision"], 8);
        assert_eq!(body["running_revision"], 6);
        assert_eq!(body["desired_revision"], 7);
        assert!(
            body["error"].as_str().unwrap().contains("never applied"),
            "{body}"
        );
    }
    assert!(
        recorder.published().is_empty(),
        "a revision the gateway would ignore was published"
    );

    let (status, body) = rig.put("gw1", &good_config("gw1", 8)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(recorder.published().len(), 1);
}

/// A configuration that drops a tag an active model depends on is published --
/// the model may be about to change too -- but the response names the model,
/// its root and the attribute, because nobody else will.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn dropping_a_tag_an_active_model_needs_is_published_with_a_warning() {
    let recorder = Recorder::shared();
    let rig = rig(Cache::default(), Arc::clone(&recorder)).await;

    let model = json!({
        "revision": "gwcfg-1",
        "root": "demo/gwcfg/line1",
        "attributes": [{
            "id": 1,
            "path": "demo/gwcfg/line1/press/state/temp",
            "raw_topic": "raw/gw1/plc1/ns=2;s=Temp",
            "gateway": "gw1",
            "source": "plc1",
            "kind": "real",
        }],
    });
    let parsed = modelling::model::Model::from_json(&model.to_string()).expect("the model parses");
    rig.db
        .execute("DELETE FROM models WHERE revision = 'gwcfg-1'", &[])
        .await
        .expect("start from a clean row");
    schema::store_draft(&rig.db, &parsed, None)
        .await
        .expect("store the draft");
    schema::activate(&rig.db, "gwcfg-1", None)
        .await
        .expect("activate it");

    // Whatever else is active in this database belongs to other tests and to
    // the rig; this one answers for its own model.
    let mine = |body: &Value| -> Vec<Value> {
        body["warnings"]
            .as_array()
            .expect("warnings is a list")
            .iter()
            .filter(|w| w["model"] == "gwcfg-1")
            .cloned()
            .collect()
    };

    // The example collects ns=2;s=Temp, so this one is in step.
    let (status, body) = rig.put("gw1", &good_config("gw1", 2)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert!(
        mine(&body).is_empty(),
        "a configuration that collects the model's tag warned: {body}"
    );

    // Now take the tag away.
    let mut thinner = good_config("gw1", 3);
    thinner["sources"][0]["opcua"]["tags"] = json!(["ns=2;s=SomethingElse"]);
    let (status, body) = rig.put("gw1", &thinner).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let warnings = mine(&body);
    assert_eq!(warnings.len(), 1, "{body}");
    assert_eq!(warnings[0]["kind"], "tag_not_collected");
    assert_eq!(warnings[0]["model"], "gwcfg-1");
    assert_eq!(warnings[0]["root"], "demo/gwcfg/line1");
    assert_eq!(warnings[0]["attr"], 1);
    assert_eq!(
        warnings[0]["refuses"], false,
        "a warning about a model blocked a gateway write"
    );
    assert_eq!(
        recorder.published().len(),
        2,
        "the warned-about configuration was not published"
    );

    rig.db
        .execute("DELETE FROM models WHERE revision = 'gwcfg-1'", &[])
        .await
        .expect("clean up");
}

/// A publish that fails is not a configuration that was applied. The service
/// says so with a 503 rather than a 202, because this codebase's recurring
/// failure is a component that goes on reporting itself fine.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_broker_that_refuses_the_publish_is_not_a_202() {
    let recorder = Recorder::refusing("the client is disconnected");
    let rig = rig(Cache::default(), Arc::clone(&recorder)).await;

    let (status, body) = rig.put("gw1", &good_config("gw1", 4)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("nothing has changed"), "{body}");
    // And *why*. "the broker connection is down" and "the broker did not hand
    // it back within 3s" leave a person in different situations -- the second
    // one does not know whether the configuration is on the broker -- so the
    // reply carries the publisher's own sentence rather than a paraphrase.
    assert!(
        error.contains("the client is disconnected"),
        "the refusal does not say why the publish failed: {body}"
    );
    assert!(recorder.published().is_empty());
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn every_gateway_route_refuses_a_request_without_the_token() {
    let recorder = Recorder::shared();
    let rig = rig(Cache::default(), Arc::clone(&recorder)).await;
    let doc = good_config("gw1", 4).to_string().into_bytes();

    let routes: Vec<(Method, &str, Option<&[u8]>)> = vec![
        (Method::GET, "/v1/gateways", None),
        (Method::GET, "/v1/gateways/gw1/config", None),
        (Method::PUT, "/v1/gateways/gw1/config", Some(&doc)),
    ];
    for wrong in [None, Some("not-the-token"), Some("")] {
        for (method, uri, body) in &routes {
            let (status, reply) = rig.send(method.clone(), uri, wrong, *body).await;
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "{method} {uri} answered {status} to token {wrong:?}: {reply}"
            );
        }
    }
    assert!(
        recorder.published().is_empty(),
        "an unauthenticated PUT published a configuration"
    );

    let (status, _) = rig.put_raw("gw1", doc.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED);
}

// --- the trail ---------------------------------------------------------------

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

/// The publish is recorded with the document, because the retained message is
/// the only other copy and the next `PUT` overwrites it.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_published_configuration_is_recorded_with_what_was_published() {
    let recorder = Recorder::shared();
    let rig = rig(Cache::default(), Arc::clone(&recorder)).await;
    let doc = good_config("gw1", 4);

    let (status, _) = rig.put("gw1", &doc).await;
    assert_eq!(status, StatusCode::ACCEPTED);

    let rows = rig.trail("gw1").await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    let (actor, outcome, detail, document) = &rows[0];
    assert_eq!(actor, ACTOR);
    assert_eq!(outcome, "accepted");
    assert!(
        detail.as_deref().unwrap_or_default().contains("revision 4"),
        "the row does not say which revision was published: {detail:?}"
    );
    assert_eq!(
        document.as_ref(),
        Some(&doc),
        "the configuration was recorded without the document"
    );
    assert_eq!(metrics::get(&rig.figures, Id::WritesAccepted), 1);
}

/// A refusal is the caller's; a broker that will not take the publish is
/// ours. Filed under one word, neither query an operator runs would work.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_refusal_and_a_broker_failure_are_recorded_apart() {
    let recorder = Recorder::shared();
    let working = rig(Cache::default(), Arc::clone(&recorder)).await;

    // Addressed to another gateway: refused before anything is published.
    let (status, _) = working.put("gw1", &good_config("gw2", 4)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let rows = working.trail("gw1").await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].1, "refused");
    assert!(
        rows[0].1 != "failed",
        "a caller's mistake was recorded as this service failing"
    );
    assert!(
        rows[0]
            .2
            .as_deref()
            .unwrap_or_default()
            .contains("addressed to gateway"),
        "the refusal does not say what was wrong: {rows:?}"
    );
    assert!(recorder.published().is_empty());
    assert_eq!(metrics::get(&working.figures, Id::WritesRefused), 1);
    assert_eq!(metrics::get(&working.figures, Id::WritesFailed), 0);

    // And a broker that refuses the publish.
    let refusing = Recorder::refusing("the client is disconnected");
    let broken = rig(Cache::default(), Arc::clone(&refusing)).await;
    let (status, _) = broken.put("gw1", &good_config("gw1", 4)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let rows = broken.trail("gw1").await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        rows[0].1, "failed",
        "a broker that would not take the publish was blamed on the caller: {rows:?}"
    );
    assert!(rows[0]
        .2
        .as_deref()
        .unwrap_or_default()
        .contains("disconnected"));
    assert_eq!(metrics::get(&broken.figures, Id::WritesFailed), 1);
    assert_eq!(
        metrics::get(&broken.figures, Id::WritesAccepted),
        0,
        "a publish that failed was counted as a write"
    );
}
