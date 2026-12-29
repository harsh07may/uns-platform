//! `POST /v1/gateways/{id}/discover`, through the real router.
//!
//! `#[ignore]`d because every path through the handler writes an audit row,
//! and the row is half of what the endpoint promises: a browse dials a
//! person's PLC, so "who asked this gateway to open a session, and what did
//! it answer" has to survive the request.
//!
//! No broker here. The request is published through `publish::Publisher`, so
//! the recorder keeps the exact topic and the exact bytes, and the answer is
//! handed back through the same `Pending` the event loop uses -- which is
//! what makes these tests exercise the wiring rather than the handler alone.
//!
//! ```text
//! cargo test -p control --test discover_http -- --ignored --test-threads=1
//! ```

use std::sync::Arc;
use std::time::Duration as StdDuration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use chrono::Duration;
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tokio_postgres::{Client, NoTls};
use tower::ServiceExt;

use control::cache::Cache;
use control::discover::Pending;
use control::health::Link;
use control::http::{router, AppState};
use control::metrics::{self, Figures, Id};
use control::publish::Recorder;
use modelling::schema;

const DATABASE_URL: &str = "postgres://uns:uns@localhost:5432/uns";
const TOKEN: &str = "discover-path-test-token";
const GATEWAY: &str = "gw_browse_1";

struct Rig {
    app: Router,
    db: Arc<Client>,
    figures: Arc<Figures>,
    pending: Arc<Pending>,
    recorder: Arc<Recorder>,
}

impl Rig {
    async fn post(&self, token: Option<&str>, body: &Value) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri(format!("/v1/gateways/{GATEWAY}/discover"))
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(t) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let req = req
            .body(Body::from(serde_json::to_vec(body).expect("json")))
            .expect("a request");
        let response = self.app.clone().oneshot(req).await.expect("the router");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("a body");
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, value)
    }

    /// The trail this suite's requests left, newest first.
    async fn trail(&self) -> Vec<(String, String)> {
        self.db
            .query(
                "SELECT outcome, detail FROM control_audit
                 WHERE action = 'discover' AND subject = $1
                 ORDER BY at DESC, id DESC",
                &[&GATEWAY],
            )
            .await
            .expect("read the trail")
            .iter()
            .map(|r| (r.get::<_, String>(0), r.get::<_, String>(1)))
            .collect()
    }
}

async fn rig() -> Rig {
    rig_with(Recorder::shared()).await
}

async fn connect() -> tokio_postgres::Client {
    let (db, connection) = tokio_postgres::connect(DATABASE_URL, NoTls)
        .await
        .unwrap_or_else(|e| panic!("connect to {DATABASE_URL} (run `make stack-up`): {e}"));
    tokio::spawn(async move {
        let _ = connection.await;
    });
    db
}

async fn rig_with(recorder: Arc<Recorder>) -> Rig {
    let db = connect().await;
    schema::ensure_schema(&db).await.expect("model schema");
    control::identity::store::ensure_schema(&db)
        .await
        .expect("identity schema");
    db.execute(
        "DELETE FROM control_audit WHERE action = 'discover' AND subject = $1",
        &[&GATEWAY],
    )
    .await
    .expect("clear this suite's trail");
    let db = Arc::new(db);
    let figures = Arc::new(Figures::new());
    let pending: Arc<Pending> = Default::default();
    let state = Arc::new(AppState {
        db: Arc::clone(&db),
        transactions: control::transactions::Transactions::on(connect().await),
        cache: Arc::new(RwLock::new(Cache::default())),
        token: TOKEN.to_string(),
        site: "plant-1".to_string(),
        horizon: Duration::seconds(30),
        publisher: Arc::clone(&recorder) as Arc<dyn control::publish::Publisher>,
        writable_roots: vec!["demo".to_string()],
        secure_cookies: false,
        throttle: Default::default(),
        figures: Arc::clone(&figures),
        link: Arc::new(Link::new()),
        pending: Arc::clone(&pending),
        sealer: None,
    });
    Rig {
        app: router(state),
        db,
        figures,
        pending,
        recorder,
    }
}

/// The same rig, with a publisher that refuses: the broker is down.
async fn rig_refusing(why: &str) -> Rig {
    rig_with(Recorder::refusing(why)).await
}

/// A browse of an OPC UA server's Objects folder: the body a console sends,
/// with neither the gateway id nor the correlation id, because those are the
/// service's to set.
fn browse_body() -> Value {
    json!({
        "source_id": "plc1",
        "protocol": "opcua",
        "opcua": {
            "endpoint": "opc.tcp://plc1.plant.example:4840",
            "security_policy": "Basic256Sha256",
            "security_mode": "SignAndEncrypt"
        }
    })
}

/// Waits for the handler to publish, then returns what it published.
///
/// The handler is awaiting its answer while this runs, so there is nothing to
/// poll but the recorder. Bounded, so a handler that never publishes fails the
/// test instead of hanging the suite.
async fn published_request(recorder: &Recorder) -> (String, Value) {
    for _ in 0..600 {
        if let Some((topic, payload)) = recorder.published().first() {
            let doc: Value = serde_json::from_slice(payload).expect("the request is json");
            return (topic.clone(), doc);
        }
        tokio::time::sleep(StdDuration::from_millis(10)).await;
    }
    panic!("the handler published nothing within six seconds");
}

#[tokio::test]
#[ignore = "needs Postgres"]
async fn a_browse_without_the_token_asks_nothing() {
    let rig = rig().await;
    let (status, _) = rig.post(None, &browse_body()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = rig.post(Some("not-the-token"), &browse_body()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // The point of the assertion: an unauthenticated caller must not be able
    // to make this service dial a plant's PLC, and must not be counted as
    // having asked.
    assert!(
        rig.recorder.published().is_empty(),
        "an unauthenticated browse reached the broker"
    );
    assert_eq!(metrics::get(&rig.figures, Id::DiscoveriesRequested), 0);
    assert!(rig.trail().await.is_empty(), "a refused auth left a row");
}

#[tokio::test]
#[ignore = "needs Postgres"]
async fn a_caller_cannot_address_the_browse_itself() {
    let rig = rig().await;
    let mut body = browse_body();
    body["correlation_id"] = json!("borrowed-id");
    let (status, doc) = rig.post(Some(TOKEN), &body).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let problems = doc["problems"].as_array().expect("problems").clone();
    assert!(
        problems
            .iter()
            .any(|p| p.as_str().unwrap_or_default().contains("correlation_id")),
        "nothing said why: {problems:?}"
    );
    assert!(
        rig.recorder.published().is_empty(),
        "a request this service refused was published anyway"
    );
    let trail = rig.trail().await;
    assert_eq!(trail.len(), 1, "the refusal was not recorded: {trail:?}");
    assert_eq!(trail[0].0, "refused");
}

#[tokio::test]
#[ignore = "needs Postgres"]
async fn an_answered_browse_comes_back_whole() {
    let rig = rig().await;
    let recorder = Arc::clone(&rig.recorder);
    let pending = Arc::clone(&rig.pending);

    let answering = tokio::spawn(async move {
        let (topic, request) = published_request(&recorder).await;
        assert_eq!(topic, format!("discover/{GATEWAY}/request"));
        let correlation = request["correlation_id"]
            .as_str()
            .expect("an id")
            .to_string();
        let answer = json!({
            "gateway_id": GATEWAY,
            "correlation_id": correlation,
            "source_id": "plc1",
            "protocol": "opcua",
            "status": "ok",
            "ts": "2026-12-18T09:15:00Z",
            "nodes": [
                {
                    "address": "ns=2;s=Press1.Temperature",
                    "name": "Temperature",
                    "has_children": false,
                    "readable": true,
                    "data_type": "Double"
                },
                {
                    "address": "ns=2;s=Press1",
                    "name": "Press1",
                    "has_children": true,
                    "readable": false
                }
            ]
        });
        let delivered = pending
            .deliver(
                &format!("discover/{GATEWAY}/response"),
                &serde_json::to_vec(&answer).expect("json"),
            )
            .await;
        assert!(delivered, "the answer found no waiting browse");
        answer
    });

    let (status, doc) = rig.post(Some(TOKEN), &browse_body()).await;
    let answer = answering.await.expect("the answering task");

    assert_eq!(status, StatusCode::OK, "{doc}");
    // Passed through whole, not re-assembled: a console that showed the
    // service's idea of the address space instead of the gateway's would
    // quietly lose any field this service does not know about.
    assert_eq!(doc, answer);
    assert_eq!(metrics::get(&rig.figures, Id::DiscoveriesRequested), 1);
    assert_eq!(metrics::get(&rig.figures, Id::DiscoveriesUnanswered), 0);
    let trail = rig.trail().await;
    assert_eq!(trail.len(), 1, "the browse was not recorded: {trail:?}");
    assert_eq!(trail[0].0, "accepted");
}

#[tokio::test]
#[ignore = "needs Postgres"]
async fn an_answer_the_contract_refuses_is_not_passed_on() {
    let rig = rig().await;
    let recorder = Arc::clone(&rig.recorder);
    let pending = Arc::clone(&rig.pending);

    tokio::spawn(async move {
        let (_, request) = published_request(&recorder).await;
        let correlation = request["correlation_id"]
            .as_str()
            .expect("an id")
            .to_string();
        // `ok` with neither nodes nor a reason. A console shown this would
        // display an empty address space and no explanation for it.
        let answer = json!({
            "gateway_id": GATEWAY,
            "correlation_id": correlation,
            "source_id": "plc1",
            "protocol": "opcua",
            "status": "ok",
            "ts": "2026-12-18T09:15:00Z"
        });
        pending
            .deliver(
                &format!("discover/{GATEWAY}/response"),
                &serde_json::to_vec(&answer).expect("json"),
            )
            .await
    });

    let (status, doc) = rig.post(Some(TOKEN), &browse_body()).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{doc}");
    assert!(
        doc["problems"].as_array().is_some_and(|p| !p.is_empty()),
        "nothing said what was wrong with it: {doc}"
    );
    let trail = rig.trail().await;
    assert_eq!(trail.len(), 1);
    assert_eq!(trail[0].0, "failed");
}

#[tokio::test]
#[ignore = "needs Postgres"]
async fn a_browse_that_was_never_published_says_so_at_once() {
    // A gateway whose answer would be delivered to the wrong browse is the
    // unit suite's concern (`a_gateway_may_not_answer_another_gateways_browse`);
    // what only this suite can show is the publish that failed. The handler
    // must not then sit for the full wait: nothing was asked, so there is
    // nothing to wait for.
    let rig = rig_refusing("the broker connection is down").await;
    let started = std::time::Instant::now();
    let (status, doc) = rig.post(Some(TOKEN), &browse_body()).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{doc}");
    assert!(
        doc["error"]
            .as_str()
            .unwrap_or_default()
            .contains("nothing was asked"),
        "the body did not say the request never left: {doc}"
    );
    assert!(
        started.elapsed() < StdDuration::from_secs(5),
        "a browse that was never published waited for an answer anyway"
    );
    assert_eq!(metrics::get(&rig.figures, Id::DiscoveriesRequested), 1);
    // Not counted as unanswered: nobody was asked, so "the gateway did not
    // answer" would be a lie about the gateway.
    assert_eq!(metrics::get(&rig.figures, Id::DiscoveriesUnanswered), 0);
    let trail = rig.trail().await;
    assert_eq!(trail.len(), 1, "the failure was not recorded: {trail:?}");
    assert_eq!(trail[0].0, "failed");
}
