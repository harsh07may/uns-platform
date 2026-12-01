//! The historian's broker connection settings.
//!
//! These live here, rather than inline in the binary, because they are
//! decisions rather than plumbing: a persistent session, manual
//! acknowledgement and a packet limit large enough for real traffic are what
//! make the historian lossless, and each is worth asserting.

use std::time::Duration;

use rumqttc::v5::mqttbytes::v5::{ConnectProperties, LastWill, Packet};
use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::{Event, MqttOptions};
use rumqttc::Transport;

/// The service name, used as the MQTT client id and in its meta topics.
pub const SERVICE: &str = "historian";

/// A week, so a historian that is down over a weekend still has its messages
/// waiting when it comes back.
pub const SESSION_EXPIRY_SECS: u32 = 604_800;

/// The largest incoming packet the historian accepts.
///
/// rumqttc defaults to 10 KiB, which is smaller than real traffic on this
/// broker: a desired configuration for a thousand tags is about 22 KiB, and
/// the historian subscribes to everything. Receiving one over the limit is not
/// a decode error it can count and move past -- the connection fails, and
/// because the message is retained the broker redelivers it on the next
/// connection, so the historian reconnects into the same failure for good. A
/// drill found exactly that: it stored nothing at all while looping on
/// "Cannot receive packet of size 22236".
pub const MAX_PACKET_BYTES: u32 = 16 * 1024 * 1024;

/// How large a desired configuration gets for a thousand tags, measured from
/// the message that broke the historian. The limit has to clear it with room
/// to spare.
pub const OBSERVED_LARGE_CONFIG_BYTES: u32 = 22_236;

pub struct Settings {
    pub host: String,
    pub port: u16,
    pub ca: Vec<u8>,
    pub cert: Vec<u8>,
    pub key: Vec<u8>,
    pub will_payload: Vec<u8>,
}

/// options builds the historian's MQTT settings.
pub fn options(s: Settings) -> MqttOptions {
    let mut options = MqttOptions::new(SERVICE, s.host, s.port);

    // A persistent session is what makes a historian outage lossless: the
    // broker holds every message published while it was away.
    options.set_clean_start(false);
    let mut connect_properties = ConnectProperties::new();
    connect_properties.session_expiry_interval = Some(SESSION_EXPIRY_SECS);
    options.set_connect_properties(connect_properties);

    options.set_max_packet_size(Some(MAX_PACKET_BYTES));
    // Acknowledge by hand, after the database commit.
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

/// Everything on the broker is history, so the historian subscribes to the
/// whole tree.
pub const SUBSCRIBE_FILTER: &str = "#";

/// should_subscribe reports whether an event means the historian must (re)send
/// its subscription.
///
/// Every successful connection does, not just the first. The historian
/// connects with clean_start false and so relies on the broker holding its
/// session, but a broker that has lost that session -- restarted without it,
/// or expired it -- accepts the connection and then delivers nothing. A
/// historian that subscribed only at startup went on looking healthy while
/// storing nothing at all, which a drill caught: the gateway's published
/// counter kept climbing and the historian's insert counter never moved.
pub fn should_subscribe(event: &Event) -> bool {
    matches!(event, Event::Incoming(Packet::ConnAck(_)))
}

pub fn health_topic() -> String {
    format!("_meta/{SERVICE}/health")
}

pub fn metrics_topic() -> String {
    format!("_meta/{SERVICE}/metrics")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_settings() -> Settings {
        Settings {
            host: "mosquitto".into(),
            port: 8883,
            ca: Vec::new(),
            cert: Vec::new(),
            key: Vec::new(),
            will_payload: br#"{"status":"offline"}"#.to_vec(),
        }
    }

    /// This is the drill failure as a unit test. rumqttc's default limit of
    /// 10 KiB is below the size of a thousand-tag desired configuration, and
    /// because that message is retained the historian reconnected into the
    /// same oversized packet for good and stored nothing.
    #[test]
    fn the_packet_limit_clears_a_thousand_tag_configuration() {
        let limit = options(test_settings())
            .max_packet_size()
            .expect("a packet limit is set");

        assert!(
            limit > OBSERVED_LARGE_CONFIG_BYTES,
            "the packet limit is {limit} bytes, which does not clear the \
             {OBSERVED_LARGE_CONFIG_BYTES} byte configuration that wedged the \
             historian; an oversized retained message is redelivered on every \
             reconnect, so this is not a failure it can move past"
        );
        assert!(
            limit >= 1024 * 1024,
            "the packet limit is {limit} bytes; leave real headroom above the \
             largest message seen, because the failure mode is a permanent \
             reconnect loop rather than one dropped message"
        );
    }

    /// Without a persistent session the broker discards the queue the
    /// historian's whole no-loss promise rests on.
    #[test]
    fn the_session_is_persistent_and_long_lived() {
        let options = options(test_settings());
        assert!(
            !options.clean_start(),
            "a clean start would discard the queue"
        );

        let expiry = options
            .connect_properties()
            .and_then(|p| p.session_expiry_interval)
            .expect("a session expiry is set");
        assert!(
            expiry >= 86_400,
            "session expiry is {expiry} s; it has to outlive an outage, and a \
             weekend is longer than a day"
        );
    }

    /// Manual acknowledgement is what lets the ack follow the database commit.
    /// Without it rumqttc acknowledges on receipt and a crash mid-batch loses
    /// everything in it.
    #[test]
    fn acknowledgement_is_manual() {
        assert!(options(test_settings()).manual_acks());
    }

    /// The drill failure as a unit test: a reconnection has to resubscribe.
    #[test]
    fn every_connection_resubscribes() {
        use rumqttc::v5::mqttbytes::v5::{ConnAck, ConnectReturnCode};

        // session_present false is the case that matters: the broker accepted
        // the connection but kept nothing, so the subscription is gone.
        let connack = Event::Incoming(Packet::ConnAck(ConnAck {
            session_present: false,
            code: ConnectReturnCode::Success,
            properties: None,
        }));
        assert!(
            should_subscribe(&connack),
            "a ConnAck is a new connection and the subscription has to be sent \
             again; relying on the broker's session let the historian run \
             healthy and store nothing"
        );

        let publish = Event::Incoming(Packet::PingResp(rumqttc::v5::mqttbytes::v5::PingResp));
        assert!(
            !should_subscribe(&publish),
            "only a new connection should trigger a subscribe"
        );
    }

    #[test]
    fn meta_topics_name_the_service() {
        assert_eq!(health_topic(), "_meta/historian/health");
        assert_eq!(metrics_topic(), "_meta/historian/metrics");
    }
}
