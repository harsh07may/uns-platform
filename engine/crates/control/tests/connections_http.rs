//! `/v1/connections`, through the real router and a real Postgres.
//!
//! `cargo test -p control --test connections_http -- --ignored`

mod support;

use std::sync::Arc;

use axum::Router;
use chrono::Duration;
use control::cache::Cache;
use control::connections::publish::{import, publish_waiting};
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
        transactions: t.transactions(),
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
        sealer: Some(control::seal::Sealer::parse(&"0f".repeat(32)).unwrap()),
    });
    Rig {
        app: router(Arc::clone(&state)),
        t,
        state,
        sent,
    }
}

async fn rig() -> Rig {
    let rig = rig_with(Cache::default(), None).await;
    import(&rig.state).await.unwrap();
    rig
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
    import(&rig.state).await.unwrap();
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
    import(&rig.state).await.unwrap();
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

const PASSWORD: &str = "hunter2-and-more";

fn locked(name: &str) -> Value {
    let mut c = press(name, speed());
    c["settings"]["username"] = json!("reader");
    c["password"] = json!(PASSWORD);
    c
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_password_goes_to_the_runtime_and_nowhere_else() {
    let rig = rig().await;
    let r = rig
        .call("POST", "/v1/connections", Some(locked("Press")))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let c = json_of(&r);
    assert_eq!(c["has_password"], true);
    let uri = format!("/v1/connections/{}", c["id"]);

    let doc = rig.publish().await.remove(0);
    let sealed = doc["sources"][0]["opcua"]["password_sealed"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(sealed.starts_with("v1.") && !sealed.contains(PASSWORD));

    // What the broker hands back is what this service shows of a runtime.
    let (topic, payload) = rig.sent.published().remove(0);
    rig.state.cache.write().await.apply(&topic, &payload);

    // Put in the wrong place, refused, and written down as refused.
    let mut misplaced = press("Oven", speed());
    misplaced["settings"]["password"] = json!(PASSWORD);
    let refused = rig.call("POST", "/v1/connections", Some(misplaced)).await;
    assert_eq!(refused.status, 422);

    let trail = rig
        .t
        .db
        .query(
            "SELECT document::text || coalesce(detail, '') FROM control_audit",
            &[],
        )
        .await
        .unwrap();
    let mut seen = vec![
        r.body,
        refused.body,
        trail.iter().map(|r| r.get::<_, String>(0)).collect(),
    ];
    for uri in [
        &uri,
        "/v1/connections",
        "/v1/runtimes",
        "/v1/overview",
        "/v1/audit",
    ] {
        let r = rig.call("GET", uri, None).await;
        assert_eq!(r.status, 200, "{uri}: {}", r.body);
        seen.push(r.body);
    }
    assert_eq!(trail.len(), 2);
    for text in seen {
        assert!(!text.contains(PASSWORD), "the password: {text}");
        assert!(!text.contains(&sealed), "its sealed form: {text}");
    }
    rig.t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_stored_password_is_kept_replaced_or_taken_away() {
    let rig = rig().await;
    let id = json_of(
        &rig.call("POST", "/v1/connections", Some(locked("Press")))
            .await,
    )["id"]
        .clone();
    let uri = format!("/v1/connections/{id}");
    let stored = || async {
        store::get(&rig.t.db, id.as_i64().unwrap())
            .await
            .unwrap()
            .unwrap()
            .sealed_password
    };
    let first = stored().await;

    let r = rig
        .call("PUT", &uri, Some(json!({"version": 1, "name": "Press 2"})))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(stored().await, first, "renaming it keeps the password");

    // Somebody who may edit it must not be able to have it sent to themselves.
    let mut mine = locked("x")["settings"].clone();
    mine["endpoint"] = json!("opc.tcp://mine:4840");
    let r = rig
        .call("PUT", &uri, Some(json!({"version": 2, "settings": mine})))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("type the password again"), "{}", r.body);
    let r = rig
        .call(
            "POST",
            "/v1/connections:test",
            Some(json!({"id": id, "protocol": "opcua", "settings": mine})),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(
        rig.sent.published().is_empty(),
        "nothing was asked of the runtime"
    );

    let r = rig
        .call(
            "PUT",
            &uri,
            Some(json!({"version": 2, "settings": mine, "password": "new"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_ne!(stored().await, first);

    let mut open = mine.clone();
    open.as_object_mut().unwrap().remove("username");
    let r = rig
        .call(
            "PUT",
            &uri,
            Some(json!({"version": 3, "settings": open, "password": ""})),
        )
        .await;
    assert_eq!(json_of(&r)["has_password"], false, "{}", r.body);
    assert_eq!(stored().await, None);
    rig.t.drop_schema().await;
}

/// Whoever had the sealed form could have a runtime open it for them, so it is
/// taken from nobody.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_sealed_password_is_not_accepted_from_outside() {
    let rig = rig().await;
    let settings = json!({"endpoint": "opc.tcp://mine:4840", "security_policy": "Basic256Sha256",
        "security_mode": "SignAndEncrypt", "username": "reader", "password_sealed": "v1.c2VhbGVk"});
    let ask = json!({"protocol": "opcua", "settings": settings});
    let mut save = ask.clone();
    save["name"] = json!("Mine");
    for (uri, body) in [
        ("/v1/connections:test", &ask),
        ("/v1/connections:browse", &ask),
        ("/v1/connections", &save),
    ] {
        let r = rig.call("POST", uri, Some(body.clone())).await;
        assert_eq!(r.status, 422, "{uri}: {}", r.body);
        assert!(r.body.contains("beside the settings"), "{uri}: {}", r.body);
    }
    assert!(rig.sent.published().is_empty());
    rig.t.drop_schema().await;
}

/// Stands in for the runtime: answers the first question put to it.
fn runtime_answers(
    rig: &Rig,
    status: &'static str,
    why: Option<&'static str>,
) -> tokio::task::JoinHandle<Value> {
    let (sent, pending) = (Arc::clone(&rig.sent), Arc::clone(&rig.state.pending));
    let before = sent.published().len();
    tokio::spawn(async move {
        loop {
            if let Some((topic, payload)) = sent.published().get(before) {
                let q: Value = serde_json::from_slice(payload).unwrap();
                if topic == "discover/egress/request" {
                    let a = json!({"gateway_id": "egress", "correlation_id": q["correlation_id"], "ok": true});
                    pending
                        .deliver("discover/egress/response", a.to_string().as_bytes())
                        .await;
                    return q;
                }
                assert_eq!(topic, "discover/edge/request");
                let mut a = json!({"gateway_id": "edge", "correlation_id": q["correlation_id"], "source_id": q["source_id"],
                    "protocol": q["protocol"], "status": status, "ts": "2026-12-24T09:00:00Z", "truncated": false, "nodes": []});
                if let Some(why) = why {
                    a["error"] = json!(why);
                }
                pending
                    .deliver("discover/edge/response", a.to_string().as_bytes())
                    .await;
                return q;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_connection_is_tested_before_it_is_saved() {
    let rig = rig().await;
    let ask = |mut c: Value| {
        for key in ["name", "signals"] {
            c.as_object_mut().unwrap().remove(key);
        }
        c
    };
    let runtime = runtime_answers(&rig, "ok", None);
    let r = rig
        .call("POST", "/v1/connections:test", Some(ask(locked("Press"))))
        .await;
    assert_eq!(
        (r.status.as_u16(), json_of(&r)),
        (200, json!({"ok": true, "reason": null})),
        "{}",
        r.body
    );
    let q = runtime.await.unwrap();
    assert_eq!(q["mode"], "connect");
    assert!(q["opcua"]["password_sealed"]
        .as_str()
        .unwrap()
        .starts_with("v1."));
    assert!(
        store::list(&rig.t.db).await.unwrap().is_empty(),
        "nothing was saved"
    );

    let runtime = runtime_answers(
        &rig,
        "failed",
        Some("source test: connect: connection refused"),
    );
    let r = rig
        .call("POST", "/v1/connections:test", Some(ask(locked("Press"))))
        .await;
    assert_eq!(
        json_of(&r),
        json!({"ok": false, "reason": "connect: connection refused"})
    );
    runtime.await.unwrap();

    // A stored connection is asked with the password it has.
    let id = json_of(
        &rig.call("POST", "/v1/connections", Some(locked("Press")))
            .await,
    )["id"]
        .clone();
    let runtime = runtime_answers(&rig, "ok", None);
    let mut again = ask(locked("Press"));
    again.as_object_mut().unwrap().remove("password");
    again["id"] = id.clone();
    again["path"] = json!("ns=2;s=Hall");
    let r = rig
        .call("POST", "/v1/connections:browse", Some(again))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let q = runtime.await.unwrap();
    assert_eq!(
        (&q["mode"], &q["path"]),
        (&json!("browse"), &json!("ns=2;s=Hall"))
    );
    let stored = store::get(&rig.t.db, id.as_i64().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        q["opcua"]["password_sealed"],
        stored.sealed_password.unwrap()
    );

    // A broker, whose topics are chosen in a later step.
    let runtime = runtime_answers(&rig, "ok", None);
    let r = rig
        .call(
            "POST",
            "/v1/connections:test",
            Some(json!({"protocol": "mqtt", "settings":
                {"broker": "mqtts://press:4840", "payload": "json_value", "type": "Double"}})),
        )
        .await;
    assert_eq!(json_of(&r)["ok"], true, "{}", r.body);
    assert!(runtime.await.unwrap()["mqtt"].get("topic_filter").is_none());

    // The trail says a device was asked, and nothing it was told.
    let trail = rig
        .t
        .db
        .query(
            "SELECT document::text FROM control_audit WHERE action = 'discover'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(trail.len(), 4);
    for row in trail {
        let text: String = row.get(0);
        assert!(
            text.contains("press:4840") && !text.contains("v1."),
            "{text}"
        );
    }
    rig.t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn what_an_install_already_reads_becomes_connections_once() {
    let mut cache = Cache::default();
    let doc = json!({"revision": 5, "gateway_id": "edge", "sources": [
        {"source_id": "rig_plc", "protocol": "opcua", "opcua": {"endpoint": "opc.tcp://rig:4840",
            "security_policy": "None", "security_mode": "None", "tags": ["ns=2;s=A", "ns=2;s=B"]}}]});
    cache.desired.insert("edge".into(), doc.clone());
    let rig = rig_with(cache, None).await;
    import(&rig.state).await.unwrap();

    let list = json_of(&rig.call("GET", "/v1/connections", None).await);
    let c = &list["connections"][0];
    assert_eq!(
        (&c["key"], &c["signal_count"], &c["created_by"]),
        (&json!("rig_plc"), &json!(2), &json!("import"))
    );
    let sent = rig.publish().await;
    assert_eq!((&sent[0]["revision"], sent.len()), (&json!(6), 1));
    assert_eq!(
        sent[0]["sources"][0]["opcua"]["tags"],
        json!(["ns=2;s=A", "ns=2;s=B"])
    );

    // Deleted, it stays deleted, though the broker still has the old document.
    let r = rig
        .call("DELETE", &format!("/v1/connections/{}", c["id"]), None)
        .await;
    assert_eq!(r.status, 204, "{}", r.body);
    import(&rig.state).await.unwrap();
    let list = json_of(&rig.call("GET", "/v1/connections", None).await);
    assert_eq!(list["connections"], json!([]));
    rig.create("Oven", speed()).await;
    let list = json_of(&rig.call("GET", "/v1/connections", None).await);
    assert_eq!(list["connections"].as_array().unwrap().len(), 1);
    rig.t.drop_schema().await;

    // An install with nothing to carry over has been looked at all the same.
    let rig = rig_with(Cache::default(), None).await;
    import(&rig.state).await.unwrap();
    rig.state
        .cache
        .write()
        .await
        .desired
        .insert("edge".into(), doc);
    import(&rig.state).await.unwrap();
    assert!(store::list(&rig.t.db).await.unwrap().is_empty());
    rig.t.drop_schema().await;
}

fn older(revision: i64) -> Value {
    json!({"revision": revision, "gateway_id": "edge", "sources": [
        {"source_id": "rig_plc", "protocol": "opcua", "opcua": {"endpoint": "opc.tcp://rig:4840",
            "security_policy": "None", "security_mode": "None", "tags": ["ns=2;s=A"]}}]})
}

fn sources(doc: &Value) -> Vec<&str> {
    let list = doc["sources"].as_array().unwrap();
    list.iter()
        .map(|s| s["source_id"].as_str().unwrap())
        .collect()
}

/// The first device added must not take the place of what a runtime was
/// already reading, whichever way that came to be there.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_first_device_does_not_replace_what_was_being_read() {
    // Just after an upgrade: nothing has been heard from the broker yet.
    let rig = rig_with(Cache::default(), None).await;
    let r = rig
        .call("POST", "/v1/connections", Some(press("Press", speed())))
        .await;
    assert_eq!(r.status, 503, "{}", r.body);
    assert!(r.body.contains("try again"), "{}", r.body);
    rig.state
        .cache
        .write()
        .await
        .desired
        .insert("edge".into(), older(5));
    import(&rig.state).await.unwrap();
    rig.create("Press", speed()).await;
    assert_eq!(sources(&rig.publish().await[0]), ["press", "rig_plc"]);
    rig.t.drop_schema().await;

    // A device that got in first is kept, and so is what is found after it.
    let rig = rig_with(Cache::default(), None).await;
    import(&rig.state).await.unwrap();
    rig.create("Press", speed()).await;
    let mut both = older(5);
    let mut same_key = both["sources"][0].clone();
    same_key["source_id"] = json!("press");
    both["sources"].as_array_mut().unwrap().push(same_key);
    rig.t
        .db
        .execute("DELETE FROM connections_import", &[])
        .await
        .unwrap();
    rig.state
        .cache
        .write()
        .await
        .desired
        .insert("edge".into(), both);
    rig.publish().await;
    import(&rig.state).await.unwrap();
    assert_eq!(sources(&rig.publish().await[1]), ["press", "rig_plc"]);
    rig.t.drop_schema().await;

    // Written by a script since then, for a runtime that has no devices.
    let rig = self::rig().await;
    rig.state
        .cache
        .write()
        .await
        .desired
        .insert("edge".into(), older(3));
    rig.create("Press", speed()).await;
    let sent = rig.publish().await;
    assert_eq!(sources(&sent[0]), ["press", "rig_plc"]);
    assert_eq!(sent[0]["revision"], 4);
    rig.t.drop_schema().await;
}

/// One client is one conversation with the database: whatever another request
/// sends between a BEGIN and a ROLLBACK is rolled back with it.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_refused_model_takes_nobody_elses_device_with_it() {
    let rig = rig().await;
    let model: Value = serde_json::from_str(include_str!(
        "../../../../schemas/examples/valid/model/minimal.json"
    ))
    .unwrap();
    let r = rig
        .call("POST", "/v1/lines/revisions", Some(model.clone()))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    for i in 0..40 {
        let name = format!("Press {i}");
        let (again, c) = tokio::join!(
            rig.call("POST", "/v1/lines/revisions", Some(model.clone())),
            rig.create(&name, speed()),
        );
        assert_eq!(again.status, 409, "{}", again.body);
        let stored = store::get(&rig.t.db, c["id"].as_i64().unwrap()).await;
        assert!(stored.unwrap().is_some(), "device {i} was lost");
    }
    rig.t.drop_schema().await;
}

/// A password that comes from the runtime's environment is a password too.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_password_from_the_environment_is_guarded_like_a_stored_one() {
    let rig = rig().await;
    let mut body = press("Press", speed());
    body["settings"]["username"] = json!("reader");
    body["settings"]["password_env"] = json!("PLC_PW");
    let r = rig.call("POST", "/v1/connections", Some(body)).await;
    let c = json_of(&r);
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(c["has_password"], true);
    let uri = format!("/v1/connections/{}", c["id"]);

    let mut elsewhere = c["settings"].clone();
    elsewhere["endpoint"] = json!("opc.tcp://mine:4840");
    let r = rig
        .call(
            "PUT",
            &uri,
            Some(json!({"version": 1, "settings": elsewhere})),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("type the password again"), "{}", r.body);
    let r = rig
        .call(
            "POST",
            "/v1/connections:test",
            Some(json!({"id": c["id"], "protocol": "opcua", "settings": elsewhere})),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    let mut another = c["settings"].clone();
    another["password_env"] = json!("OTHER_PW");
    let r = rig
        .call(
            "PUT",
            &uri,
            Some(json!({"version": 1, "settings": another})),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    // Typed, it takes the place of the other; taken away, both are gone.
    let r = rig
        .call(
            "PUT",
            &uri,
            Some(json!({"version": 1, "settings": elsewhere, "password": "new"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(json_of(&r)["settings"].get("password_env"), None);
    let mut open = c["settings"].clone();
    open.as_object_mut().unwrap().remove("username");
    let r = rig
        .call(
            "PUT",
            &uri,
            Some(json!({"version": 2, "settings": open, "password": ""})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(json_of(&r)["has_password"], false);
    rig.t.drop_schema().await;
}

/// Somebody copies these off the API page, so each has to work as it stands.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn every_example_in_the_description_is_accepted() {
    let rig = rig().await;
    let doc = json_of(&rig.call("GET", "/v1/openapi.json", None).await);
    // A rule is about a tag that a line that runs has, and only an alarm
    // there is can be acknowledged.
    rig.t
        .db
        .batch_execute(
            "INSERT INTO models (revision, root) VALUES ('oven@1', 'plant-1/hall-1/line-2');
             INSERT INTO model_attributes
               (model_revision, id, path, raw_topic, gateway, source, kind, transform) VALUES
               ('oven@1', 1, 'plant-1/hall-1/line-2/oven/state/temperature',
                'raw/edge/oven/t', 'edge', 'oven', 'real', '{\"kind\": \"none\"}');
             INSERT INTO alarms (key, about, subject, severity, message, began_at, late) VALUES
               ('a', 'service', 'historian', 'critical', 'gone', now(), false),
               ('b', 'service', 'edge', 'critical', 'gone', now(), false);",
        )
        .await
        .expect("a line");
    // Setting up comes first: it makes the person who signs in.
    let mut paths: Vec<_> = doc["paths"].as_object().unwrap().iter().collect();
    paths.sort_by_key(|(path, _)| *path != "/v1/setup");
    // The one thing here that is not in the test's own schema.
    let kept = control::storage::read(&rig.t.db).await.unwrap().keep_days;
    let mut tried = 0;
    for (path, methods) in paths {
        for (method, op) in methods.as_object().unwrap() {
            let example = &op["requestBody"]["content"]["application/json"]["example"];
            // Your own password, with a session; `identity_http` changes one.
            if example.is_null() || path == "/v1/users/{id}/password" {
                continue;
            }
            tried += 1;
            let asked = path.contains(":test") || path.contains(":browse");
            let answers = asked.then(|| runtime_answers(&rig, "ok", None));
            // The first person is the only administrator, and has to stay one.
            let id = if path.starts_with("/v1/users") {
                "2"
            } else {
                "1"
            };
            let uri = path.replace("{id}", id);
            let r = rig
                .call(&method.to_uppercase(), &uri, Some(example.clone()))
                .await;
            assert!(
                r.status.is_success(),
                "{method} {uri}: {} {}",
                r.status,
                r.body
            );
            if let Some(answers) = answers {
                answers.await.unwrap();
            }
            if path == "/v1/lines:validate" {
                assert_eq!(json_of(&r)["valid"], true, "{}", r.body);
            }
        }
    }
    assert_eq!(tried, 26);
    let back = serde_json::json!({ "keep_days": kept });
    rig.call("PUT", "/v1/storage?confirm=true", Some(back))
        .await;
    rig.t.drop_schema().await;
}
