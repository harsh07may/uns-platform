//! `/v1/destinations` and `/v1/routes`, through the real router and a real
//! Postgres.
//!
//! `cargo test -p control --test integrations_http -- --ignored`

mod support;

use std::sync::Arc;

use chrono::Duration;
use control::cache::Cache;
use control::http::{router, AppState};
use control::identity::role::Role;
use control::integrations::publish::publish_waiting;
use control::publish::{Publisher, Recorder};
use serde_json::{json, Value};
use support::{as_user, call, isolated, Isolated, BOOTSTRAP};

struct Rig {
    t: Isolated,
    app: axum::Router,
    state: Arc<AppState>,
    sent: Arc<Recorder>,
}

async fn rig() -> Rig {
    let t = isolated().await;
    let sent = Recorder::shared();
    let state = Arc::new(AppState {
        db: Arc::clone(&t.db),
        transactions: t.transactions(),
        cache: Arc::new(tokio::sync::RwLock::new(Cache::default())),
        token: BOOTSTRAP.to_string(),
        site: "plant-1".to_string(),
        horizon: Duration::seconds(30),
        publisher: Arc::clone(&sent) as Arc<dyn Publisher>,
        writable_roots: vec!["plant-1".to_string()],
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

impl Rig {
    async fn call(&self, method: &str, uri: &str, body: Value) -> (u16, Value) {
        let auth = format!("Bearer {BOOTSTRAP}");
        let body = (!body.is_null()).then(|| body.to_string());
        let r = call(
            &self.app,
            method,
            uri,
            Some(("authorization", &auth)),
            body.as_deref(),
        )
        .await;
        (
            r.status.into(),
            serde_json::from_str(&r.body).unwrap_or(Value::Null),
        )
    }

    async fn made(&self, uri: &str, body: Value) -> Value {
        let (status, v) = self.call("POST", uri, body).await;
        assert_eq!(status, 201, "{v}");
        v
    }

    /// The last document `egress` was sent, after sending what waits.
    async fn document(&self) -> Value {
        publish_waiting(&self.state).await.expect("publish");
        let sent = self.sent.published();
        let (topic, payload) = sent.last().expect("something sent");
        assert_eq!(topic, "config/egress/desired");
        serde_json::from_slice(payload).unwrap()
    }
}

fn database() -> Value {
    json!({"name": "Reports", "kind": "postgres", "password": "hunter2",
           "settings": {"host": "db", "database": "reports", "username": "uns"}})
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn what_is_saved_reaches_the_program_that_sends() {
    let rig = rig().await;
    let d = rig.made("/v1/destinations", database()).await;
    let route = json!({"name": "Hall 1", "destination_id": d["id"], "filter": "plant-1/hall-1/#"});
    let r = rig.made("/v1/routes", route.clone()).await;
    assert_eq!(r["status"]["state"], "not_running");

    let doc = rig.document().await;
    let key = format!("r{}", r["id"]);
    assert_eq!(doc["routes"][0]["key"], json!(key));
    assert_eq!(doc["destinations"][0]["postgres"]["host"], "db");
    let sealed = doc["destinations"][0]["postgres"]["password_sealed"].clone();
    assert!(sealed.as_str().unwrap().starts_with("v1."), "{sealed}");
    rig.document().await;
    assert_eq!(
        rig.sent.published().len(),
        1,
        "nothing changed, so nothing is sent"
    );

    // Another address, which needs the password again. The route is still the
    // same one to `egress`, so what waits goes to the new address.
    let uri = format!("/v1/destinations/{}", d["id"]);
    let settings = json!({"host": "db2", "database": "reports", "username": "uns"});
    let (status, v) = rig
        .call("PUT", &uri, json!({"version": 1, "settings": settings}))
        .await;
    assert_eq!(status, 422, "{v}");
    let test = json!({"kind": "postgres", "settings": settings, "id": d["id"]});
    let (status, v) = rig.call("POST", "/v1/destinations:test", test).await;
    assert_eq!(status, 422, "{v}");
    let change = json!({"version": 1, "settings": settings, "password": "hunter3"});
    assert_eq!(rig.call("PUT", &uri, change.clone()).await.0, 200);
    assert_eq!(
        rig.call("PUT", &uri, change).await.0,
        409,
        "a stale version"
    );
    let doc = rig.document().await;
    assert_eq!(
        (&doc["revision"], &doc["routes"][0]["key"]),
        (&json!(2), &json!(key))
    );
    assert_eq!(doc["destinations"][0]["postgres"]["host"], "db2");
    assert_ne!(
        doc["destinations"][0]["postgres"]["password_sealed"],
        sealed
    );

    for (field, wrong) in [
        ("filter", json!("plant-2/#")),
        ("destination_id", json!(999)),
    ] {
        let mut route = route.clone();
        route[field] = wrong;
        let (status, v) = rig.call("POST", "/v1/routes", route).await;
        assert_eq!(status, 422, "{v}");
    }

    let (status, v) = rig.call("DELETE", &uri, Value::Null).await;
    assert_eq!((status, &v["routes"]), (409, &json!(["Hall 1"])));
    assert_eq!(
        rig.call("DELETE", &format!("{uri}?confirm=true"), Value::Null)
            .await
            .0,
        204
    );
    assert_eq!(rig.document().await["routes"], json!([]));
    rig.t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn alarms_are_mailed() {
    let rig = rig().await;
    let mail = json!({"name": "Shift", "kind": "email", "password": "hunter2", "settings": {
        "host": "mail", "from": "uns@example.com", "to": ["ann@example.com"], "username": "uns"}});
    let d = rig.made("/v1/destinations", mail).await;
    let route = json!({"name": "To the shift", "destination_id": d["id"], "carries": "alarms",
                       "least_severity": "critical", "began_only": true});
    let r = rig.made("/v1/routes", route).await;
    let doc = rig.document().await;
    assert_eq!(
        doc["destinations"][0]["email"]["to"],
        json!(["ann@example.com"])
    );
    let sent = &doc["routes"][0];
    assert_eq!(
        (
            &sent["filter"],
            &sent["carries"],
            &sent["least_severity"],
            &sent["began_only"]
        ),
        (
            &json!("_alarm/notice"),
            &json!("alarms"),
            &json!("critical"),
            &json!(true)
        )
    );

    let uri = format!("/v1/routes/{}", r["id"]);
    let values = json!({"version": 1, "carries": "values", "filter": "plant-1/#"});
    assert_eq!(rig.call("PUT", &uri, values).await.0, 422);
    let off = json!({"version": 1, "enabled": false});
    let (status, v) = rig.call("PUT", &uri, off).await;
    assert_eq!(
        (status, &v["least_severity"]),
        (200, &json!("critical")),
        "{v}"
    );
    rig.t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_address_of_a_webhook_is_shown_to_who_may_change_it() {
    let rig = rig().await;
    let secret = "https://hooks.example.com/T0/s3cret?k=v";
    let settings = json!({"url": secret});
    rig.made(
        "/v1/destinations",
        json!({"name": "Hook", "kind": "webhook", "settings": settings}),
    )
    .await;
    let broker = json!({"broker": "mqtts://uns:s3cret@broker.example.com"});
    for refused in [
        json!({"name": "", "kind": "webhook", "settings": settings}),
        json!({"name": "B", "kind": "mqtt", "settings": broker}),
    ] {
        assert_eq!(rig.call("POST", "/v1/destinations", refused).await.0, 422);
    }

    for (role, whole) in [(Role::Editor, true), (Role::Viewer, false)] {
        let (_, cookie) = as_user(&rig.t, role).await;
        for uri in ["/v1/destinations", "/v1/destinations/1"] {
            let r = call(&rig.app, "GET", uri, Some(("cookie", &cookie)), None).await;
            assert_eq!(r.status, 200);
            assert!(r.body.contains("https://hooks.example.com"), "{}", r.body);
            assert_eq!(
                r.body.contains("s3cret"),
                whole,
                "{role:?} {uri}: {}",
                r.body
            );
        }
    }
    let trail: String = rig
        .t
        .db
        .query_one(
            "SELECT string_agg(control_audit::text, chr(10)) FROM control_audit",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(
        trail.contains("destination_create") && trail.contains("hooks.example.com"),
        "{trail}"
    );
    assert!(!trail.contains("s3cret"), "{trail}");
    rig.t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_program_that_sends_is_not_one_that_reads() {
    let rig = rig().await;
    {
        let mut cache = rig.state.cache.write().await;
        cache.apply(
            "config/egress/desired",
            br#"{"revision":1,"destinations":[],"routes":[]}"#,
        );
        cache.apply("config/edge/desired", br#"{"revision":1,"sources":[]}"#);
    }
    let (_, v) = rig.call("GET", "/v1/runtimes", Value::Null).await;
    assert_eq!(v["runtimes"].as_array().unwrap().len(), 1, "{v}");
    let (_, v) = rig.call("GET", "/v1/overview", Value::Null).await;
    assert!(!v.to_string().contains("egress"), "{v}");
    let device = json!({"name": "Press", "protocol": "modbus_tcp", "runtime": "egress",
                        "settings": {"host": "h", "port": 502}});
    assert_eq!(rig.call("POST", "/v1/connections", device).await.0, 422);
    rig.t.drop_schema().await;
}
