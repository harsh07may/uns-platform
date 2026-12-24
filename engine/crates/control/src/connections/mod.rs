//! Connections: what a person sets up to read a device.
//!
//! A runtime (the gateway program) is told what to collect by one document
//! that covers everything it reads. Nobody writes that document any more.
//! People add and change connections, one per device, and [`compile`] turns the
//! ones assigned to a runtime into its document. Postgres holds the
//! connections and is the truth; the retained message is derived from it.
//!
//! Everything in this file is a function of its arguments. `store` has the
//! queries, `publish` sends the documents and `http` is the API.

pub mod http;
pub mod publish;
pub mod store;

use std::collections::BTreeSet;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::overview::health_is_current;

/// The runtime every install comes with.
pub const DEFAULT_RUNTIME: &str = "edge";

pub const PROTOCOLS: [&str; 3] = ["opcua", "modbus_tcp", "mqtt"];

/// One thing a device offers and somebody chose to collect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signal {
    /// What identifies it within the connection, and the end of its raw topic:
    /// an OPC UA node id, the name given to a Modbus register, an MQTT topic.
    pub address: String,
    /// What a person calls it.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_type: Option<String>,
    /// Modbus only: `area`, `address`, `type` and `word_order`, as
    /// `gateway-config.schema.json` has them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub register: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Connection {
    pub id: i64,
    /// The runtime that reads this device.
    pub runtime: String,
    /// Its name in raw topics, and so in every line that uses it. It never
    /// changes, whatever the connection is renamed to.
    pub key: String,
    pub name: String,
    pub protocol: String,
    /// The protocol's settings, without the signals.
    pub settings: Value,
    pub signals: Vec<Signal>,
    pub enabled: bool,
    /// Goes up with every change. A change names the version it was made to,
    /// so that two people editing at once cannot undo each other unawares.
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub created_by: String,
    pub updated_at: DateTime<Utc>,
    pub updated_by: String,
}

/// A key made from a name: what is left of it in the letters a raw topic takes.
pub fn key_for(name: &str) -> String {
    let mut key = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            key.push(c);
        } else if !key.is_empty() && !key.ends_with('_') {
            key.push('_');
        }
        if key.len() == 48 {
            break;
        }
    }
    match key.trim_end_matches('_') {
        "" => "device".to_string(),
        k => k.to_string(),
    }
}

/// The settings with the signals put in, as the gateway's contract has them.
fn source(c: &Connection, tags: Vec<Value>) -> Value {
    let mut settings = c.settings.clone();
    if c.protocol != "mqtt" {
        settings["tags"] = Value::Array(tags);
    }
    let mut source = json!({ "source_id": c.key, "protocol": c.protocol });
    source[c.protocol.as_str()] = settings;
    source
}

fn tags(c: &Connection) -> Vec<Value> {
    c.signals
        .iter()
        .map(|s| {
            if c.protocol != "modbus_tcp" {
                return json!(s.address);
            }
            let mut tag = s.register.clone().unwrap_or_default();
            tag.insert("name".into(), json!(s.address));
            Value::Object(tag)
        })
        .collect()
}

/// Whether there is anything to collect. An MQTT connection collects whatever
/// its filter matches, chosen signals or not.
fn collects(c: &Connection) -> bool {
    c.protocol == "mqtt" || !c.signals.is_empty()
}

/// The document that has `runtime` collect these connections. One that is
/// turned off, or has no signals yet, is not in it.
pub fn compile(runtime: &str, connections: &[Connection], revision: i64) -> Value {
    let sources: Vec<Value> = connections
        .iter()
        .filter(|c| c.runtime == runtime && c.enabled && collects(c))
        .map(|c| source(c, tags(c)))
        .collect();
    json!({ "revision": revision, "gateway_id": runtime, "sources": sources })
}

/// What stops this connection from being saved, in words for the person who is
/// saving it. The gateway's own rules, applied before it ever sees them.
pub fn problems(c: &Connection) -> Vec<String> {
    let mut out = Vec::new();
    if c.name.trim().is_empty() {
        out.push("a connection needs a name".to_string());
    }
    if !PROTOCOLS.contains(&c.protocol.as_str()) {
        out.push(format!(
            "{:?} is not a protocol: {}",
            c.protocol,
            PROTOCOLS.join(", ")
        ));
        return out;
    }
    let Some(settings) = c.settings.as_object() else {
        out.push("settings must be an object".to_string());
        return out;
    };
    if settings.contains_key("tags") {
        out.push("choose what to collect with signals, not with tags in the settings".to_string());
    }
    let mut seen = BTreeSet::new();
    for s in &c.signals {
        if s.address.trim().is_empty() {
            out.push("a signal has no address".to_string());
        } else if !seen.insert(s.address.as_str()) {
            out.push(format!("{} is chosen twice", s.address));
        }
        if s.name.trim().is_empty() {
            out.push(format!("the signal at {} needs a name", s.address));
        }
        if s.register.is_some() != (c.protocol == "modbus_tcp") {
            out.push(format!(
                "the signal at {} {} a register",
                s.address,
                if s.register.is_some() {
                    "cannot have"
                } else {
                    "needs"
                }
            ));
        }
    }
    if !out.is_empty() {
        return out;
    }

    // A connection is saved before its signals are chosen, and the contract
    // has no way to say "none yet", so the settings are checked with one that
    // cannot be wrong.
    let tags = match (collects(c), c.protocol.as_str()) {
        (true, _) => tags(c),
        (false, "modbus_tcp") => {
            vec![json!({"name": "none", "area": "coil", "address": 0, "type": "bool"})]
        }
        (false, _) => vec![json!("none")],
    };
    let doc = json!({ "revision": 1, "gateway_id": c.runtime, "sources": [source(c, tags)] });
    let prefix = format!("source {}: ", c.key);
    match contracts::shape::validate_document(&doc) {
        Ok(_) => out,
        Err(problems) => problems
            .into_iter()
            .map(|p| p.strip_prefix(&prefix).map(str::to_string).unwrap_or(p))
            .collect(),
    }
}

/// How far a runtime's document has got: `wanted` goes up with every change to
/// one of its connections, and `published` follows it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Runtime {
    pub id: String,
    pub wanted: i64,
    pub published: i64,
    /// The last revision this service published for it.
    pub revision: i64,
}

/// What the broker holds for one runtime.
#[derive(Debug, Clone, Copy, Default)]
pub struct Retained<'a> {
    pub desired: Option<&'a Value>,
    pub reported: Option<&'a Value>,
    pub health: Option<&'a Value>,
}

/// How one connection is doing. `state` is a word the console has a colour for.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub state: &'static str,
    pub detail: Option<String>,
    pub since: Option<String>,
}

fn is(state: &'static str, detail: &str) -> Status {
    Status {
        state,
        detail: (!detail.is_empty()).then(|| detail.to_string()),
        since: None,
    }
}

/// The first thing that is true of it, from what its owner decided to what the
/// device answered.
pub fn status(
    c: &Connection,
    runtime: &Runtime,
    said: Retained<'_>,
    now: DateTime<Utc>,
    horizon: Duration,
) -> Status {
    if !c.enabled {
        return is("off", "");
    }
    if !collects(c) {
        return is("no_signals", "choose what to collect");
    }
    let Some(health) = said
        .health
        .filter(|h| health_is_current(h, now, horizon))
        .filter(|h| h["status"] == "online")
    else {
        return is(
            "runtime_offline",
            &format!("the runtime {} is not answering", c.runtime),
        );
    };
    let revision = |v: Option<&Value>, key: &str| v.and_then(|v| v[key].as_i64()).unwrap_or(0);
    let desired = revision(said.desired, "revision");
    if runtime.published < runtime.wanted {
        return is("pending", "the change is on its way");
    }
    if let Some(r) = said.reported {
        if r["status"] != "applied" && revision(Some(r), "revision") == desired {
            return is(
                "refused",
                r["error"].as_str().unwrap_or("the runtime gave no reason"),
            );
        }
    }
    let source = &health["sources"][c.key.as_str()];
    if revision(Some(health), "config_revision") < desired || source.is_null() {
        return is("pending", "the change is on its way");
    }
    Status {
        state: if source["connected"] == true {
            "connected"
        } else {
            "not_connected"
        },
        detail: None,
        since: source["since"].as_str().map(str::to_string),
    }
}
