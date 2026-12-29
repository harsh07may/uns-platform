//! The model write endpoints, driven through the real router.
//!
//! `#[ignore]`d, like `tests/postgres.rs`: these need a database, because the
//! lifecycle *is* the database -- a draft that is stored, a revision that is
//! retired, an index that refuses a second active revision of one line. A test
//! with a fake store would pass while the real one did none of it.
//!
//! ```text
//! make stack-up                 # or a local cluster on 5432
//! cargo test -p control --test write_http -- --ignored --test-threads=1
//! ```
//!
//! The router is called directly rather than over a bound port. A socket adds
//! a way for these to fail that is not the code's, and nothing here is about
//! the transport: `axum::serve` is exercised by the stack drills.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use chrono::Duration;
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tokio_postgres::{Client, NoTls};
use tower::ServiceExt;

use control::cache::Cache;
use control::health::Link;
use control::http::{router, AppState};
use control::metrics::{self, Figures, Id};
use control::publish::NoPublisher;
use modelling::model::Model;
use modelling::schema;

const DATABASE_URL: &str = "postgres://uns:uns@localhost:5432/uns";
/// The actor every audit row these suites write should carry. A row
/// attributed to nobody is a row that cannot answer who did it.
const ACTOR: &str = "token:bootstrap";

const TOKEN: &str = "write-path-test-token";

/// Everything a test drives: the router under test, and the same connection
/// underneath it so a test can look at the rows rather than only at replies.
struct Rig {
    app: Router,
    db: Arc<Client>,
    /// The same figures the handlers count on, so a test can read what a
    /// request moved rather than trusting that it moved anything.
    figures: Arc<Figures>,
    /// The retained cache the handlers read. A test puts the engine's health
    /// in here to say what is actually running.
    cache: Arc<RwLock<Cache>>,
}

impl Rig {
    async fn request(
        &self,
        method: Method,
        uri: &str,
        token: Option<&str>,
        body: Option<&Value>,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(t) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let req = match body {
            Some(v) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(v.to_string())),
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

    async fn post(&self, uri: &str, body: &Value) -> (StatusCode, Value) {
        self.request(Method::POST, uri, Some(TOKEN), Some(body))
            .await
    }

    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.request(Method::GET, uri, Some(TOKEN), None).await
    }

    async fn activate(&self, revision: &str) -> (StatusCode, Value) {
        self.request(
            Method::POST,
            &format!("/v1/models/{revision}/activate"),
            Some(TOKEN),
            None,
        )
        .await
    }

    async fn delete(&self, revision: &str) -> (StatusCode, Value) {
        self.request(
            Method::DELETE,
            &format!("/v1/models/{revision}"),
            Some(TOKEN),
            None,
        )
        .await
    }

    /// Every audit row for one subject, oldest first. Read straight from the
    /// table for the same reason the states are: a handler that answered
    /// `201` while recording nothing would pass any test that only read
    /// replies.
    async fn trail(&self, subject: &str) -> Vec<AuditRow> {
        self.db
            .query(
                "SELECT actor, action, outcome, detail, document
                   FROM control_audit WHERE subject = $1 ORDER BY id",
                &[&subject],
            )
            .await
            .expect("read the trail")
            .iter()
            .map(|r| AuditRow {
                actor: r.get("actor"),
                action: r.get("action"),
                outcome: r.get("outcome"),
                detail: r.get("detail"),
                document: r.get("document"),
            })
            .collect()
    }

    /// What the engine's retained health says, as if it had just published.
    /// `None` withdraws it, which is what the cache holds before the engine
    /// has ever answered.
    async fn engine_says(&self, health: Option<Value>) {
        let mut cache = self.cache.write().await;
        match health {
            Some(doc) => {
                cache
                    .health
                    .insert(control::engine::SERVICE.to_string(), doc);
            }
            None => {
                cache.health.remove(control::engine::SERVICE);
            }
        }
    }

    /// The state the database holds for a revision, or `None` if it holds no
    /// such row. Read straight from the table: a handler that answered "draft"
    /// while writing nothing would pass every test that only read replies.
    async fn stored_state(&self, revision: &str) -> Option<String> {
        self.db
            .query_opt("SELECT state FROM models WHERE revision = $1", &[&revision])
            .await
            .expect("read the state")
            .map(|row| row.get(0))
    }
}

#[derive(Debug, Clone)]
struct AuditRow {
    actor: String,
    action: String,
    outcome: String,
    detail: Option<String>,
    document: Option<Value>,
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

/// A rig for one test, with its own corner of the `models` table.
///
/// `scope` names that corner: every revision this test writes begins with it,
/// and so does the root. Tests therefore cannot see each other's rows, and the
/// cleanup below is exact rather than a `TRUNCATE` that would take the seeded
/// models with it.
async fn rig(scope: &str, writable: &[&str], configs: &[(&str, Value)]) -> Rig {
    let db = connect().await;
    schema::ensure_schema(&db).await.expect("model schema");
    control::identity::store::ensure_schema(&db)
        .await
        .expect("identity schema");
    db.execute(
        "DELETE FROM models WHERE revision LIKE $1 OR root LIKE $2",
        &[&format!("{scope}-%"), &format!("demo/wh/{scope}%")],
    )
    .await
    .expect("clear this test's rows");
    // The trail does not cascade with the model -- that is the point of it --
    // so a rerun has to clear its own rows or a count would grow every time.
    db.execute(
        "DELETE FROM control_audit WHERE subject LIKE $1",
        &[&format!("{scope}-%")],
    )
    .await
    .expect("clear this test's trail");

    let desired: BTreeMap<String, Value> = configs
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect();
    let cache = Arc::new(RwLock::new(Cache {
        desired,
        ..Cache::default()
    }));
    let db = Arc::new(db);
    let figures = Arc::new(Figures::new());
    let state = Arc::new(AppState {
        db: Arc::clone(&db),
        transactions: control::transactions::Transactions::on(connect().await),
        cache: Arc::clone(&cache),
        token: TOKEN.to_string(),
        site: "plant-1".to_string(),
        horizon: Duration::seconds(30),
        // The model write path publishes nothing. A publisher that refuses
        // everything turns "it quietly published something" into a failure
        // rather than something no test would notice.
        publisher: Arc::new(NoPublisher),
        writable_roots: writable.iter().map(|s| (*s).to_string()).collect(),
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
        cache,
    }
}

/// A valid model: one boolean attribute, from a gateway and source the test
/// may or may not have configured.
fn model_doc(revision: &str, root: &str) -> Value {
    json!({
        "revision": revision,
        "root": root,
        "attributes": [{
            "id": 1,
            "path": format!("{root}/press/state/running"),
            "raw_topic": COLLECTED_TOPIC,
            "gateway": "gw1",
            "source": "plc1",
            "kind": "boolean",
        }],
    })
}

/// A model whose single attribute sits on a path another model owns.
fn model_doc_on_path(revision: &str, root: &str, path: &str) -> Value {
    json!({
        "revision": revision,
        "root": root,
        "attributes": [{
            "id": 1,
            "path": path,
            "raw_topic": COLLECTED_TOPIC,
            "gateway": "gw1",
            "source": "plc1",
            "kind": "boolean",
        }],
    })
}

/// A retained gateway configuration that does collect the tag the models
/// above name, so a test about the lifecycle is not drowned in reachability
/// warnings.
///
/// The schema's own committed example rather than a hand-written document: a
/// fixture invented here could drift from the contract and leave these tests
/// proving that reachability works against configurations no gateway would
/// ever be sent.
fn gw1_collecting() -> (&'static str, Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../schemas/examples/valid/gateway-config/minimal.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path:?}: {e}"));
    let config: Value = serde_json::from_str(&text).expect("the example is json");
    assert_eq!(
        config["gateway_id"], "gw1",
        "the gateway-config example these tests build on was re-addressed"
    );
    ("gw1", config)
}

/// The one tag that example collects, as the gateway would publish it.
const COLLECTED_TOPIC: &str = "raw/gw1/plc1/ns=2;s=Temp";

fn kinds(findings: &Value) -> Vec<&str> {
    findings
        .as_array()
        .map(|a| a.iter().filter_map(|f| f["kind"].as_str()).collect())
        .unwrap_or_default()
}

// --- drafts ----------------------------------------------------------------

/// A draft is stored, is readable, round-trips back into a POST -- and is not
/// something the engine or the console can see, because it shares its line's
/// root and would otherwise show up as a second, permanently empty tree.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_draft_is_stored_readable_and_invisible_to_the_engine() {
    let rig = rig("draft", &["demo"], &[gw1_collecting()]).await;
    let revision = "draft-1";
    let root = "demo/wh/draft/line1";
    let doc = model_doc(revision, root);

    let (status, body) = rig.post("/v1/models", &doc).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["revision"], revision);
    assert_eq!(body["root"], root);
    assert_eq!(body["state"], "draft");
    assert_eq!(
        kinds(&body["warnings"]),
        Vec::<&str>::new(),
        "a model whose gateway collects its tag warned about something"
    );

    assert_eq!(rig.stored_state(revision).await.as_deref(), Some("draft"));

    let (status, served) = rig.get(&format!("/v1/models/{revision}")).await;
    assert_eq!(status, StatusCode::OK, "{served}");
    let submitted = Model::from_json(&doc.to_string()).expect("the fixture parses");
    let returned =
        Model::from_json(&served.to_string()).expect("what the API served is a model document");
    assert_eq!(
        returned, submitted,
        "the stored document is not the one that was written"
    );

    // The real round-trip: what came out, posted back under a new revision, is
    // accepted. An extra field or a renamed one would be refused here, because
    // the model schema denies unknown fields.
    let mut again = served.clone();
    again["revision"] = json!("draft-1-copy");
    let (status, body) = rig.post("/v1/models", &again).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "the served document would not post back: {body}"
    );

    // Neither query a reader uses may see it.
    let engine_sees = schema::load_models(&rig.db).await.expect("load_models");
    assert!(
        !engine_sees.iter().any(|m| m.revision == revision),
        "the engine would run a draft"
    );
    let console_sees = control::store::models(&rig.db)
        .await
        .expect("store::models");
    assert!(
        !console_sees.iter().any(|m| m.revision == revision),
        "the console would show a draft's empty tree"
    );
}

/// An invalid model is refused with everything wrong with it, and nothing is
/// written -- a half-stored model is worse than no model, because the next
/// POST of the corrected document would collide with it.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn an_invalid_model_is_refused_with_its_problems_and_nothing_is_stored() {
    let rig = rig("invalid", &["demo"], &[gw1_collecting()]).await;
    let revision = "invalid-1";
    let mut doc = model_doc(revision, "demo/wh/invalid/line1");
    // Two problems, so the response has to carry more than the first: a path
    // outside the root, and a raw_topic that contradicts its own gateway.
    doc["attributes"][0]["path"] = json!("demo/wh/elsewhere/press/state/running");
    doc["attributes"][0]["raw_topic"] = json!("raw/gw9/plc9/ns=2;s=Temp");

    let (status, body) = rig.post("/v1/models", &doc).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["revision"], revision);
    let problems = body["problems"].as_array().expect("problems is a list");
    assert!(
        problems.len() >= 2,
        "only {} problem(s) reported, so a fix-and-retry loop is one per deploy: {body}",
        problems.len()
    );

    assert_eq!(
        rig.stored_state(revision).await,
        None,
        "a refused model left a row behind"
    );
    let (status, _) = rig.get(&format!("/v1/models/{revision}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// A body that is not a model document is the caller's mistake on POST, and a
/// perfectly good answer on `:validate` -- an editor checking as someone types
/// asked a question, and "this does not parse yet" is the answer.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn an_unreadable_body_is_refused_on_post_and_answered_on_validate() {
    let rig = rig("unreadable", &["demo"], &[]).await;

    for body in [json!({"revision": "x"}), json!("not even an object")] {
        let (status, reply) = rig.post("/v1/models", &body).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{body} was not refused as unreadable: {reply}"
        );
        assert!(
            reply["error"].as_str().unwrap_or("").len() > 10,
            "no usable message: {reply}"
        );

        let (status, reply) = rig.post("/v1/models:validate", &body).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "validate refused the request instead of answering it: {reply}"
        );
        assert_eq!(reply["valid"], false);
        assert_eq!(
            reply["problems"].as_array().map(Vec::len),
            Some(1),
            "{reply}"
        );
    }
}

/// `:validate` is read-only. An editor calls it on every keystroke; if it
/// stored anything, the first real POST would collide with the editor's own
/// typing.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn validate_reports_reachability_and_writes_nothing() {
    let rig = rig("validate", &["demo"], &[]).await;
    let revision = "validate-1";
    let doc = model_doc(revision, "demo/wh/validate/line1");

    let (status, body) = rig.post("/v1/models:validate", &doc).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["valid"], true);
    assert_eq!(body["revision"], revision);
    assert_eq!(body["problems"].as_array().map(Vec::len), Some(0));
    // No gateway configuration was published, so the one attribute is
    // unreachable -- which is a warning about the plant, not about the model.
    assert_eq!(kinds(&body["warnings"]), vec!["gateway_not_configured"]);
    assert_eq!(kinds(&body["refusals"]), Vec::<&str>::new());

    assert_eq!(
        rig.stored_state(revision).await,
        None,
        "validate stored the document it was asked about"
    );
}

/// A document that parses but is not a usable model is `valid: false` with
/// every problem listed -- the same answer a POST would refuse with, before
/// anything is written. An editor that trusted a bare `valid` field would
/// otherwise let someone save a model the write path then rejects.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn validate_reports_the_problems_a_post_would_be_refused_for() {
    let rig = rig("validate-bad", &["demo"], &[gw1_collecting()]).await;
    let revision = "validate-bad-1";
    let mut doc = model_doc(revision, "demo/wh/validate-bad/line1");
    doc["attributes"][0]["path"] = json!("demo/wh/somewhere-else/press/state/running");
    doc["attributes"][0]["raw_topic"] = json!("raw/gw9/plc9/ns=2;s=Temp");

    let (status, body) = rig.post("/v1/models:validate", &doc).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["valid"], false,
        "an invalid model was reported as valid: {body}"
    );
    assert_eq!(body["revision"], revision);
    let problems = body["problems"].as_array().expect("problems is a list");
    assert!(
        problems.len() >= 2,
        "only {} problem(s): {body}",
        problems.len()
    );

    // The same document, posted, is refused for the same reasons -- so a
    // console can trust `:validate` as a preview of the write.
    let (post_status, post_body) = rig.post("/v1/models", &doc).await;
    assert_eq!(post_status, StatusCode::UNPROCESSABLE_ENTITY, "{post_body}");
    assert_eq!(
        post_body["problems"], body["problems"],
        "validate and post disagree about what is wrong with one document"
    );
    assert_eq!(rig.stored_state(revision).await, None);
}

/// A revision's meaning must not change: samples already stored carry it. So a
/// second write of one revision is refused whatever state the first is in, and
/// the caller is told which state, because that decides what it can do next.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_revision_that_exists_is_refused_and_told_what_state_it_is_in() {
    let rig = rig("exists", &["demo"], &[gw1_collecting()]).await;
    let revision = "exists-1";
    let doc = model_doc(revision, "demo/wh/exists/line1");

    let (status, _) = rig.post("/v1/models", &doc).await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = rig.post("/v1/models", &doc).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["revision"], revision);
    assert_eq!(body["state"], "draft");

    // And again once it is running, where the state a caller is told is the
    // difference between "delete it and retry" and "write a new revision".
    let (status, _) = rig.activate(revision).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = rig.post("/v1/models", &doc).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["state"], "active");
}

// --- activation ------------------------------------------------------------

/// Activating a revision retires whichever revision of that line was running,
/// and says which one -- the retired revision is the thing an operator rolls
/// back to, so it cannot be left for them to work out.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn activation_retires_the_running_revision_and_names_it() {
    let rig = rig("activate", &["demo"], &[gw1_collecting()]).await;
    let root = "demo/wh/activate/line1";
    let (first, second) = ("activate-1", "activate-2");

    for revision in [first, second] {
        let (status, body) = rig.post("/v1/models", &model_doc(revision, root)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    let (status, body) = rig.activate(first).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["root"], root);
    assert_eq!(
        body["retired"],
        Value::Null,
        "nothing was running to retire"
    );
    assert_eq!(body["already_active"], false);
    assert!(
        body["adopted"]
            .as_str()
            .unwrap_or("")
            .contains("few seconds"),
        "the reply does not say when the engine picks this up: {body}"
    );

    let (status, body) = rig.activate(second).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["retired"], first, "the running revision was not named");

    assert_eq!(rig.stored_state(first).await.as_deref(), Some("retired"));
    assert_eq!(rig.stored_state(second).await.as_deref(), Some("active"));

    // One line, one running revision, and the console's list says which.
    let (status, body) = rig.get("/v1/lines").await;
    assert_eq!(status, StatusCode::OK);
    let line = body["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["root"] == root)
        .unwrap_or_else(|| panic!("the line is missing from {body}"));
    assert_eq!(line["active"], second);
    assert_eq!(line["revisions"].as_array().map(Vec::len), Some(2));
    let activated: Vec<&Value> = line["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["state"] == "active")
        .collect();
    assert_eq!(activated.len(), 1);
    assert!(
        !activated[0]["activated_at"].is_null(),
        "the running revision has no activation time: {line}"
    );

    // Activation is a POST that a console may retry; asking for the state the
    // line is already in succeeds rather than failing on the index.
    let (status, body) = rig.activate(second).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["already_active"], true);
    assert_eq!(rig.stored_state(second).await.as_deref(), Some("active"));
}

/// Activation is a decision; running it is a separate fact. The engine adopts
/// models at start and this API cannot restart it, so a revision can be active
/// and not running for as long as the engine's process lives -- and before
/// `/v1/lines` carried both, nothing in the product said so.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_line_reports_what_is_configured_and_what_the_engine_is_running() {
    let rig = rig("running", &["demo"], &[gw1_collecting()]).await;
    let root = "demo/wh/running/line1";
    let first = "running-1";
    let second = "running-2";

    for revision in [first, second] {
        let (status, body) = rig.post("/v1/models", &model_doc(revision, root)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    assert_eq!(rig.activate(first).await.0, StatusCode::OK);

    // Nothing has been heard from the engine. The reply must not fill that in
    // with an empty list: "we have not heard" and "it is running nothing" send
    // an operator to two different places.
    rig.engine_says(None).await;
    let line = line_in(&rig, root).await;
    assert_eq!(line.0["active"], first);
    assert!(
        line.0["running"].is_null() && line.0["in_step"].is_null(),
        "a silent engine must not be reported as running anything: {}",
        line.0
    );
    assert_eq!(line.1["why"], control::engine::SILENT);
    assert!(line.1["revisions"].is_null());

    // Now it answers, and it is running what was activated.
    rig.engine_says(Some(engine_health("online", Some(&[first]))))
        .await;
    let line = line_in(&rig, root).await;
    assert_eq!(line.0["running"], json!([first]));
    assert_eq!(line.0["in_step"], true);
    assert_eq!(line.1["revisions"], json!([first]));
    assert_eq!(line.1["why"], Value::Null);

    // The second revision is activated. The database moves; the engine does
    // not, because nothing restarted it. This is the gap the increment exists
    // to make visible.
    assert_eq!(rig.activate(second).await.0, StatusCode::OK);
    let line = line_in(&rig, root).await;
    assert_eq!(line.0["active"], second);
    assert_eq!(
        line.0["running"],
        json!([first]),
        "the engine is still running the retired revision: {}",
        line.0
    );
    assert_eq!(
        line.0["in_step"], false,
        "a line configured one way and running another is not in step: {}",
        line.0
    );

    // A dead engine's last will is retained on the same topic as its report.
    // Reading the list without reading `status` is how its models would go on
    // looking like they were running.
    let mut will = engine_health("offline", None);
    will["revisions"] = json!([first]);
    rig.engine_says(Some(will)).await;
    let line = line_in(&rig, root).await;
    assert!(
        line.0["running"].is_null(),
        "an offline engine runs nothing, whatever its retained message lists: {}",
        line.0
    );
    assert_eq!(line.1["why"], control::engine::OFFLINE);
}

/// A revision the engine runs that no stored line claims keeps publishing to
/// the UNS tree and shows up on no line, so it is reported apart.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_revision_the_database_has_never_heard_of_is_reported_apart() {
    let rig = rig("orphan", &["demo"], &[gw1_collecting()]).await;
    let root = "demo/wh/orphan/line1";
    let revision = "orphan-1";

    assert_eq!(
        rig.post("/v1/models", &model_doc(revision, root)).await.0,
        StatusCode::CREATED
    );
    assert_eq!(rig.activate(revision).await.0, StatusCode::OK);
    rig.engine_says(Some(engine_health(
        "online",
        Some(&[revision, "orphan-deleted"]),
    )))
    .await;

    let (line, engine) = line_in(&rig, root).await;
    assert_eq!(line["in_step"], true, "this line itself agrees: {line}");
    let unaccounted = engine["unaccounted"]
        .as_array()
        .unwrap_or_else(|| panic!("the engine block carries no unaccounted list: {engine}"));
    assert!(
        unaccounted.contains(&json!("orphan-deleted")),
        "a revision no line claims must be named: {engine}"
    );
    assert!(
        !unaccounted.contains(&json!(revision)),
        "a revision a line does claim must not be: {engine}"
    );
}

/// One line out of `GET /v1/lines`, with the reply's engine block beside it.
async fn line_in(rig: &Rig, root: &str) -> (Value, Value) {
    let (status, body) = rig.get("/v1/lines").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let line = body["lines"]
        .as_array()
        .unwrap_or_else(|| panic!("no lines in {body}"))
        .iter()
        .find(|l| l["root"] == root)
        .unwrap_or_else(|| panic!("the line {root} is missing from {body}"))
        .clone();
    (line, body["engine"].clone())
}

/// A health message as the modelling engine publishes it. `None` for the
/// revisions is the last will, which carries no list at all.
fn engine_health(status: &str, revisions: Option<&[&str]>) -> Value {
    let mut doc = json!({
        "status": status,
        "ts": "2026-12-17T10:00:00Z",
        "version": "0.1.0",
    });
    if let Some(revisions) = revisions {
        doc["revisions"] = json!(revisions);
    }
    doc
}

/// A topic collision warns when a draft is written and refuses when it is
/// activated. A draft publishes nothing, and may exist precisely to fix the
/// collision; from activation on, both models would publish to one topic, each
/// with its own `seq`, and stored history would silently lose one of them.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_collision_warns_on_the_draft_and_refuses_the_activation() {
    let rig = rig("collide", &["demo"], &[gw1_collecting()]).await;
    let line = "demo/wh/collide/line1";
    let contested = format!("{line}/press/state/running");

    // The line, running.
    let (status, _) = rig
        .post("/v1/models", &model_doc("collide-line", line))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = rig.activate("collide-line").await;
    assert_eq!(status, StatusCode::OK);

    // A second model, rooted at the area above it, claiming the same topic.
    let area = model_doc_on_path("collide-area", "demo/wh/collide", &contested);
    let (status, body) = rig.post("/v1/models", &area).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "a draft was refused for a collision it may exist to fix: {body}"
    );
    assert_eq!(kinds(&body["refusals"]), vec!["topic_collision"]);
    assert_eq!(
        body["refusals"][0]["revision"], "collide-line",
        "the refusal does not name the model already publishing it: {body}"
    );
    assert_eq!(body["refusals"][0]["path"], contested.as_str());

    let (status, body) = rig.activate("collide-area").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(kinds(&body["refusals"]), vec!["topic_collision"]);
    assert_eq!(
        rig.stored_state("collide-area").await.as_deref(),
        Some("draft"),
        "a refused activation changed the state anyway"
    );
    assert_eq!(
        rig.stored_state("collide-line").await.as_deref(),
        Some("active"),
        "a refused activation retired the running revision"
    );

    // The one refusal with no `ModelError` behind it, so the only one whose
    // row the handler has to remember by itself.
    let rows = rig.trail("collide-area").await;
    let refusals: Vec<&AuditRow> = rows
        .iter()
        .filter(|r| r.action == "activate" && r.outcome == "refused")
        .collect();
    assert_eq!(
        refusals.len(),
        1,
        "the refused activation left no row: {rows:?}"
    );
    assert!(
        refusals[0]
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("collide"),
        "the row does not say why it was refused: {refusals:?}"
    );
}

/// A model rooted where the broker will not let the engine publish runs,
/// computes, and has every publish refused -- which from the console looks
/// like an engine that has stopped working. It is a warning, not a refusal:
/// this service reads the ACL from a flag, and a flag can be wrong.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_root_outside_the_engines_acl_warns_but_is_still_stored() {
    let rig = rig("unwritable", &["demo"], &[gw1_collecting()]).await;
    let revision = "unwritable-1";
    // `demo` must not cover `demonstration`: the broker matches by level, and
    // so does the check this asserts on.
    let doc = model_doc_on_path(
        revision,
        "demonstration/wh/line1",
        "demonstration/wh/line1/press/state/running",
    );

    let (status, body) = rig.post("/v1/models", &doc).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(
        kinds(&body["warnings"]).contains(&"root_not_writable"),
        "a root the engine cannot publish to was stored with no warning: {body}"
    );
    assert_eq!(
        kinds(&body["refusals"]),
        Vec::<&str>::new(),
        "an unwritable root refused the write instead of warning: {body}"
    );
    assert_eq!(rig.stored_state(revision).await.as_deref(), Some("draft"));

    rig.db
        .execute("DELETE FROM models WHERE revision = $1", &[&revision])
        .await
        .expect("clean up the out-of-scope root");
}

/// The engine takes up a newly activated revision with nothing carried over, so
/// its current KPI window starts from empty. Saying nothing
/// would be the engine quietly publishing a discontinuity.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn activating_a_model_with_kpis_warns_that_its_window_restarts() {
    let rig = rig("kpi", &["demo"], &[]).await;
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/models-kpi/water-treatment.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path:?}: {e}"));
    let mut doc: Value = serde_json::from_str(&text).expect("the fixture is json");
    let revision = "kpi-1";
    doc["revision"] = json!(revision);
    let expected: Vec<String> = doc["kpis"]
        .as_array()
        .expect("the kpi fixture has kpis")
        .iter()
        .map(|k| k["path"].as_str().unwrap().to_string())
        .collect();
    assert!(!expected.is_empty());

    let (status, body) = rig.post("/v1/models", &doc).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The draft is not where the discontinuity happens, so it is not where the
    // warning belongs.
    assert!(
        !kinds(&body["warnings"]).contains(&"kpi_window_restarts"),
        "a draft warned about a window that only restarts on activation: {body}"
    );

    let (status, body) = rig.activate(revision).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let warning = body["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["kind"] == "kpi_window_restarts")
        .unwrap_or_else(|| panic!("no window warning on a kpi model: {body}"));
    let named: Vec<&str> = warning["paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    for kpi in &expected {
        assert!(
            named.contains(&kpi.as_str()),
            "{kpi} was not named: {warning}"
        );
    }

    rig.db
        .execute("DELETE FROM models WHERE revision = $1", &[&revision])
        .await
        .expect("clean up the kpi revision");
}

// --- deletion and absence ---------------------------------------------------

/// A draft can be deleted; a revision that has run cannot. Every sample stored
/// while it ran carries its revision string, and deleting the row would leave
/// those rows naming a model nothing can describe.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_draft_can_be_deleted_and_a_running_revision_cannot() {
    let rig = rig("delete", &["demo"], &[gw1_collecting()]).await;
    let root = "demo/wh/delete/line1";
    let (doomed, running) = ("delete-1", "delete-2");
    for revision in [doomed, running] {
        let (status, _) = rig.post("/v1/models", &model_doc(revision, root)).await;
        assert_eq!(status, StatusCode::CREATED);
    }

    let (status, body) = rig.delete(doomed).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(rig.stored_state(doomed).await, None);
    let (status, _) = rig.get(&format!("/v1/models/{doomed}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The children went with it rather than being orphaned by the delete.
    let orphans: i64 = rig
        .db
        .query_one(
            "SELECT count(*) FROM model_attributes WHERE model_revision = $1",
            &[&doomed],
        )
        .await
        .expect("count attributes")
        .get(0);
    assert_eq!(orphans, 0, "the deleted draft left its attributes behind");

    let (status, _) = rig.activate(running).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = rig.delete(running).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["state"], "active");
    assert_eq!(body["wanted"], "draft");
    assert_eq!(
        rig.stored_state(running).await.as_deref(),
        Some("active"),
        "a refused delete removed it anyway"
    );
}

/// A revision nobody stored is a 404 on every route that names one -- not a
/// 500, and not a 409 that would read as "it exists and is in the wrong
/// state".
#[tokio::test]
#[ignore = "needs the compose database"]
async fn an_unknown_revision_is_not_found_on_every_route_that_names_one() {
    let rig = rig("missing", &["demo"], &[]).await;
    let unknown = "missing-nothing-wrote-this";

    for (status, body) in [
        rig.get(&format!("/v1/models/{unknown}")).await,
        rig.activate(unknown).await,
        rig.delete(unknown).await,
    ] {
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(
            body["revision"], unknown,
            "the 404 does not say what was missing: {body}"
        );
    }
}

// --- authentication ----------------------------------------------------------

/// Every write route is behind the bearer token, and a refused request writes
/// nothing. A route added to the router without the check would serve a
/// plant's configuration -- and accept changes to it -- to whoever finds the
/// port.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn every_model_route_refuses_a_request_without_the_token() {
    let rig = rig("auth", &["demo"], &[gw1_collecting()]).await;
    let revision = "auth-1";
    let doc = model_doc(revision, "demo/wh/auth/line1");

    let routes: Vec<(Method, String, Option<&Value>)> = vec![
        (Method::GET, "/v1/lines".into(), None),
        (Method::POST, "/v1/models".into(), Some(&doc)),
        (Method::POST, "/v1/models:validate".into(), Some(&doc)),
        (Method::GET, format!("/v1/models/{revision}"), None),
        (
            Method::POST,
            format!("/v1/models/{revision}/activate"),
            None,
        ),
        (Method::DELETE, format!("/v1/models/{revision}"), None),
    ];

    for wrong in [None, Some("not-the-token"), Some("")] {
        for (method, uri, body) in &routes {
            let (status, reply) = rig.request(method.clone(), uri, wrong, *body).await;
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "{method} {uri} answered {status} to token {wrong:?}: {reply}"
            );
        }
    }

    assert_eq!(
        rig.stored_state(revision).await,
        None,
        "an unauthenticated POST stored a model"
    );

    // And the same POST with the token is accepted, so the test is about the
    // token and not about a body every route happened to reject.
    let (status, body) = rig.post("/v1/models", &doc).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

// --- the trail ---------------------------------------------------------------

/// Every change the API makes leaves a row saying who asked, what they asked
/// for, and what they submitted. Without the document, "what exactly did we
/// activate on the 14th" is unanswerable the moment the revision is retired.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn every_accepted_write_leaves_a_row_naming_who_and_what() {
    let rig = rig("trail", &["demo"], &[gw1_collecting()]).await;
    let doc = model_doc("trail-1", "demo/wh/trail/line1");

    let (status, _) = rig.post("/v1/models", &doc).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = rig.activate("trail-1").await;
    assert_eq!(status, StatusCode::OK);

    let rows = rig.trail("trail-1").await;
    assert_eq!(
        rows.iter().map(|r| r.action.as_str()).collect::<Vec<_>>(),
        ["create_draft", "activate"],
        "the trail does not read as what happened: {rows:?}"
    );
    for row in &rows {
        assert_eq!(row.outcome, "accepted");
        assert_eq!(
            row.actor, ACTOR,
            "a row nobody is attributed to cannot answer who did it"
        );
    }
    assert_eq!(
        rows[0].document.as_ref(),
        Some(&doc),
        "the draft was recorded without the document it was written from"
    );
    assert!(
        rows[1]
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("no revision was running"),
        "the activation recorded nothing about what it replaced: {rows:?}"
    );

    // Activation is a POST that may be retried, and a retry that changes
    // nothing is still somebody asking for it. A trail that silently drops
    // the retry cannot explain the gap between two rows.
    let (status, body) = rig.activate("trail-1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["already_active"], true);
    let rows = rig.trail("trail-1").await;
    assert_eq!(
        rows.len(),
        3,
        "a retried activation left no trace of itself: {rows:?}"
    );
    assert!(
        rows[2]
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("already active"),
        "{rows:?}"
    );
}

/// A refused write is the half of the trail an operator actually opens it
/// for. These have rolled their transaction back, so nothing records them
/// except the handler.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_refused_write_is_recorded_with_what_was_wrong() {
    let rig = rig("refusal", &["demo"], &[gw1_collecting()]).await;
    let doc = model_doc("refusal-1", "demo/wh/refusal/line1");

    let (status, _) = rig.post("/v1/models", &doc).await;
    assert_eq!(status, StatusCode::CREATED);
    // The same revision again: a conflict, and the clearest case of a write
    // that changed nothing and must still be answerable for.
    let (status, _) = rig.post("/v1/models", &doc).await;
    assert_eq!(status, StatusCode::CONFLICT);

    let rows = rig.trail("refusal-1").await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0].outcome, "accepted");
    assert_eq!(rows[1].outcome, "refused");
    assert!(
        rows[1]
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("already stored"),
        "the refusal was recorded without saying why: {rows:?}"
    );
    assert_eq!(
        rig.stored_state("refusal-1").await.as_deref(),
        Some("draft"),
        "the refused write changed the stored state"
    );

    // A body that will not parse at all is refused before `modelling` sees it
    // -- 400, because there is nothing to show a problem under -- and is
    // exactly the attempt worth keeping.
    let unreadable = json!({ "revision": "refusal-2", "root": "demo/wh/refusal/line2" });
    let (status, _) = rig.post("/v1/models", &unreadable).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let rows = rig.trail("refusal-2").await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].outcome, "refused");
    assert_eq!(rows[0].action, "create_draft");
    assert_eq!(
        rows[0].document.as_ref(),
        Some(&unreadable),
        "the body that was refused was not kept: {rows:?}"
    );
    assert!(
        rig.stored_state("refusal-2").await.is_none(),
        "a document that is not a model was stored"
    );

    // And a document that reads perfectly well and is wrong: 422, refused by
    // `validate` inside the transaction, which rolls back.
    let invalid = model_doc_on_path("refusal-3", "demo/wh/refusal/line3", "elsewhere/temp");
    let (status, _) = rig.post("/v1/models", &invalid).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let rows = rig.trail("refusal-3").await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].outcome, "refused");
    assert!(
        rows[0]
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("not valid"),
        "{rows:?}"
    );
    assert!(
        rig.stored_state("refusal-3").await.is_none(),
        "an invalid model was stored"
    );
}

/// The only reason `document` exists. Once the draft is deleted the row in
/// `models` is gone and nothing else in the database remembers what it said.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_submitted_document_outlives_the_revision_it_described() {
    let rig = rig("outlive", &["demo"], &[gw1_collecting()]).await;
    let doc = model_doc("outlive-1", "demo/wh/outlive/line1");

    rig.post("/v1/models", &doc).await;
    let (status, _) = rig.delete("outlive-1").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        rig.stored_state("outlive-1").await.is_none(),
        "the draft was not deleted"
    );

    let rows = rig.trail("outlive-1").await;
    assert_eq!(
        rows.iter().map(|r| r.action.as_str()).collect::<Vec<_>>(),
        ["create_draft", "delete_draft"],
        "{rows:?}"
    );
    assert_eq!(
        rows[0].document.as_ref(),
        Some(&doc),
        "the trail cascaded with the model, so what was deleted is now unknowable"
    );
}

/// The reason the row is written inside the operation's own transaction: a
/// refusal that rolled back must leave no row claiming the change was made,
/// and a change that committed must leave one.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn an_accepted_row_means_the_change_is_in_the_database() {
    let rig = rig("atomic", &["demo"], &[gw1_collecting()]).await;

    // Activating a revision that does not exist: refused, and there is no
    // state for it to have changed.
    let (status, _) = rig.activate("atomic-missing").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let rows = rig.trail("atomic-missing").await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].outcome, "refused");
    assert_eq!(rows[0].action, "activate");

    // And where a row says accepted, the state it claims is there.
    let doc = model_doc("atomic-1", "demo/wh/atomic/line1");
    rig.post("/v1/models", &doc).await;
    rig.activate("atomic-1").await;
    let rows = rig.trail("atomic-1").await;
    for row in rows.iter().filter(|r| r.outcome == "accepted") {
        let state = rig.stored_state("atomic-1").await;
        assert!(
            state.is_some(),
            "{} was recorded as accepted and the row is not there",
            row.action
        );
    }
    assert_eq!(
        rig.stored_state("atomic-1").await.as_deref(),
        Some("active")
    );
}

/// What `/metrics` will report. Counted here rather than only exposed,
/// because a figure nothing moves is indistinguishable from a quiet service.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_figures_count_what_the_api_did() {
    let rig = rig("figures", &["demo"], &[gw1_collecting()]).await;
    let doc = model_doc("figures-1", "demo/wh/figures/line1");

    assert_eq!(metrics::get(&rig.figures, Id::WritesAccepted), 0);
    rig.post("/v1/models", &doc).await;
    rig.activate("figures-1").await;
    assert_eq!(
        metrics::get(&rig.figures, Id::WritesAccepted),
        2,
        "a draft and an activation moved the accepted figure by something else"
    );

    rig.post("/v1/models", &doc).await; // a conflict
    assert_eq!(metrics::get(&rig.figures, Id::WritesRefused), 1);
    assert_eq!(
        metrics::get(&rig.figures, Id::WritesFailed),
        0,
        "a caller's conflict was counted as this service failing"
    );

    assert_eq!(metrics::get(&rig.figures, Id::Unauthorised), 0);
    let (status, _) = rig
        .request(Method::GET, "/v1/lines", Some("not-the-token"), None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // A read, deliberately: a token that stopped working is one incident
    // whichever endpoint noticed it.
    assert_eq!(metrics::get(&rig.figures, Id::Unauthorised), 1);

    assert_eq!(
        metrics::get(&rig.figures, Id::AuditWriteFailures),
        0,
        "the trail has holes in it"
    );

    // How much a console is being warned about, not how often a request
    // carried any warning at all: two unreachable attributes are two
    // findings, and a figure that moved by one would say the second was fine.
    assert_eq!(metrics::get(&rig.figures, Id::ReachabilityWarnings), 0);
    let two_problems = json!({
        "revision": "figures-2",
        "root": "demo/wh/figures/line2",
        "attributes": [
            {
                "id": 1,
                "path": "demo/wh/figures/line2/press/state/a",
                "raw_topic": "raw/gw9/plc1/ns=2;s=A",
                "gateway": "gw9",
                "source": "plc1",
                "kind": "real",
            },
            {
                "id": 2,
                "path": "demo/wh/figures/line2/press/state/b",
                "raw_topic": "raw/gw9/plc1/ns=2;s=B",
                "gateway": "gw9",
                "source": "plc1",
                "kind": "real",
            },
        ],
    });
    let (status, body) = rig.post("/v1/models", &two_problems).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["warnings"].as_array().map(Vec::len),
        Some(2),
        "the reply did not carry both findings: {body}"
    );
    assert_eq!(
        metrics::get(&rig.figures, Id::ReachabilityWarnings),
        2,
        "two findings moved the figure by something other than two"
    );
}
