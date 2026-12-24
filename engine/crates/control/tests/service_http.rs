//! `/healthz` and `/metrics`: what the service says about itself.
//!
//! Both are unauthenticated, which is the convention everywhere else in this
//! stack and is only defensible while they carry counts and verdicts rather
//! than a plant's configuration. One test holds them to that.
//!
//! The readiness verdict is a pure function tested in `control::health`; what
//! is tested here is the wiring -- that the handler really does probe the
//! database and really does read the broker's state, rather than answering
//! `ok` because it was asked.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use chrono::Duration;
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tokio_postgres::{Client, NoTls};
use tower::ServiceExt;

use control::cache::Cache;
use control::health::Link;
use control::http::{router, AppState};
use control::metrics::Figures;
use control::publish::NoPublisher;
use modelling::model::Model;
use modelling::schema;

const DATABASE_URL: &str = "postgres://uns:uns@localhost:5432/uns";
const TOKEN: &str = "test-token-value";

/// Revisions this suite writes, so its drafts can be counted and cleared
/// without seeing another suite's.
const SCOPE: &str = "svc";

struct Rig {
    app: Router,
    db: Arc<Client>,
    link: Arc<Link>,
    cache: Arc<RwLock<Cache>>,
}

impl Rig {
    async fn get(&self, uri: &str) -> (StatusCode, String) {
        let req = Request::builder()
            .method(Method::GET)
            .uri(uri)
            .body(Body::empty())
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
        (status, String::from_utf8_lossy(&bytes).to_string())
    }

    /// What the modelling engine's retained health says. `None` withdraws it,
    /// which is what the cache holds before the engine has ever answered.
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
}

async fn connect() -> (Client, tokio::task::JoinHandle<()>) {
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| DATABASE_URL.to_string());
    let (client, connection) = tokio_postgres::connect(&url, NoTls)
        .await
        .unwrap_or_else(|e| panic!("connect to {url} (run `make stack-up`): {e}"));
    let handle = tokio::spawn(async move {
        let _ = connection.await;
    });
    (client, handle)
}

/// A service with a live database and, by default, a live broker.
async fn rig(cache: Cache) -> (Rig, tokio::task::JoinHandle<()>) {
    let (db, connection) = connect().await;
    schema::ensure_schema(&db).await.expect("model schema");
    control::identity::store::ensure_schema(&db)
        .await
        .expect("identity schema");
    db.execute(
        "DELETE FROM models WHERE revision LIKE $1 OR root LIKE $2",
        &[&format!("{SCOPE}-%"), &format!("demo/{SCOPE}%")],
    )
    .await
    .expect("clear this suite's rows");

    let db = Arc::new(db);
    let link = Arc::new(Link::new());
    link.connected();
    let cache = Arc::new(RwLock::new(cache));
    let state = Arc::new(AppState {
        db: Arc::clone(&db),
        transactions: control::transactions::Transactions::on(connect().await.0),
        cache: Arc::clone(&cache),
        token: TOKEN.to_string(),
        site: "plant-1".to_string(),
        horizon: Duration::seconds(30),
        publisher: Arc::new(NoPublisher),
        writable_roots: vec!["demo".to_string()],
        secure_cookies: false,
        throttle: Default::default(),
        figures: Arc::new(Figures::new()),
        link: Arc::clone(&link),
        pending: Default::default(),
        sealer: None,
    });
    (
        Rig {
            app: router(state),
            db,
            link,
            cache,
        },
        connection,
    )
}

/// One figure's value out of a Prometheus response.
fn figure(body: &str, name: &str) -> f64 {
    body.lines()
        .find_map(|l| l.strip_prefix(&format!("{name} ")))
        .unwrap_or_else(|| panic!("{name} is not in the response:\n{body}"))
        .parse()
        .expect("a number")
}

fn cache_with(entries: &[(&str, &str, Value)]) -> Cache {
    let mut cache = Cache::default();
    for (ns, gw, doc) in entries {
        cache.apply(&format!("config/{gw}/{ns}"), doc.to_string().as_bytes());
    }
    cache
}

/// Ready means both dependencies answered. The broker's state is the event
/// loop's to report, and a service whose connection has dropped publishes
/// nothing and serves a frozen view of every gateway.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn healthz_is_ready_only_while_both_dependencies_answer() {
    let (rig, _connection) = rig(Cache::default()).await;

    let (status, body) = rig.get("/healthz").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, "ok\n");

    rig.link.disconnected();
    let (status, body) = rig.get("/healthz").await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "a service with no broker connection reported itself healthy"
    );
    assert!(body.contains("broker"), "{body}");

    rig.link.connected();
    let (status, _) = rig.get("/healthz").await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a reconnected service never recovered"
    );
}

/// The database is probed rather than assumed. `tokio_postgres` hands back a
/// client whose connection task has died exactly as readily as a live one, so
/// a handler that reported `ok` for holding a client would report it for a
/// service that cannot store a thing -- which is the historian's failure, in
/// this codebase's own history.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn healthz_answers_503_when_the_database_connection_is_gone() {
    let (rig, connection) = rig(Cache::default()).await;

    let (status, _) = rig.get("/healthz").await;
    assert_eq!(status, StatusCode::OK);

    // Kill the connection task the client writes through. The client itself is
    // unchanged and still looks perfectly usable.
    connection.abort();
    let _ = connection.await;

    let (status, body) = rig.get("/healthz").await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "a service whose database is gone reported itself healthy: {body}"
    );
    assert!(body.contains("database"), "{body}");
}

/// The two gauges that are read rather than tracked, and the counters that
/// are tracked rather than read. A figure nothing has touched must still be
/// exported, or an alert on it does not exist until the first failure.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn metrics_report_the_drafts_and_the_gateways_that_are_behind() {
    let cache = cache_with(&[
        ("desired", "gw1", json!({"revision": 4})),
        (
            "reported",
            "gw1",
            json!({"revision": 4, "status": "applied"}),
        ),
        ("desired", "gw2", json!({"revision": 9})),
        (
            "reported",
            "gw2",
            json!({"revision": 8, "status": "applied"}),
        ),
        ("desired", "gw3", json!({"revision": 1})),
    ]);
    let (rig, _connection) = rig(cache).await;

    // Before and after, because other suites leave active and retired rows in
    // this table: a gauge that counted every model would also read "at least
    // two" and pass an absolute assertion.
    let (_, before) = rig.get("/metrics").await;
    let drafts_before = figure(&before, "control_drafts_outstanding");

    // Two drafts, written straight to the database: what is being tested is
    // the gauge, not the write path.
    for n in 1..=2 {
        let model = Model::from_json(
            &json!({
                "revision": format!("{SCOPE}-{n}"),
                "root": format!("demo/{SCOPE}/line{n}"),
                "attributes": [{
                    "id": 1,
                    "path": format!("demo/{SCOPE}/line{n}/press/state/temp"),
                    "raw_topic": "raw/gw1/plc1/ns=2;s=Temp",
                    "gateway": "gw1",
                    "source": "plc1",
                    "kind": "real",
                }],
            })
            .to_string(),
        )
        .expect("the model parses");
        schema::store_draft(&rig.db, &model, None)
            .await
            .expect("store the draft");
    }

    let (status, body) = rig.get("/metrics").await;
    assert_eq!(status, StatusCode::OK);

    let value = |name: &str| -> f64 { figure(&body, name) };

    assert_eq!(
        value("control_drafts_outstanding") - drafts_before,
        2.0,
        "two drafts were written and the gauge moved by something else:\n{body}"
    );
    assert_eq!(
        value("control_gateways_behind"),
        1.0,
        "gw2 reports revision 8 against a desired 9:\n{body}"
    );
    assert_eq!(
        value("control_gateways_silent"),
        1.0,
        "gw3 has never reported anything:\n{body}"
    );
    assert_eq!(
        value("control_writes_accepted_total"),
        0.0,
        "a figure nothing moved was not exported as zero:\n{body}"
    );
    assert!(
        body.contains("# TYPE control_writes_accepted_total counter"),
        "{body}"
    );

    // Activating one of them leaves the same number of models and one fewer
    // draft. A gauge that counted every row would not move at all, and the
    // before-and-after above cannot tell the two apart on its own.
    schema::activate(&rig.db, &format!("{SCOPE}-1"), None)
        .await
        .expect("activate one of them");
    let (_, after) = rig.get("/metrics").await;
    assert_eq!(
        figure(&after, "control_drafts_outstanding") - drafts_before,
        1.0,
        "activating a draft did not take it out of the gauge:\n{after}"
    );

    rig.db
        .execute(
            "DELETE FROM models WHERE revision LIKE $1",
            &[&format!("{SCOPE}-%")],
        )
        .await
        .expect("clean up");
}

/// The engine half of the same question: what is configured against what is
/// running. Both gauges are read at scrape time, because both move without a
/// request reaching this service -- the engine changes what it is running by
/// itself and nothing here is told.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn metrics_report_whether_the_engine_is_answering_and_what_disagrees() {
    let (rig, _connection) = rig(Cache::default()).await;
    let revision = format!("{SCOPE}-step");
    let root = format!("demo/{SCOPE}/stepline");

    let model = Model::from_json(
        &json!({
            "revision": revision,
            "root": root,
            "attributes": [{
                "id": 1,
                "path": format!("{root}/press/state/temp"),
                "raw_topic": "raw/gw1/plc1/ns=2;s=Temp",
                "gateway": "gw1",
                "source": "plc1",
                "kind": "real",
            }],
        })
        .to_string(),
    )
    .expect("the model parses");
    schema::store_draft(&rig.db, &model, None)
        .await
        .expect("store the draft");
    schema::activate(&rig.db, &revision, None)
        .await
        .expect("activate it");

    // Nothing has been heard from the engine. Nothing is *known* to disagree,
    // which is not the same as agreement -- so the disagreement gauge reads
    // zero and the reporting gauge says why.
    rig.engine_says(None).await;
    let (status, body) = rig.get("/metrics").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        figure(&body, "control_engine_reporting"),
        0.0,
        "a silent engine was reported as answering:\n{body}"
    );
    assert_eq!(
        figure(&body, "control_lines_out_of_step"),
        0.0,
        "lines whose running revision is unknown were counted as disagreeing:\n{body}"
    );

    // Health that cannot answer the question is not an answer either.
    for unusable in [
        json!({"status": "offline", "ts": "2026-12-17T10:00:00Z", "version": "0.1.0"}),
        json!({"status": "online", "ts": "2026-12-17T10:00:00Z", "version": "0.1.0"}),
    ] {
        rig.engine_says(Some(unusable.clone())).await;
        let (_, body) = rig.get("/metrics").await;
        assert_eq!(
            figure(&body, "control_engine_reporting"),
            0.0,
            "{unusable} was read as a revision list:\n{body}"
        );
    }

    // Now it answers, and it is running nothing this line configured.
    rig.engine_says(Some(json!({
        "status": "online",
        "ts": "2026-12-17T10:00:00Z",
        "version": "0.1.0",
        "revisions": [],
    })))
    .await;
    let (_, body) = rig.get("/metrics").await;
    assert_eq!(figure(&body, "control_engine_reporting"), 1.0, "{body}");
    // Other suites leave active rows behind, so the absolute number belongs to
    // the table rather than to this test. What this test owns is the change.
    let disagreeing = figure(&body, "control_lines_out_of_step");
    assert!(
        disagreeing >= 1.0,
        "a line active in the database and absent from the engine is a \
         disagreement:\n{body}"
    );

    // The engine picks it up. Exactly one line stops disagreeing: a gauge that
    // counted lines, or active revisions, would not move at all.
    rig.engine_says(Some(json!({
        "status": "online",
        "ts": "2026-12-17T10:00:00Z",
        "version": "0.1.0",
        "revisions": [revision],
    })))
    .await;
    let (_, body) = rig.get("/metrics").await;
    assert_eq!(
        figure(&body, "control_lines_out_of_step"),
        disagreeing - 1.0,
        "the engine took up the active revision and the gauge did not \
         follow:\n{body}"
    );

    rig.db
        .execute(
            "DELETE FROM models WHERE revision LIKE $1",
            &[&format!("{SCOPE}-%")],
        )
        .await
        .expect("clean up");
}

/// Both are open, so both must be worth nothing to anyone who finds the port:
/// counts and a verdict, never a topic, a model revision, a gateway's
/// configuration or a value from the plant.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_open_endpoints_give_away_nothing_about_the_plant() {
    let cache = cache_with(&[(
        "desired",
        "gw1",
        json!({
            "gateway_id": "gw1",
            "revision": 4,
            "sources": [{"source_id": "plc1", "protocol": "opcua"}],
        }),
    )]);
    let (rig, _connection) = rig(cache).await;

    for uri in ["/healthz", "/metrics"] {
        let (status, body) = rig.get(uri).await;
        assert_eq!(status, StatusCode::OK, "{uri} answered {status}: {body}");
        for secret in ["gw1", "plc1", "demo/", "opcua", TOKEN] {
            assert!(
                !body.contains(secret),
                "{uri} published {secret:?}:\n{body}"
            );
        }
    }
}
