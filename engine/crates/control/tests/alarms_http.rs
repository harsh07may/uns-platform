//! `/v1/alarms`, `/v1/alarm-rules` and `/v1/code-tables`, through the real
//! router and a real Postgres.
//!
//! `cargo test -p control --test alarms_http -- --ignored`

mod support;

use alarms::rule::Severity;
use alarms::watch::{About, Alarm, Change, Key};
use chrono::{DateTime, Duration, Utc};
use control::cache::Cache;
use control::identity::role::Role;
use serde_json::{json, Value};
use support::{app_with, as_user, call, isolated, second_connection, Isolated};

const TAG: &str = "plant-1/hall/oven/state/temperature";

async fn ask(app: &axum::Router, who: &str, method: &str, uri: &str, body: Value) -> (u16, Value) {
    let body = (!body.is_null()).then(|| body.to_string());
    let r = call(app, method, uri, Some(("cookie", who)), body.as_deref()).await;
    let v = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    (r.status.into(), v)
}

/// Alarms as the service would have stored them: `(rule, began, ended)` in
/// minutes ago, all announced but the late ones.
async fn happened(t: &Isolated, all: &[(i64, i64, Option<i64>, bool)]) {
    let mut db = second_connection(t).await;
    let ago = |m: i64| Utc::now() - Duration::minutes(m);
    let mut changes = Vec::new();
    for &(rule, began, ended, late) in all {
        let key = Key::Rule { rule, code: 0 };
        let alarm = Alarm {
            rule: Some(rule),
            about: About::Tag,
            subject: TAG.into(),
            device: None,
            severity: Severity::Critical,
            message: format!("alarm {rule}"),
            value: Some(json!(90)),
            unit: None,
            began_at: ago(began),
            late,
        };
        changes.push(Change::Began(key.clone(), alarm));
        if !late {
            changes.push(Change::Announce(key.clone()));
        }
        if let Some(ended) = ended {
            changes.push(Change::Ended {
                key,
                at: ago(ended),
                why: None,
            });
        }
    }
    alarms::store::apply(&mut db, &changes).await.unwrap();
}

fn messages(v: &Value) -> Vec<&str> {
    let all = v["alarms"].as_array().expect("alarms");
    all.iter().map(|a| a["message"].as_str().unwrap()).collect()
}

/// A line that runs, with one tag that is a number and one that is on or off.
async fn a_line(t: &Isolated) {
    t.db.batch_execute(&format!(
        "INSERT INTO models (revision, root) VALUES ('oven@1', 'plant-1/hall');
         INSERT INTO model_attributes
           (model_revision, id, path, raw_topic, gateway, source, kind, transform, unit) VALUES
           ('oven@1', 1, '{TAG}', 'raw/edge/oven/t', 'edge', 'oven', 'real', '{{\"kind\": \"none\"}}', NULL),
           ('oven@1', 2, 'plant-1/hall/oven/state/door', 'raw/edge/oven/d', 'edge', 'oven', 'boolean', '{{\"kind\": \"none\"}}', NULL);"
    ))
    .await
    .expect("a line");
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn who_saw_an_alarm_first_stays_and_a_viewer_only_looks() {
    let t = isolated().await;
    let app = app_with(&t, Cache::default());
    let (viewer, editor, admin) = (
        as_user(&t, Role::Viewer).await.1,
        as_user(&t, Role::Editor).await.1,
        as_user(&t, Role::Admin).await.1,
    );
    // On; over; on, long; over before anybody could be told.
    happened(
        &t,
        &[
            (1, 5, None, false),
            (2, 9, Some(8), false),
            (3, 60, None, false),
            (4, 30, Some(20), true),
        ],
    )
    .await;

    let (_, open) = ask(&app, &viewer, "GET", "/v1/alarms?open=true", Value::Null).await;
    assert_eq!(messages(&open), ["alarm 1", "alarm 2", "alarm 3"]);
    let id = open["alarms"][1]["id"].as_i64().unwrap();
    let one = format!("/v1/alarms/{id}/acknowledge");
    assert_eq!(ask(&app, &viewer, "POST", &one, json!({})).await.0, 403);

    let (status, seen) = ask(&app, &editor, "POST", &one, json!({"comment": " belt "})).await;
    assert_eq!((status, &seen["comment"]), (200, &json!("belt")));
    let (status, again) = ask(&app, &admin, "POST", &one, json!({"comment": "me too"})).await;
    assert_eq!((status, &again), (200, &seen), "the first one stays");
    let (_, open) = ask(&app, &viewer, "GET", "/v1/alarms?open=true", Value::Null).await;
    assert_eq!(messages(&open), ["alarm 1", "alarm 3"], "seen and over");

    let ids: Vec<_> = open["alarms"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| &a["id"])
        .collect();
    let many = json!({ "ids": ids });
    let (_, done) = ask(&app, &editor, "POST", "/v1/alarms:acknowledge", many).await;
    assert_eq!(done, json!({"acknowledged": 2}));
    let (_, open) = ask(&app, &viewer, "GET", "/v1/alarms?open=true", Value::Null).await;
    assert_eq!(open["total"], 2, "seen and still on");

    let trail = t
        .db
        .query("SELECT subject, detail FROM control_audit WHERE action = 'alarm_acknowledge' ORDER BY id", &[])
        .await
        .unwrap();
    let trail: Vec<(String, String)> = trail.iter().map(|r| (r.get(0), r.get(1))).collect();
    let row = |s: &str, d: &str| (s.to_string(), d.to_string());
    assert_eq!(
        trail,
        [row("alarm 2", "belt"), row("2 alarms", "acknowledged")]
    );

    // What was on at some time in those minutes, whenever it began.
    let ago = |m: i64| {
        let at: DateTime<Utc> = Utc::now() - Duration::minutes(m);
        at.format("%Y-%m-%dT%H:%M:%SZ").to_string()
    };
    let uri = format!("/v1/alarms?from={}&to={}", ago(25), ago(15));
    let (_, history) = ask(&app, &viewer, "GET", &uri, Value::Null).await;
    assert_eq!(messages(&history), ["alarm 4", "alarm 3"]);
    let before = history["alarms"][0]["id"].as_i64().unwrap();
    let uri = format!("/v1/alarms?about=machines&before={before}");
    let (_, older) = ask(&app, &viewer, "GET", &uri, Value::Null).await;
    assert_eq!(messages(&older), ["alarm 3"]);
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn an_empty_list_says_whether_anybody_is_watching() {
    let health = |age: i64, status: &str| {
        let at = (Utc::now() - Duration::seconds(age)).to_rfc3339();
        let mut cache = Cache::default();
        let body = json!({"status": status, "ts": at, "version": "t"}).to_string();
        cache.apply("_meta/alarms/health", body.as_bytes());
        cache
    };
    for (cache, ok) in [
        (health(5, "online"), true),
        (health(60, "online"), false),
        (health(5, "offline"), false),
        (Cache::default(), false),
    ] {
        let t = isolated().await;
        let viewer = as_user(&t, Role::Viewer).await.1;
        let app = app_with(&t, cache);
        let (_, v) = ask(&app, &viewer, "GET", "/v1/alarms?open=true", Value::Null).await;
        assert_eq!(
            (v["watching"]["ok"] == true, &v["total"]),
            (ok, &json!(0)),
            "{v}"
        );
        t.drop_schema().await;
    }
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn rules_and_codes_are_made_changed_and_deleted() {
    let t = isolated().await;
    a_line(&t).await;
    let app = app_with(&t, Cache::default());
    let editor = as_user(&t, Role::Editor).await.1;
    let ask =
        async |method: &str, uri: &str, body: Value| ask(&app, &editor, method, uri, body).await;

    let rule = json!({"kind": "above", "tag": TAG, "limit_value": 80, "severity": "critical"});
    let (status, made) = ask("POST", "/v1/alarm-rules", rule.clone()).await;
    assert_eq!((status, &made["tag_exists"]), (201, &json!(true)), "{made}");
    let uri = format!("/v1/alarm-rules/{}", made["id"]);
    let (status, changed) = ask("PUT", &uri, json!({"version": 1, "deadband": 2.5})).await;
    assert_eq!(
        (status, &changed["limit_value"]),
        (200, &json!(80)),
        "{changed}"
    );
    let (status, _) = ask("PUT", &uri, json!({"version": 1, "deadband": 3})).await;
    assert_eq!(status, 409, "somebody else changed it");
    let (status, _) = ask("PUT", &uri, json!({"version": 2, "id": 7})).await;
    assert_eq!(status, 400);

    // The service reads what was stored.
    let read = alarms::store::settings(&t.db).await.unwrap();
    assert_eq!((read.rules.len(), read.rules[0].deadband), (1, 2.5));

    let mut wrong = rule.clone();
    wrong["tag"] = json!("plant-1/hall/oven/state/door");
    let (status, refused) = ask("POST", "/v1/alarm-rules", wrong).await;
    assert_eq!(status, 422, "a limit for what is on or off: {refused}");

    let table = json!({"name": "Oven", "reads": "number", "entries": [
        {"code": 417, "text": "Belt torn"}, {"code": 12, "text": "Door open", "severity": "none"}]});
    let (status, table) = ask("POST", "/v1/code-tables", table).await;
    assert_eq!(status, 201, "{table}");
    let table_uri = format!("/v1/code-tables/{}", table["id"]);
    t.db.execute(
        "UPDATE model_attributes SET kind = 'integer' WHERE id = 1",
        &[],
    )
    .await
    .unwrap();
    let uses = json!({"version": 2, "kind": "codes", "code_table_id": table["id"]});
    let (status, uses) = ask("PUT", &uri, uses).await;
    assert_eq!(
        (status, &uses["limit_value"]),
        (200, &Value::Null),
        "{uses}"
    );
    let (status, refused) = ask("DELETE", &table_uri, Value::Null).await;
    assert_eq!(
        (status, &refused["rules"]),
        (409, &json!(["oven temperature"]))
    );
    assert_eq!(ask("DELETE", &uri, Value::Null).await.0, 204);
    assert_eq!(ask("DELETE", &table_uri, Value::Null).await.0, 204);
    assert_eq!(ask("DELETE", &table_uri, Value::Null).await.0, 404);

    // A device's rule goes with the device.
    let device: i64 = t
        .db
        .query_one(
            "INSERT INTO connections (runtime, key, name, protocol, settings, created_by, updated_by)
             VALUES ('edge', 'press', 'Press', 'modbus_tcp', '{\"host\": \"press\"}', 'a', 'a') RETURNING id",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let quiet =
        json!({"kind": "no_data", "connection_id": device, "delay_s": 300, "severity": "warning"});
    let (status, made) = ask("POST", "/v1/alarm-rules", quiet.clone()).await;
    assert_eq!((status, &made["device"]), (201, &json!("Press")), "{made}");
    assert_eq!(
        ask("POST", "/v1/alarm-rules", quiet).await.0,
        422,
        "one is enough"
    );
    let uri = format!("/v1/connections/{device}");
    assert_eq!(ask("DELETE", &uri, Value::Null).await.0, 204);
    let (_, rules) = ask("GET", "/v1/alarm-rules", Value::Null).await;
    assert_eq!(rules, json!({"rules": []}));
    t.drop_schema().await;
}
