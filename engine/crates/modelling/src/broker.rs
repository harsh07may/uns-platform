//! The engine's broker connection settings, and how it reads a topic.
//!
//! These live here rather than inline in the binary because they are
//! decisions, not plumbing, and each is worth asserting. The historian's
//! equivalents carry the reasons; the differences are noted where they are.

use std::time::Duration;

use chrono::{DateTime, Utc};
use rumqttc::v5::mqttbytes::v5::{ConnectProperties, LastWill, Packet};
use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::{Event, MqttOptions};
use rumqttc::Transport;
use serde_json::json;

/// Build version, as reported in health. The binary and this module are one
/// package, so this is the string the binary reports for itself.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The service name, used as the MQTT client id and in its meta topics. The
/// broker's ACL is applied to the certificate's common name, which must be
/// the same.
pub const SERVICE: &str = "modelling";

/// A week, so an engine that is down over a weekend still finds its stream
/// waiting. The live stream is its primary source of data; the `samples`
/// replay covers only what the broker did not keep.
pub const SESSION_EXPIRY_SECS: u32 = 604_800;

/// The largest incoming packet accepted. rumqttc's default of 10 KiB is below
/// real traffic, and an oversized *retained* message is redelivered on every
/// reconnect, so the failure is a permanent loop rather than one dropped
/// message (see the historian, which a drill wedged exactly this way).
pub const MAX_PACKET_BYTES: u32 = 16 * 1024 * 1024;

/// What the engine reads. Not `#`: the engine publishes the UNS tree itself,
/// and subscribing to everything would feed it its own output.
pub const SUBSCRIBE_FILTERS: [&str; 3] = ["raw/#", "_meta/+/health", "_meta/+/metrics"];

pub struct Settings {
    pub host: String,
    pub port: u16,
    pub ca: Vec<u8>,
    pub cert: Vec<u8>,
    pub key: Vec<u8>,
    pub will_payload: Vec<u8>,
}

/// options builds the engine's MQTT settings.
pub fn options(s: Settings) -> MqttOptions {
    let mut options = MqttOptions::new(SERVICE, s.host, s.port);

    // A persistent session: the broker holds what was published while the
    // engine was away.
    options.set_clean_start(false);
    let mut connect_properties = ConnectProperties::new();
    connect_properties.session_expiry_interval = Some(SESSION_EXPIRY_SECS);
    options.set_connect_properties(connect_properties);

    options.set_max_packet_size(Some(MAX_PACKET_BYTES));

    // Acknowledged by hand, from the processing task, after a message has been
    // handled. That is what makes the broker's own Receive Maximum the bound
    // on the channel between the two tasks: with acknowledge-on-receipt the
    // broker would send as fast as the event loop reads, and a burst of
    // millions of buffered messages would pile up in memory instead.
    options.set_manual_acks(true);
    options.set_keep_alive(Duration::from_secs(20));
    options.set_transport(Transport::tls(s.ca, Some((s.cert, s.key)), None));

    options.set_last_will(LastWill::new(
        health_topic(),
        s.will_payload,
        QoS::AtLeastOnce,
        true,
        None,
    ));
    options
}

/// should_subscribe reports whether an event means the subscriptions must be
/// (re)sent. Every connection, not just the first: a broker that lost the
/// session accepts the connection and then delivers nothing, and an engine
/// that subscribed only once would run on looking healthy.
pub fn should_subscribe(event: &Event) -> bool {
    matches!(event, Event::Incoming(Packet::ConnAck(_)))
}

pub fn health_topic() -> String {
    format!("_meta/{SERVICE}/health")
}

pub fn metrics_topic() -> String {
    format!("_meta/{SERVICE}/metrics")
}

/// One health message.
///
/// `revisions` is what the engine has actually loaded, and it is the only
/// thing that answers "is the revision the database calls active the one
/// running". The engine adopts models when it starts and the control API
/// cannot restart it, so without this a console can show a revision as active
/// for as long as the process lives while the previous one does the work.
///
/// `None` means the message does not answer the question, and the one message
/// that must not answer it is the last will: the broker publishes it retained,
/// over this same topic, for a process that is gone. A list there would be
/// read as "still running these" by anything that looks at the retained
/// message rather than at `status` -- so an offline message carries no list at
/// all, and `[]` keeps its own meaning of "running, with nothing loaded".
pub fn health_payload(status: &str, revisions: Option<&[String]>, now: DateTime<Utc>) -> Vec<u8> {
    let mut body = json!({
        "status": status,
        "ts": now.to_rfc3339(),
        "version": VERSION,
    });
    if let Some(revisions) = revisions {
        body["revisions"] = json!(revisions);
    }
    body.to_string().into_bytes()
}

/// What an incoming topic is, by namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inbound<'a> {
    Raw,
    /// `_meta/<gateway>/health`.
    Health(&'a str),
    /// `_meta/<gateway>/metrics`.
    Metrics(&'a str),
    Ignore,
}

/// Which call on the router a received message asks for. [`Inbound`] reads the
/// topic; this adds the one thing a topic cannot say -- whether the broker
/// handed the message over as the retained copy of what the topic holds, or as
/// something that just happened.
///
/// It is a decision of its own, rather than a guard inside the binary's match,
/// because it was a guard inside the binary's match: one line, in a target
/// with no tests, carrying the whole of the fix for a retained delivery
/// arriving ahead of the persistent session's backlog. Deleting it failed
/// nothing but a twenty-minute end-to-end drill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatch<'a> {
    /// [`crate::router::Router::on_raw`]: a live forward, or one the
    /// persistent session queued. Both carry the true sequence.
    Raw,
    /// [`crate::router::Router::on_raw_retained`]: what the topic holds now,
    /// and state only.
    RawRetained,
    /// [`crate::router::Router::on_health`].
    Health(&'a str),
    /// [`crate::router::Router::on_metrics`].
    Metrics(&'a str),
    Ignore,
}

/// `retain` is the flag on the delivered publish. The broker sets it only on
/// the retained message it hands over when a subscription is made; a live
/// forward, and one queued by the persistent session, have it cleared. The
/// gateways publish health and metrics retained, so the flag is set on those
/// at every reconnect and means nothing there -- it is the raw stream, which
/// the rules and windows are fed from, where it changes what happens.
pub fn dispatch(topic: &str, retain: bool) -> Dispatch<'_> {
    match classify(topic) {
        Inbound::Raw if retain => Dispatch::RawRetained,
        Inbound::Raw => Dispatch::Raw,
        Inbound::Health(gw) => Dispatch::Health(gw),
        Inbound::Metrics(gw) => Dispatch::Metrics(gw),
        Inbound::Ignore => Dispatch::Ignore,
    }
}

pub fn classify(topic: &str) -> Inbound<'_> {
    if topic.starts_with("raw/") {
        return Inbound::Raw;
    }
    if let Some(rest) = topic.strip_prefix("_meta/") {
        return match rest.split_once('/') {
            Some((gw, "health")) if !gw.is_empty() => Inbound::Health(gw),
            Some((gw, "metrics")) if !gw.is_empty() => Inbound::Metrics(gw),
            _ => Inbound::Ignore,
        };
    }
    Inbound::Ignore
}
