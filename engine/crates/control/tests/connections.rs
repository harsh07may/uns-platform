//! What a connection means, with no database and no broker.

use chrono::{DateTime, Duration, TimeZone, Utc};
use control::connections::{
    compile, from_configuration, key_for, password_goes_elsewhere, problems, problems_to_try,
    question, status, Connection, Retained, Runtime, Signal,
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
        sealed_password: None,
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
        "opc.tcp://",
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
    let undecided = change(scada(), |c| {
        c.settings.as_object_mut().unwrap().remove("topic_filter");
    });
    assert_eq!(
        problems_to_try(&undecided),
        Vec::<String>::new(),
        "a broker is tried before its topics are chosen"
    );
    refused(undecided, "topic_filter");
    assert!(
        !problems_to_try(&change(scada(), |c| c.settings["topic_filter"] = json!("#"))).is_empty(),
        "one that was typed is checked all the same"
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
    let mut why = down.clone();
    why["sources"]["press"]["error"] = json!("connection refused");
    assert_eq!(
        state(&press(), &sent, &applied, Some(&why))
            .detail
            .as_deref(),
        Some("connection refused")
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

#[test]
fn reading_a_device_in_the_clear_has_to_be_accepted_for_that_device() {
    let mut plain = press();
    plain.settings["security_policy"] = json!("None");
    plain.settings["security_mode"] = json!("None");
    let mut half = press();
    half.settings["security_mode"] = json!("None");
    let mut broker = scada();
    broker.settings["broker"] = json!("mqtt://scada:1883");
    for mut c in [plain, half, broker] {
        let found = problems(&c);
        assert!(found[0].contains("without encryption"), "{found:?}");
        c.settings["allow_unencrypted"] = json!(false);
        assert!(!problems(&c).is_empty(), "saying no is not accepting it");
        c.settings["allow_unencrypted"] = json!(true);
        assert_eq!(problems(&c), Vec::<String>::new());
        // The runtime is told too, or it would refuse the device itself.
        let doc = compile("edge", &[c.clone()], 1);
        assert_eq!(doc["sources"][0][&c.protocol]["allow_unencrypted"], true);
    }
    assert!(problems(&oven()).is_empty(), "Modbus offers nothing else");
}

#[test]
fn a_password_is_for_the_runtime_and_needs_a_username() {
    let mut c = press();
    c.settings["username"] = json!("reader");
    assert!(problems(&c)[0].contains("needs a password"));
    c.sealed_password = Some("v1.c2VhbGVk".into());
    assert_eq!(problems(&c), Vec::<String>::new());
    let doc = compile("edge", &[c.clone()], 1);
    assert_eq!(doc["sources"][0]["opcua"]["password_sealed"], "v1.c2VhbGVk");
    contracts::shape::validate_document(&doc).unwrap();
    c.settings["username"] = json!(" ");
    assert!(problems(&c)[0].contains("needs a username"));

    // Put in the wrong place, it must not be repeated in the answer.
    for key in ["password", "password_sealed"] {
        let mut c = press();
        c.settings[key] = json!("hunter2");
        let found = problems(&c).join(" ");
        assert!(found.contains("beside the settings"), "{found}");
        assert!(!found.contains("hunter2"), "{found}");
    }
}

#[test]
fn a_refused_device_does_not_put_a_password_in_the_trail() {
    let opcua = |endpoint: &str| json!({"endpoint": endpoint, "security_policy": "Basic256Sha256", "security_mode": "SignAndEncrypt"});
    let mqtt = |broker: &str| json!({"broker": broker, "topic_filter": "plant/#", "payload": "json_value", "type": "Double"});
    let mut unknown = opcua("opc.tcp://plc:4840");
    unknown["passwort"] = json!("s3cret");
    for (protocol, settings) in [
        ("opcua", opcua("opc.tcp://user:s3cret@plc:4840/server")),
        ("opcua", opcua("opc.tcp:user:s3cret@plc:4840")),
        ("opcua", opcua("https://user:s3cret@plc:4840")),
        ("opcua", unknown),
        ("mqtt", mqtt("mqtts://user:s3cret@broker")),
        ("mqtt", mqtt("mqtts://user:s3 cret@broker")),
        ("modbus_tcp", json!({"host": "user:s3cret@10.0.0.5"})),
    ] {
        let c = connection("press", protocol, settings.clone(), vec![]);
        for said in [problems(&c), problems_to_try(&c)] {
            assert!(!said.is_empty(), "{settings} was accepted");
            assert!(!said.join(" ").contains("s3"), "{said:?}");
        }
        let kept = c.settings_without_secrets().to_string();
        assert!(!kept.contains("s3"), "{kept}");
    }
    assert_eq!(
        press().settings_without_secrets(),
        press().settings,
        "nothing else is lost"
    );
    let c = connection("press", "opcua", opcua("opc.tcp://plc:4840/server"), vec![]);
    assert_eq!(
        c.settings_without_secrets()["endpoint"],
        "opc.tcp://plc:4840/server"
    );
}

#[test]
fn a_stored_password_stays_with_the_address_it_was_typed_for() {
    let before = press().settings;
    for (key, value) in [
        ("endpoint", json!("opc.tcp://mine:4840")),
        ("username", json!("admin")),
        ("security_mode", json!("None")),
        ("allow_unencrypted", json!(true)),
    ] {
        let mut after = before.clone();
        after[key] = value;
        assert!(password_goes_elsewhere(&before, &after), "{key}");
    }
    let (before, mut after) = (scada().settings, scada().settings);
    after["broker"] = json!("mqtts://mine:8883");
    assert!(password_goes_elsewhere(&before, &after));
    let mut after = before.clone();
    after["topic_filter"] = json!("plant/hall/#");
    assert!(!password_goes_elsewhere(&before, &after));
}

/// Every question this service can ask is one a runtime answers.
#[test]
fn a_question_about_a_device_keeps_to_the_contract() {
    for mut c in [press(), oven(), scada()] {
        c.settings["username"] = json!("reader");
        c.sealed_password = Some("v1.c2VhbGVk".into());
        if c.protocol == "modbus_tcp" {
            c.settings.as_object_mut().unwrap().remove("username");
            c.settings["port"] = json!(1502);
            c.sealed_password = None;
        }
        for test in [true, false] {
            let mut q = question(&c, test, (!test).then_some("ns=2;s=Folder"));
            q["gateway_id"] = json!("edge");
            q["correlation_id"] = json!("0123456789abcdef");
            contracts::discovery::validate_request(&q).unwrap_or_else(|p| panic!("{q}: {p:?}"));
            assert_eq!(q["mode"], if test { "connect" } else { "browse" });
        }
    }
    let q = question(&press(), true, None);
    assert_eq!(q["opcua"]["endpoint"], "opc.tcp://press:4840");
    assert_eq!(
        question(&oven(), true, None)["modbus_tcp"]["host"],
        "10.0.0.5"
    );
    assert_eq!(
        question(&scada(), true, None)["mqtt"]["broker_url"],
        "mqtts://scada:8883"
    );
}

/// What an install reads must not change because of how it is written down.
#[test]
fn a_configuration_becomes_the_connections_that_make_it() {
    let examples = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../schemas/examples/valid/gateway-config"
    );
    let mut seen = 0;
    for entry in std::fs::read_dir(examples).unwrap() {
        let path = entry.unwrap().path();
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let found = from_configuration(&doc);
        for c in &found {
            assert_eq!(problems(c), Vec::<String>::new(), "{path:?}: {}", c.key);
        }
        let runtime = doc["gateway_id"].as_str().unwrap();
        let mut made = compile(runtime, &found, doc["revision"].as_i64().unwrap());
        // The one thing added: that reading it in the clear was accepted.
        for source in made["sources"].as_array_mut().unwrap() {
            let protocol = source["protocol"].as_str().unwrap().to_string();
            source[&protocol]
                .as_object_mut()
                .unwrap()
                .remove("allow_unencrypted");
        }
        assert_eq!(made, doc, "{path:?}");
        seen += found.len();
    }
    assert!(seen >= 4, "only {seen} sources in the examples");

    let mut plain = compile("edge", &[press()], 1);
    plain["sources"][0]["opcua"]["security_policy"] = json!("None");
    let c = &from_configuration(&plain)[0];
    assert_eq!(c.settings["allow_unencrypted"], true);
    assert_eq!(problems(c), Vec::<String>::new());
}
