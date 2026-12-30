//! Integrations: where data goes besides our own history.
//!
//! A destination is another system. A route sends part of the tree to one.
//! The `egress` program runs them from one document, which [`compile`] makes
//! from the tables here, as `connections` does for the programs that read the
//! devices.

pub mod http;
pub mod publish;
pub mod store;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use url::Url;

use crate::connections::{Retained, Status};
use crate::overview::health_is_current;

/// The program that sends, as the broker knows it.
pub const EGRESS: &str = "egress";

pub const KINDS: [&str; 4] = ["mqtt", "webhook", "postgres", "email"];

/// What a route carries: part of the tree, or notices of alarms.
pub const VALUES: &str = "values";
pub const ALARMS: &str = "alarms";

/// Where the alarms service says that one began or is over.
pub const NOTICES: &str = "_alarm/notice";

/// Every setting a destination can have, of any kind.
const SETTINGS: [&str; 14] = [
    "allow_unencrypted",
    "broker",
    "ca_certificate",
    "database",
    "from",
    "host",
    "port",
    "security",
    "sign_in",
    "table",
    "to",
    "topic_prefix",
    "url",
    "username",
];

/// How much longer than its interval the oldest value may wait before a route
/// is said to be behind.
const BEHIND_S: i64 = 30;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Destination {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub settings: Value,
    pub sealed_password: Option<String>,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub created_by: String,
    pub updated_at: DateTime<Utc>,
    pub updated_by: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Route {
    pub id: i64,
    pub name: String,
    pub destination_id: i64,
    pub filter: String,
    pub format: String,
    pub batch_size: i32,
    pub interval_ms: i32,
    pub enabled: bool,
    pub carries: String,
    /// Of alarms: those at least this serious, and whether only their beginning.
    pub least_severity: String,
    pub began_only: bool,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub created_by: String,
    pub updated_at: DateTime<Utc>,
    pub updated_by: String,
}

impl Route {
    /// Names its queue on disk. An id is never used again, so a new route
    /// cannot be given what an old one left.
    pub fn key(&self) -> String {
        format!("r{}", self.id)
    }
}

impl Destination {
    fn key(&self) -> String {
        format!("d{}", self.id)
    }

    /// As `egress` reads it.
    pub fn document(&self) -> Value {
        let mut settings = self.settings.clone();
        if let (Some(settings), Some(sealed)) = (settings.as_object_mut(), &self.sealed_password) {
            settings.insert("password_sealed".into(), json!(sealed));
        }
        json!({ "key": self.key(), "kind": self.kind, self.kind.as_str(): settings })
    }

    /// The settings without the part of a webhook's address that is often a
    /// secret: everything after its host. A refusal is written down too, so
    /// this also leaves out what should not have been sent: a password in an
    /// address, and settings there are none of.
    pub fn settings_without_secrets(&self) -> Value {
        without_secrets(&self.settings, &SETTINGS, |address| {
            Some(format!("{}://{}", address.scheme(), host(address)?))
        })
    }
}

/// Settings as they may be stored and shown: those that are `known`, with as
/// much of each address as `shown` gives.
pub(crate) fn without_secrets(
    settings: &Value,
    known: &[&str],
    shown: impl Fn(&Url) -> Option<String>,
) -> Value {
    let Some(settings) = settings.as_object() else {
        return Value::Null;
    };
    let address = |value: &Value| shown(&Url::parse(value.as_str()?).ok()?);
    settings
        .iter()
        .filter(|(key, _)| known.contains(&key.as_str()))
        .map(|(key, value)| {
            let value = match key.as_str() {
                "url" | "broker" | "endpoint" => json!(address(value).unwrap_or_default()),
                "host" if !is_host(value) => json!(""),
                _ => value.clone(),
            };
            (key.clone(), value)
        })
        .collect::<Map<_, _>>()
        .into()
}

/// A name or a number by itself, with nothing before or after it.
pub(crate) fn is_host(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|h| !h.contains(['/', '@']) && !h.contains(char::is_whitespace))
}

pub(crate) fn host(address: &Url) -> Option<String> {
    let host = address.host_str().filter(|h| !h.is_empty())?;
    Some(match address.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

/// Settings as somebody sent them, made to be stored.
/// The kind of an address may be typed in capitals; the schema and `egress`
/// know it in small letters.
pub fn tidy(mut settings: Value) -> Value {
    for key in ["url", "broker"] {
        let Some(address) = settings.get_mut(key) else {
            continue;
        };
        let typed = address.as_str().unwrap_or("").trim();
        if let Some((scheme, rest)) = typed.split_once("://") {
            *address = json!(format!("{}://{rest}", scheme.to_ascii_lowercase()));
        }
    }
    settings
}

/// The document `egress` runs. A destination no route uses is not in it.
pub fn compile(destinations: &[Destination], routes: &[Route], revision: i64) -> Value {
    let used: Vec<Value> = destinations
        .iter()
        .filter(|d| routes.iter().any(|r| r.destination_id == d.id))
        .map(Destination::document)
        .collect();
    let routes: Vec<Value> = routes
        .iter()
        .map(|r| {
            json!({
                "key": r.key(), "destination": format!("d{}", r.destination_id),
                "filter": r.filter, "format": r.format, "batch_size": r.batch_size,
                "interval_ms": r.interval_ms, "enabled": r.enabled, "carries": r.carries,
                "least_severity": r.least_severity, "began_only": r.began_only,
            })
        })
        .collect();
    json!({ "revision": revision, "destinations": used, "routes": routes })
}

/// Whether a stored password would go somewhere it was not typed for, as for a
/// connection. Only what cannot change who receives it is left out.
pub fn password_goes_elsewhere(before: &Value, after: &Value) -> bool {
    let matters = |settings: &Value| {
        let mut settings = settings.clone();
        if let Some(settings) = settings.as_object_mut() {
            settings.remove("topic_prefix");
            settings.remove("table");
            settings.remove("from");
            settings.remove("to");
        }
        settings
    };
    matters(before) != matters(after)
}

/// What stops this destination from being saved or tried. The rules of
/// `contracts.ValidateDestination` in the gateway, before it ever sees them.
pub fn destination_problems(d: &Destination) -> Vec<String> {
    let one = |problem: &str| vec![problem.to_string()];
    if !KINDS.contains(&d.kind.as_str()) {
        return vec![format!(
            "{:?} is not a kind of destination: {}",
            d.kind,
            KINDS.join(", ")
        )];
    }
    let Some(settings) = d.settings.as_object() else {
        return one("settings must be an object");
    };
    if settings.contains_key("password") || settings.contains_key("password_sealed") {
        return one("send the password beside the settings, not in them");
    }
    let mut out = Vec::new();
    if d.name.trim().is_empty() {
        out.push("a destination needs a name".to_string());
    }
    let text = |key: &str| {
        settings
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
    };
    let has_password = d.sealed_password.is_some();
    match d.kind.as_str() {
        "mqtt" => {
            out.extend(address_problem(settings, "broker", "mqtts", "mqtt"));
            if has_password && text("username").is_empty() {
                out.push("a password needs a username".to_string());
            }
            let prefix = text("topic_prefix");
            if prefix.contains(['+', '#']) || prefix.ends_with('/') {
                out.push("the topic prefix cannot hold + or #, or end with a slash".to_string());
            }
        }
        "webhook" => {
            out.extend(address_problem(settings, "url", "https", "http"));
            match text("sign_in") {
                "basic" if text("username").is_empty() => {
                    out.push("signing in with a password needs a username".to_string())
                }
                "bearer" if !has_password => {
                    out.push("signing in with a token needs the token".to_string())
                }
                _ => {}
            }
        }
        "email" => {
            for (key, what) in [
                ("host", "the mail server"),
                ("from", "an address it comes from"),
            ] {
                if text(key).is_empty() {
                    out.push(format!("email needs {what}"));
                }
            }
            if settings.get("host").is_some_and(|h| !is_host(h)) {
                out.push("the mail server is a name or an IP address by itself".to_string());
            }
            if !text("from").is_empty() && !is_mail_address(text("from")) {
                out.push(format!("{} is not an email address", text("from")));
            }
            let to = settings.get("to").and_then(Value::as_array);
            let to = to.map(Vec::as_slice).unwrap_or_default();
            if to.is_empty() {
                out.push("email needs somebody to send to".to_string());
            }
            for address in to.iter().map(|a| a.as_str().unwrap_or("")) {
                if !is_mail_address(address) {
                    out.push(format!("{address:?} is not an email address"));
                }
            }
            if has_password == text("username").is_empty() {
                out.push("signing in needs a username and a password".to_string());
            } else if has_password && settings.get("allow_unencrypted") == Some(&json!(true)) {
                out.push("a password is not sent without encryption".to_string());
            }
        }
        _ => {
            for (key, what) in [
                ("host", "a host"),
                ("database", "the name of the database"),
                ("username", "a username"),
            ] {
                if text(key).is_empty() {
                    out.push(format!("PostgreSQL needs {what}"));
                }
            }
            if settings.get("host").is_some_and(|h| !is_host(h)) {
                out.push("the host is a name or an IP address by itself".to_string());
            }
        }
    }
    if out.is_empty() {
        // Its messages repeat what they are about, and an address may be a
        // secret. The rules above have seen to all of it, so this one is
        // shown the part that is none.
        let mut document = d.document();
        let shown = d.settings_without_secrets();
        for key in ["url", "broker"] {
            if let Some(address) = shown.get(key) {
                document[d.kind.as_str()][key] = address.clone();
            }
        }
        let doc = json!({ "revision": 1, "destinations": [document], "routes": [] });
        out.extend(
            contracts::shape::validate_egress(&doc)
                .err()
                .unwrap_or_default(),
        );
    }
    out
}

/// Close enough to tell a typing mistake; the mail server knows the rest. A name
/// in front of it, as in `Plant <uns@example.com>`, is fine.
fn is_mail_address(typed: &str) -> bool {
    let address = match typed.split_once('<') {
        Some((_, rest)) => match rest.strip_suffix('>') {
            Some(address) => address,
            None => return false,
        },
        None => typed,
    };
    let odd = |c: char| c.is_whitespace() || c.is_control() || ",;<>".contains(c);
    !typed.chars().any(char::is_control)
        && !address.contains(odd)
        && address.split_once('@').is_some_and(|(who, at)| {
            // An empty part has two dots in a row, or one at an end.
            !at.contains('@') && ![who, at].iter().any(|s| s.split('.').any(str::is_empty))
        })
}

fn address_problem(
    settings: &Map<String, Value>,
    key: &str,
    encrypted: &str,
    open: &str,
) -> Option<String> {
    let wrong = || Some(format!("the address must look like {encrypted}://host"));
    let typed = settings.get(key).and_then(Value::as_str).unwrap_or("");
    let Ok(address) = Url::parse(typed) else {
        return wrong();
    };
    // The parser is kinder than the program that will use the address.
    if !typed.starts_with(&format!("{}://", address.scheme()))
        || typed.contains(|c: char| c.is_whitespace() || c.is_control())
    {
        return wrong();
    }
    let hex = |c: Option<&u8>| c.is_some_and(u8::is_ascii_hexdigit);
    let bytes = typed.as_bytes();
    if (0..bytes.len())
        .any(|i| bytes[i] == b'%' && !(hex(bytes.get(i + 1)) && hex(bytes.get(i + 2))))
    {
        return Some("a % in the address must be written as %25".to_string());
    }
    if ![encrypted, open].contains(&address.scheme()) || host(&address).is_none() {
        return wrong();
    }
    if !address.username().is_empty() || address.password().is_some() {
        return Some(
            "a username and password belong in their own fields, not in the address".to_string(),
        );
    }
    if address.scheme() == open && settings.get("allow_unencrypted") != Some(&json!(true)) {
        return Some(
            "this would be sent without encryption: accept that for it, or use an encrypted address"
                .to_string(),
        );
    }
    None
}

/// What stops this route from being saved. `to` is the kind of its destination,
/// when there is one.
pub fn route_problems(r: &Route, to: Option<&str>, site: &str) -> Vec<String> {
    let mut out = Vec::new();
    if r.name.trim().is_empty() {
        out.push("a route needs a name".to_string());
    }
    let formats: &[&str] = match (r.carries.as_str(), to) {
        (ALARMS, Some("webhook")) => &["envelope", "slack", "teams"],
        (ALARMS, _) => &["envelope"],
        _ => &["envelope", "flat"],
    };
    if !formats.contains(&r.format.as_str()) {
        out.push(format!("the format here is one of {}", formats.join(", ")));
    }
    if ![VALUES, ALARMS].contains(&r.carries.as_str()) {
        out.push("a route carries values or alarms".to_string());
    }
    if !["info", "warning", "critical"].contains(&r.least_severity.as_str()) {
        out.push("the least severity is info, warning or critical".to_string());
    }
    match (r.carries.as_str(), to) {
        (VALUES, Some("email")) => out.push("values cannot be sent by email".to_string()),
        (ALARMS, Some("postgres")) => out.push("alarms cannot be sent to a database".to_string()),
        _ => {}
    }
    if !(1..=1000).contains(&r.batch_size) {
        out.push("between 1 and 1000 values can be sent together".to_string());
    }
    if !(0..=3_600_000).contains(&r.interval_ms) {
        out.push("a value can wait up to an hour to be sent".to_string());
    }
    if r.carries == ALARMS {
        return out;
    }
    let levels: Vec<&str> = r.filter.split('/').collect();
    if levels.len() < 2 || levels[0] != site {
        out.push(format!("what to send must be below {site}/"));
    }
    for (i, level) in levels.iter().enumerate() {
        if level.contains('#') && (*level != "#" || i != levels.len() - 1) {
            out.push("# can stand only at the end, by itself".to_string());
        }
        if level.contains('+') && *level != "+" {
            out.push("+ stands for a whole level".to_string());
        }
    }
    out
}

/// How far the document has got, as `connections::Runtime` for a runtime.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Document {
    pub wanted: i64,
    pub published: i64,
    pub revision: i64,
}

/// How one route is doing, and its figures as `egress` last told them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RouteStatus {
    pub status: Status,
    pub waiting: i64,
    /// How long the oldest value has waited.
    pub delay_s: i64,
    pub delivered_at: Option<String>,
    pub set_aside: i64,
    pub dropped: i64,
}

pub fn status(
    r: &Route,
    document: Document,
    said: Retained<'_>,
    now: DateTime<Utc>,
    horizon: Duration,
) -> RouteStatus {
    let of = |v: Option<&Value>, key: &str| v.and_then(|v| v[key].as_i64()).unwrap_or(0);
    let time = |v: &Value| {
        v.as_str()
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.with_timezone(&Utc))
    };
    let told = said.health.map(|h| &h["routes"][r.key().as_str()]);
    let delay_s = told
        .and_then(|t| time(&t["oldest"]))
        .map_or(0, |oldest| (now - oldest).num_seconds().max(0));
    let is = |state: &'static str, detail: &str| Status {
        state,
        detail: (!detail.is_empty()).then(|| detail.to_string()),
        since: None,
    };
    let running = said
        .health
        .is_some_and(|h| health_is_current(h, now, horizon) && h["status"] == "online");
    let desired = of(said.desired, "revision");
    let refused = said
        .reported
        .filter(|r| r["status"] != "applied" && of(Some(r), "revision") == desired);

    let status = if !r.enabled {
        is("off", "")
    } else if !running {
        is("not_running", "the program that sends is not answering")
    } else if document.published < document.wanted {
        is("pending", "the change is on its way")
    } else if let Some(r) = refused {
        is(
            "refused",
            r["error"].as_str().unwrap_or("no reason was given"),
        )
    } else if of(said.health, "config_revision") < desired || told.is_none_or(Value::is_null) {
        is("pending", "the change is on its way")
    } else if let Some(why) = told.and_then(|t| t["error"].as_str()) {
        Status {
            since: told
                .and_then(|t| t["failing_since"].as_str())
                .map(str::to_string),
            ..is("failing", why)
        }
    } else if delay_s > BEHIND_S + i64::from(r.interval_ms) / 1000 {
        is("catching_up", "")
    } else {
        is("sending", "")
    };
    RouteStatus {
        status,
        waiting: of(told, "waiting"),
        delay_s,
        delivered_at: told
            .and_then(|t| t["delivered_at"].as_str())
            .map(str::to_string),
        set_aside: of(told, "set_aside"),
        dropped: of(told, "dropped"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn destination(kind: &str, settings: Value, password: bool) -> Destination {
        let at = Utc::now();
        Destination {
            id: 3,
            name: "Reports".into(),
            kind: kind.into(),
            settings,
            sealed_password: password.then(|| "v1.AAAA".to_string()),
            version: 1,
            created_at: at,
            created_by: String::new(),
            updated_at: at,
            updated_by: String::new(),
        }
    }

    fn route(filter: &str) -> Route {
        let at = Utc::now();
        Route {
            id: 7,
            name: "To reports".into(),
            destination_id: 3,
            filter: filter.into(),
            format: "flat".into(),
            batch_size: 100,
            interval_ms: 1000,
            enabled: true,
            carries: VALUES.into(),
            least_severity: "info".into(),
            began_only: false,
            version: 1,
            created_at: at,
            created_by: String::new(),
            updated_at: at,
            updated_by: String::new(),
        }
    }

    /// A refusal is written down with its reasons, so neither may hold what
    /// somebody typed where a secret can be.
    #[test]
    fn a_refusal_does_not_repeat_a_secret() {
        for (kind, settings) in [
            (
                "webhook",
                json!({"url": "HTTPS://hooks.example.com/T0/s3cret", "nonsense": 1}),
            ),
            (
                "webhook",
                json!({"url": " https://hooks.example.com/s3cret/100%/x"}),
            ),
            (
                "webhook",
                json!({"url": "https://hooks.example.com/s3cret", "token": "s3cret"}),
            ),
            ("webhook", json!("https://hooks.example.com/s3cret")),
            (
                "mqtt",
                json!({"broker": "mqtts://uns:s3cret@broker.example.com"}),
            ),
            (
                "postgres",
                json!({"host": "postgres://uns:s3cret@db/x", "database": "d", "username": "u"}),
            ),
            (
                "postgres",
                json!({"host": "uns:s3cret@db", "database": "d", "username": "u"}),
            ),
        ] {
            let d = destination(kind, tidy(settings.clone()), false);
            let problems = destination_problems(&d).join("; ");
            assert!(!problems.is_empty(), "accepted: {settings}");
            assert!(!problems.contains("s3cret"), "{problems}");
            let kept = d.settings_without_secrets().to_string();
            assert!(!kept.contains("s3cret"), "{kept}");
        }
    }

    #[test]
    fn capitals_at_the_start_of_an_address_are_no_problem() {
        let d = destination(
            "webhook",
            tidy(json!({"url": "Https://Hooks.example.com/T0/Key"})),
            false,
        );
        assert_eq!(destination_problems(&d), Vec::<String>::new());
        assert_eq!(d.settings["url"], "https://Hooks.example.com/T0/Key");
    }

    #[test]
    fn what_can_be_saved_makes_a_document_that_can_be_run() {
        let hook = "https://hooks.example.com/T0/secret";
        for (kind, settings, password, refused) in [
            (
                "mqtt",
                json!({"broker": "mqtts://b", "username": "u"}),
                true,
                "",
            ),
            (
                "mqtt",
                json!({"broker": "mqtt://b"}),
                false,
                "without encryption",
            ),
            (
                "mqtt",
                json!({"broker": "mqtt://b", "allow_unencrypted": true}),
                false,
                "",
            ),
            (
                "mqtt",
                json!({"broker": "mqtts://b"}),
                true,
                "needs a username",
            ),
            (
                "mqtt",
                json!({"broker": "mqtts://b", "topic_prefix": "a/"}),
                false,
                "prefix",
            ),
            ("webhook", json!({"url": hook}), false, ""),
            (
                "webhook",
                json!({"url": "https://u:p@h/x"}),
                false,
                "their own fields",
            ),
            (
                "webhook",
                json!({"url": "ftp://h/secret"}),
                false,
                "must look like",
            ),
            (
                "webhook",
                json!({"url": hook, "sign_in": "bearer"}),
                false,
                "needs the token",
            ),
            (
                "webhook",
                json!({"url": hook, "password": "p"}),
                false,
                "beside the settings",
            ),
            (
                "webhook",
                json!({"url": hook, "surprise": 1}),
                false,
                "surprise",
            ),
            (
                "postgres",
                json!({"host": "h", "database": "d", "username": "u"}),
                true,
                "",
            ),
            (
                "postgres",
                json!({"host": "h", "database": "d"}),
                true,
                "a username",
            ),
            (
                "postgres",
                json!({"host": "h", "database": "d", "username": "u", "table": "x;y"}),
                true,
                "x;y",
            ),
            ("kafka", json!({}), false, "not a kind"),
        ] {
            let d = destination(kind, settings.clone(), password);
            let found = destination_problems(&d).join("; ");
            assert!(!found.contains("secret"), "{found}");
            if refused.is_empty() {
                assert_eq!(found, "", "{settings}");
                let doc = compile(&[d], &[route("plant-1/#")], 1);
                contracts::shape::validate_egress(&doc).unwrap();
            } else {
                assert!(found.contains(refused), "{settings}: {found:?}");
            }
        }
    }

    #[test]
    fn a_route_stays_below_the_site() {
        for ok in ["plant-1/#", "plant-1/+/press/temp", "plant-1/hall"] {
            assert!(
                route_problems(&route(ok), Some("webhook"), "plant-1").is_empty(),
                "{ok}"
            );
        }
        for wrong in [
            "#",
            "plant-1",
            "plant-2/#",
            "raw/#",
            "plant-1/#/a",
            "plant-1/a#",
            "plant-1/a+/b",
        ] {
            assert!(
                !route_problems(&route(wrong), Some("webhook"), "plant-1").is_empty(),
                "{wrong}"
            );
        }
    }

    #[test]
    fn a_status_is_the_first_thing_that_is_true() {
        let now = Utc::now();
        let ago = |s: i64| (now - Duration::seconds(s)).to_rfc3339();
        let horizon = Duration::seconds(30);
        let sent = Document {
            wanted: 2,
            published: 2,
            revision: 2,
        };
        let desired = json!({"revision": 2});
        let health = |route: Value| json!({"status": "online", "ts": ago(1), "config_revision": 2, "routes": {"r7": route}});
        let fine =
            health(json!({"waiting": 0, "set_aside": 1, "dropped": 0, "delivered_at": ago(5)}));
        let said = |health, reported| Retained {
            desired: Some(&desired),
            reported,
            health: Some(health),
        };
        let r = route("plant-1/#");
        let state = |r: &Route, d, s| status(r, d, s, now, horizon).status;

        let off = Route {
            enabled: false,
            ..r.clone()
        };
        assert_eq!(state(&off, sent, said(&fine, None)).state, "off");
        let silent = json!({"status": "online", "ts": ago(60)});
        assert_eq!(state(&r, sent, said(&silent, None)).state, "not_running");
        assert_eq!(
            state(&r, Document { wanted: 3, ..sent }, said(&fine, None)).state,
            "pending"
        );
        let refused = json!({"revision": 2, "status": "rejected", "error": "no space"});
        assert_eq!(
            state(&r, sent, said(&fine, Some(&refused))).detail.unwrap(),
            "no space"
        );
        let before = json!({"status": "online", "ts": ago(1), "config_revision": 1, "routes": {}});
        assert_eq!(state(&r, sent, said(&before, None)).state, "pending");
        let failing = health(
            json!({"waiting": 9, "error": "refused", "failing_since": ago(9), "oldest": ago(90)}),
        );
        let s = state(&r, sent, said(&failing, None));
        assert_eq!((s.state, s.since.is_some()), ("failing", true));
        let behind = health(json!({"waiting": 9, "oldest": ago(90)}));
        let s = status(&r, sent, said(&behind, None), now, horizon);
        assert_eq!(
            (s.status.state, s.waiting, s.delay_s),
            ("catching_up", 9, 90)
        );
        let s = status(&r, sent, said(&fine, None), now, horizon);
        assert_eq!((s.status.state, s.set_aside, s.delay_s), ("sending", 1, 0));
    }

    #[test]
    fn alarms_go_where_they_can_be_read() {
        let of = |to: &str, carries: &str, format: &str| {
            let r = Route {
                carries: carries.into(),
                format: format.into(),
                filter: if carries == ALARMS {
                    NOTICES
                } else {
                    "plant-1/#"
                }
                .into(),
                ..route("")
            };
            route_problems(&r, Some(to), "plant-1").is_empty()
        };
        for (to, carries, format, fine) in [
            ("webhook", ALARMS, "slack", true),
            ("webhook", ALARMS, "teams", true),
            ("mqtt", ALARMS, "envelope", true),
            ("email", ALARMS, "envelope", true),
            ("mqtt", ALARMS, "slack", false),
            ("postgres", ALARMS, "envelope", false),
            ("email", VALUES, "envelope", false),
            ("webhook", VALUES, "slack", false),
            ("webhook", "events", "envelope", false),
        ] {
            assert_eq!(
                of(to, carries, format),
                fine,
                "{carries} to {to} as {format}"
            );
        }
    }

    #[test]
    fn a_mail_server_is_not_told_a_password_in_the_open() {
        let mut settings = json!({"host": "mail.example.com", "from": "Plant <uns@example.com>",
                                  "to": ["ann@example.com"], "username": "uns"});
        let d = |settings: &Value, password| {
            destination_problems(&destination("email", settings.clone(), password))
        };
        assert_eq!(d(&settings, true), Vec::<String>::new());
        assert!(
            !d(&settings, false).is_empty(),
            "a username without a password"
        );
        settings["to"] = json!([
            "ann@example.com",
            "bob example.com",
            "a@b.c>\r\nBcc: <x@y.z"
        ]);
        assert_eq!(d(&settings, true).len(), 2);
        for odd in [
            "bob@example.com.",
            "ann..smith@example.com",
            ".ann@example.com",
        ] {
            assert!(!is_mail_address(odd), "{odd}");
        }
        settings["to"] = json!(["ann@example.com"]);
        settings["allow_unencrypted"] = json!(true);
        assert_eq!(
            d(&settings, true),
            ["a password is not sent without encryption"]
        );
        // Another person to tell needs no password. Another server does.
        let mut other = settings.clone();
        other["to"] = json!(["bob@example.com"]);
        assert!(!password_goes_elsewhere(&settings, &other));
        other["host"] = json!("mail.evil.example");
        assert!(password_goes_elsewhere(&settings, &other));
    }
}
