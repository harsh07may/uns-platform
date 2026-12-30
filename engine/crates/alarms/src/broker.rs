//! The broker connection, which is the historian's in everything that makes it
//! lose nothing: a session the broker keeps, and acknowledgements by hand.
//! `historian::broker` says why each is as it is.

use std::time::Duration;

use rumqttc::v5::mqttbytes::v5::{ConnectProperties, Filter, LastWill};
use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::MqttOptions;
use rumqttc::Transport;

pub const SERVICE: &str = "alarms";

/// What it publishes for the sending service. Not retained: a notice is news.
pub const NOTICES: &str = "_alarm/notice";

const SESSION_EXPIRY_SECS: u32 = 604_800;
const MAX_PACKET_BYTES: u32 = 16 * 1024 * 1024;

pub struct Settings {
    pub host: String,
    pub port: u16,
    pub ca: Vec<u8>,
    pub cert: Vec<u8>,
    pub key: Vec<u8>,
    pub will: Vec<u8>,
}

pub fn options(s: Settings) -> MqttOptions {
    let mut options = MqttOptions::new(SERVICE, s.host, s.port);
    options.set_clean_start(false);
    let mut properties = ConnectProperties::new();
    properties.session_expiry_interval = Some(SESSION_EXPIRY_SECS);
    options.set_connect_properties(properties);
    options.set_max_packet_size(Some(MAX_PACKET_BYTES));
    options.set_manual_acks(true);
    options.set_keep_alive(Duration::from_secs(20));
    options.set_transport(Transport::tls(s.ca, Some((s.cert, s.key)), None));
    options.set_last_will(LastWill::new(
        health_topic(),
        s.will,
        QoS::AtLeastOnce,
        true,
        None,
    ));
    options
}

pub fn filters(site: &str) -> Vec<Filter> {
    [format!("{site}/#"), "_meta/+/health".into()]
        .into_iter()
        .map(|f| Filter::new(f, QoS::AtLeastOnce))
        .collect()
}

pub fn health_topic() -> String {
    format!("_meta/{SERVICE}/health")
}

/// The service a health topic is of, if it is one and not our own.
pub fn health_of(topic: &str) -> Option<&str> {
    topic
        .strip_prefix("_meta/")?
        .strip_suffix("/health")
        .filter(|s| *s != SERVICE)
}

/// Events and KPIs are in the tree beside the values, and are neither tags nor
/// what a rule can be about.
pub fn is_value(topic: &str) -> bool {
    topic.rsplit('/').nth(1) == Some("state")
}
