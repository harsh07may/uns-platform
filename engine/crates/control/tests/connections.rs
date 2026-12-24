//! What a connection means, with no database and no broker.

use chrono::{DateTime, Duration, TimeZone, Utc};
use control::connections::{
    compile, key_for, problems, status, Connection, Retained, Runtime, Signal,
};
use serde_json::{json, Value};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 24, 9, 0, 0).unwrap()
}

fn signal(address: &str) -> Signal {
    Signal {
        address: address.into(),
        name: address.into(),
        unit: None,
        description: None,
        data_type: None,
        register: None,
    }
}

fn connection(key: &str, protocol: &str, settings: Value, signals: Vec<Signal>) -> Connection {
    Connection {
        id: 1,
        runtime: "edge".into(),
        key: key.into(),
        name: key.into(),
        protocol: protocol.into(),
        settings,
        signals,
        enabled: true,
        version: 1,
        created_at: now(),
        created_by: "t".into(),
        updated_at: now(),
        updated_by: "t".into(),
    }
}

fn press() -> Connection {
    connection(
        "press",
        "opcua",
        json!({"endpoint": "opc.tcp://press:4840", "security_policy": "Basic256Sha256", "security_mode": "SignAndEncrypt"}),
        vec![signal("ns=2;s=Speed"), signal("ns=2;s=Load")],
    )
}

fn oven() -> Connection {
    let mut s = signal("temperature");
    s.register = json!({"area": "holding_register", "address": 100, "type": "int16"})
        .as_object()
        .cloned();
    connection("oven", "modbus_tcp", json!({"host": "10.0.0.5"}), vec![s])
}

fn scada() -> Connection {
    connection(
        "scada",
        "mqtt",
        json!({"broker": "mqtts://scada:8883", "topic_filter": "plant/#", "payload": "json_value", "type": "Double"}),
        vec![],
    )
}

#[test]
fn a_runtimes_document_is_made_of_its_connections() {
    let mut elsewhere = press();
    elsewhere.runtime = "site_b".into();
    let doc = compile("edge", &[press(), oven(), scada(), elsewhere], 7);
    assert_eq!(
        doc,
        json!({
            "revision": 7,
            "gateway_id": "edge",
            "sources": [
                {"source_id": "press", "protocol": "opcua", "opcua": {
                    "endpoint": "opc.tcp://press:4840", "security_policy": "Basic256Sha256",
                    "security_mode": "SignAndEncrypt", "tags": ["ns=2;s=Speed", "ns=2;s=Load"]}},
                {"source_id": "oven", "protocol": "modbus_tcp", "modbus_tcp": {
                    "host": "10.0.0.5",
                    "tags": [{"name": "temperature", "area": "holding_register", "address": 100, "type": "int16"}]}},
                {"source_id": "scada", "protocol": "mqtt", "mqtt": {
                    "broker": "mqtts://scada:8883", "topic_filter": "plant/#",
                    "payload": "json_value", "type": "Double"}},
            ]
        })
    );
    contracts::shape::validate_document(&doc).expect("a document the runtime accepts");
}

#[test]
fn a_connection_that_is_off_or_has_no_signals_is_left_out() {
    let mut off = press();
    off.enabled = false;
    let mut unfinished = oven();
    unfinished.signals.clear();
    let doc = compile("edge", &[off, unfinished], 1);
    assert_eq!(doc["sources"], json!([]));
    contracts::shape::validate_document(&doc).expect("nothing to collect is still valid");
}

#[test]
fn a_key_is_what_a_raw_topic_can_hold() {
    for (name, key) in [
        ("Press 12 (Hall A)", "press_12_hall_a"),
        ("  Öfen--2 ", "fen_2"),
        ("温度", "device"),
        ("", "device"),
    ] {
        assert_eq!(key_for(name), key, "{name:?}");
    }
    assert_eq!(key_for(&"x".repeat(200)).len(), 48);
}

#[test]
fn what_the_runtime_accepts_can_be_saved_before_its_signals_are_chosen() {
    for mut c in [press(), oven(), scada()] {
        assert_eq!(problems(&c), Vec::<String>::new(), "{}", c.key);
        c.signals.clear();
        assert_eq!(
            problems(&c),
            Vec::<String>::new(),
            "{} without signals",
            c.key
        );
    }
}

#[test]
fn what_the_runtime_would_refuse_is_refused_here_and_says_why() {
    let refused = |c: Connection, why: &str| {
        let found = problems(&c);
        assert!(
            found.iter().any(|p| p.contains(why)),
            "want something about {why:?}, got {found:?}"
        );
    };
    let change = |mut c: Connection, f: fn(&mut Connection)| {
        f(&mut c);
        c
    };
    refused(change(press(), |c| c.name = " ".into()), "needs a name");
    refused(
        change(press(), |c| c.protocol = "s7".into()),
        "not a protocol",
    );
    refused(
        change(press(), |c| c.settings["endpoint"] = json!("http://x")),
        "http://x",
    );
    refused(
        change(press(), |c| c.settings["tags"] = json!(["a"])),
        "with signals",
    );
    refused(
        change(press(), |c| c.settings["surprise"] = json!(1)),
        "surprise",
    );
    refused(
        change(press(), |c| c.signals.push(signal("ns=2;s=Speed"))),
        "chosen twice",
    );
    refused(
        change(press(), |c| c.signals[0].address = "".into()),
        "no address",
    );
    refused(
        change(press(), |c| c.signals[0].name = "".into()),
        "needs a name",
    );
    refused(
        change(oven(), |c| c.signals[0].register = None),
        "needs a register",
    );
    refused(
        change(press(), |c| {
            c.signals[0].register = Some(Default::default())
        }),
        "cannot have a register",
    );
    refused(
        change(oven(), |c| {
            c.signals[0]
                .register
                .as_mut()
                .unwrap()
                .insert("type".into(), json!("bool"));
        }),
        "bool",
    );
    refused(
        change(scada(), |c| c.settings["topic_filter"] = json!("#")),
        "raw",
    );
    // Said about the connection the person is looking at, not a "source".
    assert!(
        !problems(&change(scada(), |c| c.settings["topic_filter"] = json!("#")))[0]
            .contains("source scada")
    );
}

fn health(revision: i64, connected: bool, ts: DateTime<Utc>) -> Value {
    json!({
        "status": "online", "ts": ts.to_rfc3339(), "config_revision": revision,
        "sources": {"press": {"connected": connected, "since": "2026-12-24T08:00:00Z"}},
    })
}

#[test]
fn a_connection_says_the_first_thing_that_is_true_of_it() {
    let desired = json!({"revision": 4});
    let applied = json!({"revision": 4, "status": "applied"});
    let rejected = json!({"revision": 4, "status": "rejected", "error": "no such key"});
    let sent = Runtime {
        id: "edge".into(),
        wanted: 2,
        published: 2,
        revision: 4,
    };
    let waiting = Runtime {
        published: 1,
        ..sent.clone()
    };
    let state = |c: &Connection, r: &Runtime, reported: &Value, health: Option<&Value>| {
        let said = Retained {
            desired: Some(&desired),
            reported: Some(reported),
            health,
        };
        status(c, r, said, now(), Duration::seconds(30))
    };
    let up = health(4, true, now());
    let down = health(4, false, now());

    let s = state(&press(), &sent, &applied, Some(&up));
    assert_eq!(
        (s.state, s.since.as_deref()),
        ("connected", Some("2026-12-24T08:00:00Z"))
    );
    assert_eq!(
        state(&press(), &sent, &applied, Some(&down)).state,
        "not_connected"
    );

    let mut c = press();
    c.enabled = false;
    assert_eq!(state(&c, &sent, &applied, Some(&up)).state, "off");
    let mut c = press();
    c.signals.clear();
    assert_eq!(state(&c, &sent, &applied, Some(&up)).state, "no_signals");

    // A retained "online" from a runtime that has since died is not an answer.
    let old = health(4, true, now() - Duration::seconds(31));
    assert_eq!(
        state(&press(), &sent, &applied, Some(&old)).state,
        "runtime_offline"
    );
    assert_eq!(
        state(&press(), &sent, &applied, None).state,
        "runtime_offline"
    );
    let mut gone = up.clone();
    gone["status"] = json!("offline");
    assert_eq!(
        state(&press(), &sent, &applied, Some(&gone)).state,
        "runtime_offline"
    );

    // What it is doing now is about the settings it had before.
    assert_eq!(
        state(&press(), &waiting, &applied, Some(&up)).state,
        "pending"
    );
    assert_eq!(
        state(&press(), &sent, &applied, Some(&health(3, true, now()))).state,
        "pending"
    );
    let mut new = press();
    new.key = "new".into();
    assert_eq!(state(&new, &sent, &applied, Some(&up)).state, "pending");

    let s = state(&press(), &sent, &rejected, Some(&health(3, true, now())));
    assert_eq!(
        (s.state, s.detail.as_deref()),
        ("refused", Some("no such key"))
    );
    // A refusal of something older than what is wanted now is old news.
    let before = json!({"revision": 3, "status": "failed", "error": "x"});
    assert_eq!(
        state(&press(), &sent, &before, Some(&up)).state,
        "connected"
    );
}
