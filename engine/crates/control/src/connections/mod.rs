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

use url::Url;

use crate::integrations::{host, is_host, without_secrets};
use crate::overview::health_is_current;

/// The runtime every install comes with.
pub const DEFAULT_RUNTIME: &str = "edge";

pub const PROTOCOLS: [&str; 3] = ["opcua", "modbus_tcp", "mqtt"];

/// Every setting a connection can have, of any protocol.
const SETTINGS: [&str; 19] = [
    "allow_unencrypted",
    "broker",
    "endpoint",
    "host",
    "max_registers_per_read",
    "password_env",
    "payload",
    "pointer",
    "poll_interval_ms",
    "port",
    "queue_size",
    "sampling_interval_ms",
    "security_mode",
    "security_policy",
    "timeout_ms",
    "topic_filter",
    "type",
    "unit_id",
    "username",
];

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
    /// As `crate::seal` made it. It is compiled into the runtime's document and
    /// goes nowhere else: not into a reply, and not into the audit trail.
    pub sealed_password: Option<String>,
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
    if let Some(sealed) = &c.sealed_password {
        settings["password_sealed"] = json!(sealed);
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

/// Whether these settings put readings, and any password, on the wire in the
/// clear. Modbus always does and offers nothing else, so there is nothing to
/// accept.
fn unencrypted(settings: &Map<String, Value>) -> bool {
    let is_none = |key: &str| settings.get(key).is_some_and(|v| v == "None");
    let broker = settings.get("broker").and_then(Value::as_str);
    is_none("security_policy")
        || is_none("security_mode")
        || broker.is_some_and(|b| b.starts_with("mqtt://"))
}

impl Connection {
    /// Stored here, or in the environment of the runtime.
    pub fn has_password(&self) -> bool {
        self.sealed_password.is_some() || self.settings.get("password_env").is_some()
    }

    /// The settings as the audit trail keeps them, also of a connection that
    /// was refused because of what is in them.
    pub fn settings_without_secrets(&self) -> Value {
        without_secrets(&self.settings, &SETTINGS, address)
    }

    /// Another password has taken its place, or none has.
    pub fn forget_password_env(&mut self) {
        if let Some(settings) = self.settings.as_object_mut() {
            settings.remove("password_env");
        }
    }
}

/// Whether a stored password would go somewhere it was not typed for. Then it
/// has to be typed again: otherwise anybody who may edit a connection could
/// point it at a machine of their own and be told the password.
pub fn password_goes_elsewhere(before: &Value, after: &Value) -> bool {
    [
        "endpoint",
        "broker",
        "username",
        "password_env",
        "security_policy",
        "security_mode",
        "allow_unencrypted",
    ]
    .iter()
    .any(|key| before.get(key) != after.get(key))
}

/// The question to put to a runtime about a device that may not be saved yet:
/// whether it answers, or what it has at `path`.
pub fn question(c: &Connection, test: bool, path: Option<&str>) -> Value {
    let from: &[(&str, &str)] = match c.protocol.as_str() {
        "opcua" => &[
            ("endpoint", "endpoint"),
            ("security_policy", "security_policy"),
            ("security_mode", "security_mode"),
            ("username", "username"),
            ("password_env", "password_env"),
            ("allow_unencrypted", "allow_unencrypted"),
        ],
        "mqtt" => &[
            ("broker", "broker_url"),
            ("topic_filter", "topic_filter"),
            ("username", "username"),
            ("password_env", "password_env"),
            ("allow_unencrypted", "allow_unencrypted"),
        ],
        _ => &[("host", "host"), ("port", "port")],
    };
    let mut body = json!({
        "source_id": c.key,
        "protocol": c.protocol,
        "mode": if test { "connect" } else { "browse" },
    });
    if let Some(path) = path {
        body["path"] = json!(path);
    }
    if c.protocol == "modbus_tcp" && !test {
        return body;
    }
    let mut device: Map<String, Value> = from
        .iter()
        .filter_map(|(ours, theirs)| Some((theirs.to_string(), c.settings.get(ours)?.clone())))
        .collect();
    if let Some(sealed) = &c.sealed_password {
        device.insert("password_sealed".into(), json!(sealed));
    }
    body[c.protocol.as_str()] = Value::Object(device);
    body
}

/// An address without the username and password it may hold.
fn address(url: &Url) -> Option<String> {
    let host = host(url)?;
    Some(format!("{}://{host}{}", url.scheme(), url.path()))
}

/// Whether an address holds more than an address, or is none.
fn address_problem(settings: &Map<String, Value>) -> Option<&'static str> {
    const NOT_IN_IT: &str =
        "a username and password belong in their own fields, not in the address";
    if settings.get("host").is_some_and(|h| !is_host(h)) {
        return Some("the host is a name or an IP address by itself");
    }
    for (key, schemes, wrong) in [
        (
            "endpoint",
            &["opc.tcp"][..],
            "the address must look like opc.tcp://host:4840",
        ),
        (
            "broker",
            &["mqtts", "mqtt"],
            "the address must look like mqtts://host",
        ),
    ] {
        let Some(typed) = settings.get(key) else {
            continue;
        };
        let typed = typed.as_str().unwrap_or("");
        let Some(url) = Url::parse(typed)
            .ok()
            .filter(|url| schemes.contains(&url.scheme()) && address(url).is_some())
            .filter(|url| typed.starts_with(&format!("{}://", url.scheme())))
            .filter(|_| !typed.contains(|c: char| c.is_whitespace() || c.is_control()))
        else {
            return Some(wrong);
        };
        if !url.username().is_empty() || url.password().is_some() {
            return Some(NOT_IN_IT);
        }
    }
    None
}

/// What stops this connection from being saved, in words for the person who is
/// saving it. The gateway's own rules, applied before it ever sees them.
pub fn problems(c: &Connection) -> Vec<String> {
    let mut out = Vec::new();
    if c.name.trim().is_empty() {
        out.push("a connection needs a name".to_string());
    }
    if c.runtime == crate::integrations::EGRESS {
        out.push(format!("{} sends data and reads no devices", c.runtime));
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
    if settings.contains_key("password") || settings.contains_key("password_sealed") {
        // At once, so that no message below can repeat it.
        out.push("send the password beside the settings, not in them".to_string());
        return out;
    }
    if let Some(problem) = address_problem(settings) {
        // At once as well: what is checked below repeats what it is about.
        out.push(problem.to_string());
        return out;
    }
    let has_password = c.has_password();
    let has_username = settings
        .get("username")
        .and_then(Value::as_str)
        .is_some_and(|u| !u.trim().is_empty());
    if has_password && !has_username {
        out.push("a password needs a username".to_string());
    }
    if has_username && !has_password && c.protocol == "opcua" {
        out.push("a username needs a password".to_string());
    }
    if unencrypted(settings) && settings.get("allow_unencrypted") != Some(&json!(true)) {
        out.push(
            "this device would be read without encryption: accept that for it, or choose \
             an encrypted connection"
                .to_string(),
        );
    }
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

/// What stops this connection from being tried. A broker is tried before
/// anybody has chosen its topics; it cannot be saved without them.
pub fn problems_to_try(c: &Connection) -> Vec<String> {
    let mut c = c.clone();
    if let (true, Some(settings)) = (c.protocol == "mqtt", c.settings.as_object_mut()) {
        // One that cannot be wrong, as for the signals above.
        settings
            .entry("topic_filter")
            .or_insert_with(|| json!("none"));
    }
    problems(&c)
}

/// The connections a configuration written before there were any amounts to.
///
/// Each source keeps its id as its key, because that is in the raw topics that
/// running lines refer to. One read without encryption was accepted when it was
/// written, by whoever held the server's settings, and stays accepted.
pub fn from_configuration(doc: &Value) -> Vec<Connection> {
    let now = Utc::now();
    let text = |v: &Value| v.as_str().map(str::to_string);
    let Some(runtime) = text(&doc["gateway_id"]) else {
        return Vec::new();
    };
    let sources = doc["sources"].as_array().into_iter().flatten();
    sources
        .filter_map(|source| {
            let (key, protocol) = (text(&source["source_id"])?, text(&source["protocol"])?);
            let mut settings = source[protocol.as_str()].as_object()?.clone();
            let tags = match settings.remove("tags") {
                Some(Value::Array(tags)) => tags,
                _ => Vec::new(),
            };
            let signals = tags
                .into_iter()
                .filter_map(|tag| {
                    let (address, register) = match tag {
                        Value::String(address) => (address, None),
                        Value::Object(mut tag) => (text(&tag.remove("name")?)?, Some(tag)),
                        _ => return None,
                    };
                    Some(Signal {
                        name: address.clone(),
                        address,
                        unit: None,
                        description: None,
                        data_type: None,
                        register,
                    })
                })
                .collect();
            if unencrypted(&settings) {
                settings.insert("allow_unencrypted".into(), json!(true));
            }
            Some(Connection {
                id: 0,
                runtime: runtime.clone(),
                name: key.clone(),
                key,
                protocol,
                settings: Value::Object(settings),
                signals,
                enabled: true,
                sealed_password: None,
                version: 1,
                created_at: now,
                created_by: IMPORTER.into(),
                updated_at: now,
                updated_by: IMPORTER.into(),
            })
        })
        .collect()
}

/// Who the trail says made the connections that were found and not typed.
pub const IMPORTER: &str = "import";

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
        detail: source["error"].as_str().map(str::to_string),
        since: source["since"].as_str().map(str::to_string),
    }
}
