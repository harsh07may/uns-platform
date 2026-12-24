//! `/v1/connections`, through the real router and a real Postgres.
//!
//! `cargo test -p control --test connections_http -- --ignored`

mod support;

use std::sync::Arc;

use axum::Router;
use chrono::Duration;
use control::cache::Cache;
use control::connections::publish::publish_waiting;
use control::connections::store;
use control::http::{router, AppState};
use control::identity::role::Role;
use control::publish::{Publisher, Recorder};
use serde_json::{json, Value};
use support::{as_user, call, isolated, Isolated, Reply, BOOTSTRAP};

struct Rig {
    t: Isolated,
    app: Router,
    state: Arc<AppState>,
    sent: Arc<Recorder>,
}

async fn rig_with(cache: Cache, publisher: Option<Arc<dyn Publisher>>) -> Rig {
    let t = isolated().await;
    let sent = Recorder::shared();
    let state = Arc::new(AppState {
        db: Arc::clone(&t.db),
        cache: Arc::new(tokio::sync::RwLock::new(cache)),
        token: BOOTSTRAP.to_string(),
        site: "plant-1".to_string(),
        horizon: Duration::seconds(30),
        publisher: publisher.unwrap_or_else(|| Arc::clone(&sent) as Arc<dyn Publisher>),
        writable_roots: vec!["demo".to_string()],
        secure_cookies: false,
        throttle: Default::default(),
        figures: Arc::new(control::metrics::Figures::new()),
        link: Arc::new(control::health::Link::new()),
        pending: Default::default(),
    });
    Rig {
        app: router(Arc::clone(&state)),
        t,
        state,
        sent,
    }
}

async fn rig() -> Rig {
    rig_with(Cache::default(), None).await
}

fn json_of(r: &Reply) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body))
}

impl Rig {
    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let auth = format!("Bearer {BOOTSTRAP}");
        let body = body.map(|b| b.to_string());
        call(
            &self.app,
            method,
            uri,
            Some(("authorization", &auth)),
            body.as_deref(),
        )
        .await
    }

    async fn create(&self, name: &str, signals: Value) -> Value {
        let r = self
            .call("POST", "/v1/connections", Some(press(name, signals)))
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        json_of(&r)
    }

    async fn publish(&self) -> Vec<Value> {
        publish_waiting(&self.state).await.expect("publish");
        self.sent
            .published()
            .iter()
            .map(|(_, p)| serde_json::from_slice(p).unwrap())
            .collect()
    }
}

fn press(name: &str, signals: Value) -> Value {
    json!({"name": name, "protocol": "opcua", "signals": signals, "settings": {
        "endpoint": "opc.tcp://press:4840", "security_policy": "Basic256Sha256", "security_mode": "SignAndEncrypt"}})
}

fn speed() -> Value {
    json!([{"address": "ns=2;s=Speed", "name": "Speed", "unit": "rpm"}])
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_saved_connection_reaches_its_runtime() {
    let rig = rig().await;
    let c = rig.create("Press 1", speed()).await;
    assert_eq!(
        (&c["key"], &c["runtime"], &c["version"]),
        (&json!("press_1"), &json!("edge"), &json!(1))
    );
    assert_eq!(c["signals"][0]["unit"], "rpm");
    assert_eq!(c["created_by"], "token:bootstrap");

    let docs = rig.publish().await;
    assert_eq!(rig.sent.published()[0].0, "config/edge/desired");
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["revision"], 1);
    assert_eq!(
        docs[0]["sources"][0]["opcua"]["tags"],
        json!(["ns=2;s=Speed"])
    );

    // Nothing changed, so nothing is sent: a runtime is not to be bothered.
    assert_eq!(rig.publish().await.len(), 1);

    let uri = format!("/v1/connections/{}", c["id"]);
    let more = json!([
        {"address": "ns=2;s=Speed", "name": "Speed"},
        {"address": "ns=2;s=Load", "name": "Load"}
    ]);
    let r = rig
        .call("PUT", &uri, Some(json!({"version": 1, "signals": more})))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let docs = rig.publish().await;
    assert_eq!(docs.len(), 2, "an edit has to reach the runtime too");
    assert_eq!(
        docs[1]["sources"][0]["opcua"]["tags"],
        json!(["ns=2;s=Speed", "ns=2;s=Load"])
    );

    let list = json_of(&rig.call("GET", "/v1/connections", None).await);
    assert_eq!(list["connections"][0]["signal_count"], 2);
    assert_eq!(list["connections"][0]["status"]["state"], "runtime_offline");
    rig.t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn two_connections_of_one_name_have_keys_of_their_own() {
    let rig = rig().await;
    assert_eq!(rig.create("Press", speed()).await["key"], "press");
    assert_eq!(rig.create("Press", speed()).await["key"], "press_2");
    // Renaming changes what people read and not what lines refer to.
    let id =
        json_of(&rig.call("GET", "/v1/connections", None).await)["connections"][0]["id"].clone();
    let r = rig
        .call(
            "PUT",
            &format!("/v1/connections/{id}"),
            Some(json!({"version": 1, "name": "Oven"})),
        )
        .await;
    let c = json_of(&r);
    assert_eq!(
        (&c["name"], &c["key"], &c["version"]),
        (&json!("Oven"), &json!("press"), &json!(2))
    );
    rig.t.drop_schema().await;
}

/// Two people have the same connection open. The second to save is told, and
/// does not silently undo the first.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_change_to_an_old_version_is_refused() {
    let rig = rig().await;
    let id = rig.create("Press", speed()).await["id"].clone();
    let uri = format!("/v1/connections/{id}");
    let first = rig
        .call("PUT", &uri, Some(json!({"version": 1, "enabled": false})))
        .await;
    assert_eq!(first.status, 200, "{}", first.body);
    let second = rig
        .call("PUT", &uri, Some(json!({"version": 1, "name": "Mine"})))
        .await;
    assert_eq!(second.status, 409);
    assert!(second.body.contains("somebody changed"), "{}", second.body);
    let c = json_of(&rig.call("GET", &uri, None).await);
    assert_eq!(
        (&c["name"], &c["enabled"]),
        (&json!("Press"), &json!(false))
    );

    // The same, decided by the database when both got past the first look.
    let mut stale = store::get(&rig.t.db, id.as_i64().unwrap())
        .await
        .unwrap()
        .unwrap();
    stale.version = 1;
    assert!(store::update(&rig.t.db, &stale, "t")
        .await
        .unwrap()
        .is_none());
    assert!(!store::delete(&rig.t.db, stale.id, 1).await.unwrap());
    rig.t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_change_the_broker_did_not_take_is_sent_later() {
    let rig = rig_with(
        Cache::default(),
        Some(Recorder::refusing("the broker is away")),
    )
    .await;
    rig.create("Press", speed()).await;
    let e = publish_waiting(&rig.state).await.unwrap_err();
    assert!(e.contains("away"), "{e}");
    let waiting = store::unpublished(&rig.t.db).await.unwrap();
    assert_eq!(waiting.len(), 1, "still to be sent");

    // A change made while an earlier one was being sent is not lost either.
    let (runtime, _) = &waiting[0];
    rig.create("Oven", speed()).await;
    store::published(&rig.t.db, "edge", runtime.wanted, 1)
        .await
        .unwrap();
    let waiting = store::unpublished(&rig.t.db).await.unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].1.len(), 2);
    rig.t.drop_schema().await;
}

/// A runtime ignores a revision at or below its own, without a word.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_revision_is_above_whatever_the_runtime_has() {
    let mut cache = Cache::default();
    cache.desired.insert(
        "edge".into(),
        json!({"revision": 11, "gateway_id": "edge", "sources": []}),
    );
    cache
        .health
        .insert("edge".into(), json!({"config_revision": 41}));
    let rig = rig_with(cache, None).await;
    rig.create("Press", speed()).await;
    assert_eq!(rig.publish().await[0]["revision"], 42);

    // The broker lost everything, and this service remembers.
    *rig.state.cache.write().await = Cache::default();
    rig.create("Oven", speed()).await;
    assert_eq!(rig.publish().await[1]["revision"], 43);
    rig.t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn deleting_the_last_connection_leaves_the_runtime_nothing_to_read() {
    let rig = rig().await;
    let id = rig.create("Press", speed()).await["id"].clone();
    rig.publish().await;
    let r = rig
        .call("DELETE", &format!("/v1/connections/{id}"), None)
        .await;
    assert_eq!(r.status, 204, "{}", r.body);
    assert_eq!(rig.publish().await[1]["sources"], json!([]));
    assert_eq!(
        rig.call("GET", &format!("/v1/connections/{id}"), None)
            .await
            .status,
        404
    );
    rig.t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_line_that_uses_a_connection_is_named_before_it_loses_it() {
    let rig = rig().await;
    let c = rig
        .create(
            "Press",
            json!([
        {"address": "ns=2;s=Speed", "name": "Speed"}, {"address": "ns=2;s=Load", "name": "Load"}]),
        )
        .await;
    let uri = format!("/v1/connections/{}", c["id"]);
    let line: modelling::model::Model = serde_json::from_value(json!({
        "revision": "line1-a", "root": "demo/hall/line1", "attributes": [{
            "id": 1, "path": "demo/hall/line1/press/state/speed", "raw_topic": "raw/edge/press/ns=2;s=Speed",
            "gateway": "edge", "source": "press", "kind": "real"}, {
            // Already lost before anybody touches the connection, so it is
            // no reason to ask about every later change.
            "id": 2, "path": "demo/hall/line1/press/state/ghost", "raw_topic": "raw/edge/press/ns=2;s=Ghost",
            "gateway": "edge", "source": "press", "kind": "real"}]}))
    .unwrap();
    modelling::schema::store_draft(&rig.t.db, &line, None)
        .await
        .unwrap();
    modelling::schema::activate(&rig.t.db, "line1-a", None)
        .await
        .unwrap();

    // Dropping the signal nobody uses needs no question.
    let r = rig
        .call("PUT", &uri, Some(json!({"version": 1, "signals": speed()})))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    for (method, body) in [
        ("DELETE", None),
        ("PUT", Some(json!({"version": 2, "signals": []}))),
        ("PUT", Some(json!({"version": 2, "enabled": false}))),
    ] {
        let r = rig.call(method, &uri, body.clone()).await;
        assert_eq!(r.status, 409, "{method} {body:?}: {}", r.body);
        assert_eq!(json_of(&r)["loses"][0]["root"], "demo/hall/line1");
    }
    assert_eq!(
        json_of(&rig.call("GET", &uri, None).await)["version"],
        2,
        "asking changed nothing"
    );
    let r = rig
        .call("DELETE", &format!("{uri}?confirm=true"), None)
        .await;
    assert_eq!(r.status, 204, "{}", r.body);
    rig.t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_viewer_reads_and_an_editor_writes_and_the_trail_says_who() {
    let rig = rig().await;
    let (_, viewer) = as_user(&rig.t, Role::Viewer).await;
    let (editor, cookie) = as_user(&rig.t, Role::Editor).await;
    let new = press("Press", speed()).to_string();
    let viewer = Some(("cookie", viewer.as_str()));
    assert_eq!(
        call(&rig.app, "GET", "/v1/connections", viewer, None)
            .await
            .status,
        200
    );
    assert_eq!(
        call(&rig.app, "POST", "/v1/connections", viewer, Some(&new))
            .await
            .status,
        403
    );
    assert_eq!(
        call(&rig.app, "GET", "/v1/connections", None, None)
            .await
            .status,
        401
    );
    assert_eq!(
        call(&rig.app, "DELETE", "/v1/connections/1", viewer, None)
            .await
            .status,
        403
    );
    assert_eq!(
        call(
            &rig.app,
            "PUT",
            "/v1/connections/1",
            viewer,
            Some("{\"version\":1}")
        )
        .await
        .status,
        403
    );

    let r = call(
        &rig.app,
        "POST",
        "/v1/connections",
        Some(("cookie", &cookie)),
        Some(&new),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let bad = json!({"name": "Bad", "protocol": "opcua", "settings": {}}).to_string();
    let r = call(
        &rig.app,
        "POST",
        "/v1/connections",
        Some(("cookie", &cookie)),
        Some(&bad),
    )
    .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(json_of(&r)["problems"]
        .as_array()
        .is_some_and(|p| !p.is_empty()));

    let trail = rig
        .t
        .db
        .query(
            "SELECT actor, action, subject, outcome FROM control_audit ORDER BY id",
            &[],
        )
        .await
        .unwrap();
    let trail: Vec<[String; 4]> = trail
        .iter()
        .map(|r| [r.get(0), r.get(1), r.get(2), r.get(3)])
        .collect();
    let who = format!("user:{}:{}", editor.id, editor.email);
    assert_eq!(
        trail,
        [
            [who.as_str(), "connection_create", "Press", "accepted"],
            [who.as_str(), "connection_create", "Bad", "refused"],
        ]
    );
    rig.t.drop_schema().await;
}

/// Two authors of one document would overwrite each other.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_runtime_with_connections_takes_no_document_by_hand() {
    let rig = rig().await;
    rig.create("Press", speed()).await;
    let doc = json!({"revision": 9, "gateway_id": "edge", "sources": []});
    let r = rig.call("PUT", "/v1/gateways/edge/config", Some(doc)).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.contains("connections"), "{}", r.body);
    let doc = json!({"revision": 9, "gateway_id": "other", "sources": []});
    let r = rig
        .call("PUT", "/v1/gateways/other/config", Some(doc))
        .await;
    assert_eq!(r.status, 202, "{}", r.body);
    rig.t.drop_schema().await;
}
