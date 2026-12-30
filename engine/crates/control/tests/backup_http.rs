//! `/v1/backup`: an install into one file, and the file into an empty one.
//!
//! `cargo test -p control --test backup_http -- --ignored`

mod support;

use std::sync::Arc;

use chrono::Duration;
use control::backup::{LEFT_OUT, TABLES};
use control::cache::Cache;
use control::http::{router, AppState};
use control::publish::{Publisher, Recorder};
use control::seal::Sealer;
use serde_json::{json, Value};
use support::{call, isolated, Isolated, BOOTSTRAP};

const PASSPHRASE: &str = "a long passphrase";

struct Install {
    t: Isolated,
    app: axum::Router,
}

/// With the password key it made for itself, which no two installs share.
async fn install(key: &str) -> Install {
    let t = isolated().await;
    let sent = Recorder::shared();
    let state = Arc::new(AppState {
        db: Arc::clone(&t.db),
        transactions: t.transactions(),
        cache: Arc::new(tokio::sync::RwLock::new(Cache::default())),
        token: BOOTSTRAP.to_string(),
        site: "plant-1".to_string(),
        horizon: Duration::seconds(30),
        publisher: sent as Arc<dyn Publisher>,
        writable_roots: vec!["plant-1".to_string()],
        secure_cookies: false,
        throttle: Default::default(),
        figures: Arc::new(control::metrics::Figures::new()),
        link: Arc::new(control::health::Link::new()),
        pending: Default::default(),
        sealer: Some(Sealer::parse(&key.repeat(32)).unwrap()),
    });
    control::connections::publish::import(&state)
        .await
        .expect("nothing to import");
    Install {
        app: router(state),
        t,
    }
}

impl Install {
    async fn send(
        &self,
        method: &str,
        uri: &str,
        auth: Option<&str>,
        body: Value,
    ) -> (u16, String) {
        let header = auth.map(|a| ("authorization", a));
        let body = (!body.is_null()).then(|| body.to_string());
        let r = call(&self.app, method, uri, header, body.as_deref()).await;
        (r.status.into(), r.body)
    }

    /// As a script with the server's own token does it.
    async fn call(&self, method: &str, uri: &str, body: Value) -> (u16, Value) {
        let auth = format!("Bearer {BOOTSTRAP}");
        let (status, body) = self.send(method, uri, Some(&auth), body).await;
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }

    async fn made(&self, uri: &str, body: Value) -> Value {
        let (status, v) = self.call("POST", uri, body).await;
        assert!(status == 201 || status == 200, "{uri}: {status} {v}");
        v
    }

    /// As somebody at the first screen does it: not signed in.
    async fn restore(&self, passphrase: &str, backup: &Value) -> (u16, Value) {
        let body = json!({ "passphrase": passphrase, "backup": backup });
        let (status, body) = self.send("POST", "/v1/backup:restore", None, body).await;
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }

    async fn count(&self, table: &str) -> i64 {
        self.t
            .db
            .query_one(&format!("SELECT count(*) FROM {table}"), &[])
            .await
            .unwrap()
            .get(0)
    }
}

/// A new table cannot be forgotten: it is backed up, or it is said why not.
#[tokio::test]
#[ignore = "needs a database"]
async fn every_table_is_in_the_backup_or_left_out_for_a_reason() {
    let a = install("0f").await;
    let tables =
        a.t.db
            .query(
                "SELECT table_name::text FROM information_schema.tables WHERE table_schema = $1",
                &[&a.t.schema],
            )
            .await
            .unwrap();
    assert!(tables.len() > 15);
    for row in &tables {
        let table: String = row.get(0);
        let kept = TABLES.contains(&table.as_str());
        let left = LEFT_OUT.iter().any(|(t, _)| *t == table);
        assert!(
            kept != left,
            "{table} must be in exactly one of the two lists"
        );
    }
    a.t.drop_schema().await;
}

/// What a restore finds in an install that has been in use.
#[tokio::test]
#[ignore = "needs a database"]
async fn a_restore_of_an_install_that_was_in_use() {
    let (a, b) = (install("0f").await, install("a1").await);
    let admin =
        json!({"email": "first@example.com", "name": "First", "password": "the old password"});
    a.made("/v1/setup", admin).await;
    a.made(
        "/v1/connections",
        json!({"name": "Oven", "protocol": "opcua", "password": "hunter2",
               "settings": {"endpoint": "opc.tcp://oven:4840", "security_policy": "Basic256Sha256",
                            "security_mode": "SignAndEncrypt", "username": "uns"}}),
    )
    .await;
    // Sealed with a key this install no longer has, an alarm that is on, and
    // years of audit trail.
    let lost = Sealer::parse(&"77".repeat(32)).unwrap().seal("gone");
    a.t.db
        .execute("UPDATE connections SET sealed_password = $1", &[&lost])
        .await
        .unwrap();
    a.t.db
        .batch_execute(
            "INSERT INTO alarms (key, about, subject, severity, message, began_at, late)
               VALUES ('a', 'service', 'historian', 'critical', 'gone', now(), false);
             INSERT INTO control_audit (actor, action, subject, outcome)
               SELECT 'x', 'sign_in', 'x', 'accepted' FROM generate_series(1, 20050);",
        )
        .await
        .unwrap();
    let (status, file) = a
        .call("POST", "/v1/backup", json!({ "passphrase": PASSPHRASE }))
        .await;
    assert_eq!(status, 200, "{file}");

    // Something is here that a restore would delete.
    b.made(
        "/v1/code-tables",
        json!({"name": "Faults", "reads": "number", "entries": [{"code": 1, "text": "Stop"}]}),
    )
    .await;
    let (status, said) = b.restore(PASSPHRASE, &file).await;
    assert_eq!(status, 409, "{said}");
    b.t.db
        .batch_execute("DELETE FROM code_tables")
        .await
        .unwrap();

    let (status, said) = b.restore(PASSPHRASE, &file).await;
    assert_eq!(status, 200, "{said}");
    assert!(said["todo"].to_string().contains("Oven"), "{said}");
    let enabled: bool =
        b.t.db
            .query_one(
                "SELECT enabled FROM connections WHERE sealed_password IS NULL",
                &[],
            )
            .await
            .unwrap()
            .get(0);
    assert!(!enabled);
    let on: i64 =
        b.t.db
            .query_one("SELECT count(*) FROM alarms WHERE ended_at IS NULL", &[])
            .await
            .unwrap()
            .get(0);
    assert_eq!(on, 0, "nobody would ever end it");
    assert_eq!(b.count("alarms").await, 1);
    let audit = b.count("control_audit").await;
    assert!((20_000..20_020).contains(&audit), "{audit}");

    a.t.drop_schema().await;
    b.t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs a database"]
async fn an_install_is_set_up_again_from_its_backup() {
    let (a, b) = (install("0f").await, install("a1").await);
    let admin =
        json!({"email": "first@example.com", "name": "First", "password": "the old password"});
    a.made("/v1/setup", admin.clone()).await;
    a.made(
        "/v1/connections",
        json!({"name": "Oven", "protocol": "opcua", "password": "hunter2",
               "settings": {"endpoint": "opc.tcp://oven:4840", "security_policy": "Basic256Sha256",
                            "security_mode": "SignAndEncrypt", "username": "uns"},
               "signals": [{"address": "ns=2;s=Temp", "name": "Temp"}]}),
    )
    .await;
    let token = a
        .made("/v1/tokens", json!({"name": "reporting", "role": "viewer"}))
        .await;

    let (status, body) = a
        .call("POST", "/v1/backup", json!({"passphrase": "short"}))
        .await;
    assert_eq!(status, 422, "{body}");
    let (status, file) = a
        .call("POST", "/v1/backup", json!({ "passphrase": PASSPHRASE }))
        .await;
    assert_eq!(status, 200, "{file}");
    let text = file.to_string();
    for secret in ["hunter2", "first@example.com", "Oven"] {
        assert!(!text.contains(secret), "{secret} can be read in the file");
    }

    let (status, said) = b.restore("another passphrase", &file).await;
    assert_eq!(status, 422, "{said}");
    assert!(
        said["error"].as_str().unwrap().contains("passphrase"),
        "{said}"
    );
    let mut changed = file.clone();
    let data = changed["data"].as_str().unwrap();
    let other = if &data[40..41] == "A" { "B" } else { "A" };
    changed["data"] = json!(format!("{}{other}{}", &data[..40], &data[41..]));
    let (status, said) = b.restore(PASSPHRASE, &changed).await;
    assert_eq!(status, 422, "{said}");
    assert!(
        said["error"].as_str().unwrap().contains("damaged"),
        "{said}"
    );
    assert_eq!(b.count("users").await, 0, "nothing was written");

    // Two at once: one of them does it.
    let (one, two) = tokio::join!(b.restore(PASSPHRASE, &file), b.restore(PASSPHRASE, &file));
    let mut statuses = [one.0, two.0];
    statuses.sort();
    assert_eq!(statuses, [200, 409], "{} {}", one.1, two.1);
    assert_eq!(b.count("users").await, 1);
    assert_eq!(b.count("sessions").await, 0);

    // The old password and the old token work.
    let (status, body) = b
        .send(
            "POST",
            "/v1/session",
            None,
            json!({"email": "first@example.com", "password": "the old password"}),
        )
        .await;
    assert_eq!(status, 204, "{body}");
    let bearer = format!("Bearer {}", token["token"].as_str().unwrap());
    let (status, body) = b
        .send("GET", "/v1/connections", Some(&bearer), Value::Null)
        .await;
    assert_eq!(status, 200, "{body}");

    // The device's password is under this install's key now, and its runtime
    // is owed a document.
    let sealed: String =
        b.t.db
            .query_one("SELECT sealed_password FROM connections", &[])
            .await
            .unwrap()
            .get(0);
    let key = |k: &str| Sealer::parse(&k.repeat(32)).unwrap();
    assert_eq!(key("a1").open(&sealed).as_deref(), Some("hunter2"));
    assert_eq!(key("0f").open(&sealed), None);
    let owed: bool =
        b.t.db
            .query_one("SELECT wanted > published FROM runtimes", &[])
            .await
            .unwrap()
            .get(0);
    assert!(owed);
    // What is added next does not take an id that is in use.
    b.made(
        "/v1/connections",
        json!({"name": "Press", "protocol": "modbus_tcp",
               "settings": {"host": "press", "port": 502, "unit_id": 1}}),
    )
    .await;

    a.t.drop_schema().await;
    b.t.drop_schema().await;
}
