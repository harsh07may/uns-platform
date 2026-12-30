//! `/v1/bundle`: a setup taken out of one install and brought into another.
//!
//! `cargo test -p control --test bundle_http -- --ignored`

mod support;

use std::sync::Arc;

use chrono::Duration;
use control::cache::Cache;
use control::http::{router, AppState};
use control::publish::{Publisher, Recorder};
use serde_json::{json, Value};
use support::{call, isolated, Isolated, BOOTSTRAP};

struct Install {
    t: Isolated,
    app: axum::Router,
}

async fn install(site: &str) -> Install {
    let t = isolated().await;
    let sent = Recorder::shared();
    let state = Arc::new(AppState {
        db: Arc::clone(&t.db),
        transactions: t.transactions(),
        cache: Arc::new(tokio::sync::RwLock::new(Cache::default())),
        token: BOOTSTRAP.to_string(),
        site: site.to_string(),
        horizon: Duration::seconds(30),
        publisher: sent as Arc<dyn Publisher>,
        writable_roots: vec![site.to_string()],
        secure_cookies: false,
        throttle: Default::default(),
        figures: Arc::new(control::metrics::Figures::new()),
        link: Arc::new(control::health::Link::new()),
        pending: Default::default(),
        sealer: Some(control::seal::Sealer::parse(&"0f".repeat(32)).unwrap()),
    });
    // A new install has nothing that was configured by hand to take over.
    control::connections::publish::import(&state)
        .await
        .expect("nothing to import");
    Install {
        app: router(state),
        t,
    }
}

impl Install {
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
        assert!(status == 201 || status == 200, "{uri}: {status} {v}");
        v
    }

    async fn export(&self) -> Value {
        let (status, v) = self
            .call(
                "GET",
                "/v1/bundle?what=connections,lines,integrations,alarms",
                Value::Null,
            )
            .await;
        assert_eq!(status, 200, "{v}");
        v
    }

    /// Imports everything the check does not refuse.
    async fn import(&self, bundle: &Value) -> Value {
        let (status, check) = self.call("POST", "/v1/bundle:check", bundle.clone()).await;
        assert_eq!(status, 200, "{check}");
        let chosen: Vec<&Value> = check["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| &i["id"])
            .collect();
        let (status, done) = self
            .call(
                "POST",
                "/v1/bundle:import",
                json!({ "bundle": bundle, "chosen": chosen }),
            )
            .await;
        assert_eq!(status, 200, "{done}");
        done
    }

    /// A line that runs, made the first time it is asked for.
    async fn set_tag_up_once(&self) {
        let (_, lines) = self.call("GET", "/v1/lines", Value::Null).await;
        if !lines["lines"].as_array().unwrap().is_empty() {
            return;
        }
        self.made(
            "/v1/lines/revisions",
            json!({
                "revision": "line1-1", "root": "plant-1/hall/line1",
                "attributes": [{"id": 1, "path": "plant-1/hall/line1/press/state/tonnage",
                    "raw_topic": "raw/edge/press_1/tonnage", "gateway": "edge", "source": "press_1",
                    "kind": "integer", "unit": "t"}]
            }),
        )
        .await;
        self.made("/v1/lines/revisions/line1-1/activate", Value::Null)
            .await;
    }

    /// One of everything.
    async fn set_up(&self) {
        self.made(
            "/v1/connections",
            json!({
                "name": "Press 1", "protocol": "modbus_tcp",
                "settings": {"host": "192.168.0.10", "port": 502, "unit_id": 1},
                "signals": [{"address": "tonnage", "name": "Tonnage", "register":
                    {"area": "holding_register", "address": 100, "type": "int32", "word_order": "big"}}]
            }),
        )
        .await;
        self.made(
            "/v1/connections",
            json!({
                "name": "Oven", "protocol": "opcua", "password": "hunter2",
                "settings": {"endpoint": "opc.tcp://oven:4840", "security_policy": "Basic256Sha256",
                             "security_mode": "SignAndEncrypt", "username": "uns"},
                "signals": [{"address": "ns=2;s=Temp", "name": "Temp"}]
            }),
        )
        .await;
        self.made(
            "/v1/lines/revisions",
            json!({
                "revision": "line1-1", "root": "plant-1/hall/line1",
                "attributes": [{"id": 1, "path": "plant-1/hall/line1/press/state/tonnage",
                    "raw_topic": "raw/edge/press_1/tonnage", "gateway": "edge", "source": "press_1",
                    "kind": "integer", "unit": "t"}]
            }),
        )
        .await;
        self.made("/v1/lines/revisions/line1-1/activate", Value::Null)
            .await;
        let db = self
            .made(
                "/v1/destinations",
                json!({"name": "Reports", "kind": "postgres", "password": "s3cret-db",
                       "settings": {"host": "db", "database": "reports", "username": "uns"}}),
            )
            .await;
        let hook = self
            .made(
                "/v1/destinations",
                json!({"name": "Chat", "kind": "webhook",
                       "settings": {"url": "https://hooks.example.com/services/T0/B0/kei5secret"}}),
            )
            .await;
        for (name, to, carries) in [("All values", &db, "values"), ("Alarms", &hook, "alarms")] {
            self.made(
                "/v1/routes",
                json!({"name": name, "destination_id": to["id"], "carries": carries,
                       "filter": "plant-1/#"}),
            )
            .await;
        }
        let codes = self
            .made(
                "/v1/code-tables",
                json!({"name": "Press faults", "reads": "number",
                       "entries": [{"code": 4, "text": "Belt torn"}]}),
            )
            .await;
        let tag = "plant-1/hall/line1/press/state/tonnage";
        self.made(
            "/v1/alarm-rules",
            json!({"kind": "codes", "tag": tag, "code_table_id": codes["id"], "severity": "warning"}),
        )
        .await;
    }
}

fn item<'a>(reply: &'a Value, id: &str) -> &'a Value {
    reply["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id)
        .unwrap_or_else(|| panic!("no {id} in {reply}"))
}

/// What is exported from one install and imported into an empty one exports
/// the same again, under that one's site name, and no secret is in the file.
#[tokio::test]
#[ignore = "needs a database"]
async fn a_setup_moves_to_another_install() {
    let (a, b) = (install("plant-1").await, install("plant-2").await);
    a.set_up().await;
    let file = a.export().await;
    let text = file.to_string();
    for secret in ["hunter2", "s3cret-db", "kei5secret", "v1.", "sealed"] {
        assert!(!text.contains(secret), "{secret} is in {text}");
    }

    let done = b.import(&file).await;
    for i in done["items"].as_array().unwrap() {
        assert_ne!(i["status"], "refused", "{i}");
    }
    // What is left to do by hand is said.
    let todo = done["items"].to_string();
    for wanted in ["password", "address"] {
        assert!(todo.contains(wanted), "{todo}");
    }

    let (_, connections) = b.call("GET", "/v1/connections", Value::Null).await;
    let oven = connections["connections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "Oven")
        .unwrap()
        .clone();
    assert_eq!(
        oven["enabled"], false,
        "nothing signs in without a password"
    );

    // A line arrives as a draft, and nothing starts by itself.
    let (_, lines) = b.call("GET", "/v1/lines", Value::Null).await;
    assert!(lines["lines"][0]["active"].is_null(), "{lines}");
    let revision = lines["lines"][0]["revisions"][0]["revision"]
        .as_str()
        .unwrap();
    b.made(
        &format!("/v1/lines/revisions/{revision}/activate"),
        Value::Null,
    )
    .await;

    // Routes to something with a password or an address to type are off.
    let (_, routes) = b.call("GET", "/v1/routes", Value::Null).await;
    for r in routes["routes"].as_array().unwrap() {
        assert_eq!(r["enabled"], false, "{r}");
    }

    let again = b.export().await;
    let mut expected: Value = serde_json::from_str(&text.replace("plant-1/", "plant-2/")).unwrap();
    expected["site"] = json!("plant-2");
    expected["made_at"] = again["made_at"].clone();
    // What could not come with it.
    for c in expected["connections"].as_array_mut().unwrap() {
        if c["name"] == "Oven" {
            c["enabled"] = json!(false);
            c["has_password"] = json!(false);
        }
    }
    for d in expected["destinations"].as_array_mut().unwrap() {
        d["has_password"] = json!(false);
        d.as_object_mut().unwrap().remove("address_incomplete");
    }
    for r in expected["routes"].as_array_mut().unwrap() {
        r["enabled"] = json!(false);
    }
    assert_eq!(again, expected);

    a.t.drop_schema().await;
    b.t.drop_schema().await;
}

/// Importing over what is there changes only what differs, keeps what the file
/// cannot hold, and deletes nothing.
#[tokio::test]
#[ignore = "needs a database"]
async fn importing_over_a_setup_keeps_its_secrets() {
    let a = install("plant-1").await;
    a.set_up().await;
    let mut file = a.export().await;

    let (_, check) = a.call("POST", "/v1/bundle:check", file.clone()).await;
    for i in check["items"].as_array().unwrap() {
        assert_eq!(i["status"], "same", "{i}");
    }

    file["connections"][0]["signals"][0]["address"] = json!("ns=2;s=Temp2");
    file["destinations"][1]["settings"]["database"] = json!("elsewhere");
    let (_, check) = a.call("POST", "/v1/bundle:check", file.clone()).await;
    let oven = item(&check, "connection:edge/Oven");
    assert_eq!(oven["status"], "different", "{check}");
    assert_eq!(oven["fields"], json!(["signals"]));

    a.import(&file).await;
    let (_, after) = a.call("GET", "/v1/connections", Value::Null).await;
    let after = after["connections"].as_array().unwrap();
    assert_eq!(after.len(), 2);
    let oven = after.iter().find(|c| c["name"] == "Oven").unwrap();
    assert_eq!(oven["has_password"], true);
    assert_eq!(oven["enabled"], true);
    // A password is not sent to a database it was not typed for.
    let (_, destinations) = a.call("GET", "/v1/destinations", Value::Null).await;
    let reports = destinations["destinations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "Reports")
        .unwrap();
    assert_eq!(reports["has_password"], false, "{destinations}");
    let hook = destinations["destinations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "Chat")
        .unwrap();
    assert!(hook["settings"]["url"]
        .as_str()
        .unwrap()
        .ends_with("kei5secret"));

    a.t.drop_schema().await;
}

/// What the forms would refuse or ask about first, an import does too.
#[tokio::test]
#[ignore = "needs a database"]
async fn an_import_does_nothing_the_forms_would_not() {
    let a = install("plant-1").await;
    a.set_up().await;
    a.made(
        "/v1/connections",
        json!({"name": "Kiln", "protocol": "opcua",
               "settings": {"endpoint": "opc.tcp://kiln:4840", "security_policy": "Basic256Sha256",
                            "security_mode": "SignAndEncrypt", "username": "uns", "password_env": "KILN"},
               "signals": [{"address": "ns=2;s=T", "name": "T"}]}),
    )
    .await;
    let mut file = a.export().await;
    let at = |file: &Value, list: &str, name: &str| {
        let all = file[list].as_array().unwrap();
        all.iter().position(|i| i["name"] == name).unwrap()
    };
    let kiln = at(&file, "connections", "Kiln");
    file["connections"][kiln]["settings"]["endpoint"] = json!("opc.tcp://elsewhere:4840");
    let press = at(&file, "connections", "Press 1");
    file["connections"][press]["enabled"] = json!(false);
    let hook = at(&file, "destinations", "Chat");
    file["destinations"][hook]["settings"]["url"] = json!("https://other.example.com");
    // A second limit on the tag, below the one that is there.
    let mut lower = file["alarm_rules"][0].clone();
    for (key, value) in [("kind", json!("above")), ("code_table", Value::Null)] {
        lower[key] = value;
    }
    lower["limit_value"] = json!(70.0);
    let mut upper = lower.clone();
    upper["limit_value"] = json!(90.0);
    a.made(
        "/v1/alarm-rules",
        json!({"kind": "above", "limit_value": 90, "severity": "warning",
               "tag": "plant-1/hall/line1/press/state/tonnage"}),
    )
    .await;
    file["alarm_rules"] = json!([lower, upper]);

    // It is all said before anything is done.
    let (_, check) = a.call("POST", "/v1/bundle:check", file.clone()).await;
    let said = check.to_string();
    let press = item(&check, "connection:edge/Press 1");
    assert!(
        press["warns"].to_string().contains("plant-1/hall/line1"),
        "a running line loses its device: {press}"
    );
    assert!(said.contains("type the password of Kiln"), "{said}");
    let rules: Vec<(&str, bool)> = check["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["part"] == "alarm_rule")
        .map(|i| {
            (
                i["status"].as_str().unwrap(),
                i["name"].as_str().unwrap().contains("70"),
            )
        })
        .collect();
    assert_eq!(rules, [("new", true), ("same", false)], "{check}");

    a.import(&file).await;
    let (_, after) = a.call("GET", "/v1/connections", Value::Null).await;
    let kiln = after["connections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "Kiln")
        .unwrap();
    assert!(kiln["settings"]["password_env"].is_null(), "{kiln}");
    assert_eq!(kiln["enabled"], false);
    let (_, routes) = a.call("GET", "/v1/routes", Value::Null).await;
    let alarms = routes["routes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "Alarms")
        .unwrap();
    assert_eq!(
        alarms["enabled"], false,
        "it would send to half an address: {routes}"
    );

    a.t.drop_schema().await;
}

/// A line whose device is not coming must not end up reading another one.
#[tokio::test]
#[ignore = "needs a database"]
async fn a_line_without_its_device_is_not_brought_in() {
    let (a, b) = (install("plant-1").await, install("plant-1").await);
    a.set_up().await;
    // The same key here, for another machine.
    b.made(
        "/v1/connections",
        json!({"name": "Press-1", "protocol": "modbus_tcp",
               "settings": {"host": "other", "port": 502, "unit_id": 1}}),
    )
    .await;
    let file = a.export().await;
    let (_, done) = b
        .call(
            "POST",
            "/v1/bundle:import",
            json!({"bundle": file, "chosen": ["line:plant-1/hall/line1"]}),
        )
        .await;
    assert_eq!(
        item(&done, "line:plant-1/hall/line1")["status"],
        "refused",
        "{done}"
    );

    a.t.drop_schema().await;
    b.t.drop_schema().await;
}

/// Names are not unique: the console proposes one from the address.
#[tokio::test]
#[ignore = "needs a database"]
async fn two_of_one_name_both_move() {
    let (a, b) = (install("plant-1").await, install("plant-1").await);
    for (database, limit) in [("one", 80), ("two", 90)] {
        a.set_tag_up_once().await;
        let to = a
            .made(
                "/v1/destinations",
                json!({"name": "Reports", "kind": "postgres",
                       "settings": {"host": "db", "database": database, "username": "uns"}}),
            )
            .await;
        a.made(
            "/v1/routes",
            json!({"name": "All", "destination_id": to["id"], "filter": format!("plant-1/{database}/#")}),
        )
        .await;
        a.made(
            "/v1/alarm-rules",
            json!({"kind": "above", "limit_value": limit, "severity": "warning",
                   "tag": "plant-1/hall/line1/press/state/tonnage"}),
        )
        .await;
    }
    let done = b.import(&a.export().await).await;
    for i in done["items"].as_array().unwrap() {
        assert_ne!(i["status"], "refused", "{i}");
    }
    assert_eq!(
        b.export().await["destinations"].as_array().unwrap().len(),
        2
    );
    // Each route went to its own of the two, and both rules came.
    let (_, routes) = b.call("GET", "/v1/routes", Value::Null).await;
    let to: std::collections::BTreeSet<i64> = routes["routes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["destination_id"].as_i64().unwrap())
        .collect();
    assert_eq!(to.len(), 2, "{routes}");
    let (_, rules) = b.call("GET", "/v1/alarm-rules", Value::Null).await;
    assert_eq!(rules["rules"].as_array().unwrap().len(), 2, "{rules}");
    // And the file says the same about the install it was taken from.
    let (_, check) = a.call("POST", "/v1/bundle:check", a.export().await).await;
    for i in check["items"].as_array().unwrap() {
        assert_eq!(i["status"], "same", "{i}");
    }

    a.t.drop_schema().await;
    b.t.drop_schema().await;
}

/// A thing that is wrong refuses itself and what needs it, and nothing else.
#[tokio::test]
#[ignore = "needs a database"]
async fn a_wrong_thing_refuses_only_what_needs_it() {
    let (a, b) = (install("plant-1").await, install("plant-1").await);
    a.set_up().await;
    let mut file = a.export().await;
    file["lines"][0]["attributes"][0]["kind"] = json!("a shape");

    let done = b.import(&file).await;
    assert_eq!(item(&done, "line:plant-1/hall/line1")["status"], "refused");
    let rule = done["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["part"] == "alarm_rule")
        .unwrap();
    assert_eq!(rule["status"], "refused", "its tag is not there: {done}");
    let (_, connections) = b.call("GET", "/v1/connections", Value::Null).await;
    assert_eq!(connections["connections"].as_array().unwrap().len(), 2);
    let (_, routes) = b.call("GET", "/v1/routes", Value::Null).await;
    assert_eq!(routes["routes"].as_array().unwrap().len(), 2);

    a.t.drop_schema().await;
    b.t.drop_schema().await;
}
