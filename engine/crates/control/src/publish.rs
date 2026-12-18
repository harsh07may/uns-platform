//! Publishing a desired configuration, behind a seam.
//!
//! The control API's one write to the broker. It is a trait rather than a
//! `rumqttc` handle on `AppState` for one reason: the handlers that call it
//! have decisions in them -- the revision floor, the model check, what a
//! refusal says -- and those decisions must be testable without a broker. A
//! test that needs Mosquitto to find out whether a 409 is returned is a test
//! that will be skipped.
//!
//! What this is *not* is a second source of truth. Retained MQTT remains
//! authoritative for gateway configuration: this publishes, the subscription
//! in `main.rs` reads it back like any other client, and the cache is updated
//! by that read rather than by the write. Two other writers exist today -- the
//! `rig-config` compose service and the e2e suite -- and they keep working
//! untouched because nothing here claims to own the topic.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::AsyncClient;
use serde_json::Value;
use tokio::sync::RwLock;

use crate::cache::Cache;
use crate::health::Link;

/// Publishes a retained document to the broker.
#[async_trait]
pub trait Publisher: Send + Sync {
    /// Publishes `payload` retained on `topic`.
    ///
    /// Returns `Ok` only once the broker has the document. Returns the reason
    /// it has not as a string, which the caller turns into a 503: a
    /// configuration that could not be published has not been applied, and
    /// saying otherwise is the failure this codebase keeps meeting.
    async fn publish_retained(&self, topic: &str, payload: Vec<u8>) -> Result<(), String>;

    /// Publishes `payload` on `topic` without retaining it.
    ///
    /// For messages whose whole value is being current: a discovery request,
    /// which a gateway must not be handed again on its next reconnect, and
    /// which nobody subscribing later should be given as though it were a
    /// question still being asked.
    ///
    /// Returns `Ok` once the broker has taken the message, which is less than
    /// `publish_retained` promises and is all that can be promised here.
    /// Retained confirmation works by reading one's own message back out of
    /// the retained cache; there is nothing to read back for a message that is
    /// not retained, so the connection being up is the strongest statement
    /// available. What confirms a discovery request is the answer to it, and
    /// the caller is already waiting for that.
    async fn publish_unretained(&self, topic: &str, payload: Vec<u8>) -> Result<(), String>;
}

/// How long the broker gets to hand a published configuration back.
///
/// Shorter than a person's patience and longer than a local round trip. It
/// bounds a write, so it cannot be generous: the alternative to answering is
/// an HTTP request that hangs, which tells nobody anything.
pub const CONFIRM_WITHIN: Duration = Duration::from_secs(3);

/// The gateway a `config/<id>/desired` topic addresses.
pub fn gateway_of(topic: &str) -> Option<&str> {
    let mut levels = topic.split('/');
    match (levels.next(), levels.next(), levels.next(), levels.next()) {
        (Some("config"), Some(id), Some("desired"), None) if !id.is_empty() => Some(id),
        _ => None,
    }
}

/// The revision a configuration document carries.
pub fn revision_of(payload: &[u8]) -> Option<i64> {
    serde_json::from_slice::<Value>(payload)
        .ok()?
        .get("revision")?
        .as_i64()
}

/// Whether the broker has handed back a configuration at least this new.
///
/// *At least*, not exactly: another writer may publish a higher revision in
/// the moment between this one being taken and being read back -- the compose
/// `rig-config` service and the e2e suite both write this topic -- and in that
/// case the broker did take ours. Demanding an exact match would report a
/// publish that worked as one that failed.
pub fn confirmed(cache: &Cache, topic: &str, revision: i64) -> bool {
    let Some(gateway) = gateway_of(topic) else {
        return false;
    };
    cache
        .desired
        .get(gateway)
        .and_then(|d| d.get("revision"))
        .and_then(Value::as_i64)
        .is_some_and(|have| have >= revision)
}

/// The real one.
///
/// It confirms by reading its own publish back out of the retained cache,
/// which the event loop fills from the subscription this service already
/// holds. `AsyncClient::publish` returns as soon as the request is queued --
/// it returns `Ok` with the broker down and the bytes in a channel -- so
/// awaiting it proves nothing, and a 202 saying "published revision 4" for a
/// configuration no broker ever saw is exactly the lie the whole write path is
/// built to avoid. A `PubAck` would prove the broker took it; the read-back
/// proves it took it, retained it, and is serving it.
pub struct BrokerPublisher {
    client: AsyncClient,
    cache: Arc<RwLock<Cache>>,
    link: Arc<Link>,
    within: Duration,
}

impl BrokerPublisher {
    /// Wrapped in an `Arc` here rather than at the call site: `AppState`
    /// holds the trait object, and there is one broker connection.
    pub fn shared(
        client: AsyncClient,
        cache: Arc<RwLock<Cache>>,
        link: Arc<Link>,
    ) -> Arc<dyn Publisher> {
        Self::shared_within(client, cache, link, CONFIRM_WITHIN)
    }

    /// The same, with the confirmation window given.
    ///
    /// Only the tests pass anything but `CONFIRM_WITHIN`, and they have to:
    /// the behaviour under test is what happens when the broker never hands
    /// the document back, and waiting the real three seconds for it would be
    /// three seconds of every test run.
    pub fn shared_within(
        client: AsyncClient,
        cache: Arc<RwLock<Cache>>,
        link: Arc<Link>,
        within: Duration,
    ) -> Arc<dyn Publisher> {
        Arc::new(Self {
            client,
            cache,
            link,
            within,
        })
    }
}

#[async_trait]
impl Publisher for BrokerPublisher {
    async fn publish_retained(&self, topic: &str, payload: Vec<u8>) -> Result<(), String> {
        // Answered from what the event loop already knows, rather than waited
        // out: a service whose connection is down has a precise reason to
        // give, and three seconds of silence is a worse version of it.
        if !self.link.is_up() {
            return Err("the broker connection is down".to_string());
        }
        let Some(revision) = revision_of(&payload) else {
            // Unreachable from the one caller, which publishes a document the
            // schema has already checked. Refused rather than sent unconfirmed,
            // because there would be nothing to confirm it against.
            return Err("this document carries no revision, so nothing can confirm it".to_string());
        };

        // QoS 1 and retained: the gateway may be offline now and must find
        // this when it reconnects, which is the whole mechanism by which
        // configuration reaches a plant.
        self.client
            .publish(topic, QoS::AtLeastOnce, true, payload)
            .await
            .map_err(|e| e.to_string())?;

        let deadline = tokio::time::Instant::now() + self.within;
        loop {
            if confirmed(&*self.cache.read().await, topic, revision) {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "the broker did not hand revision {revision} back on {topic} within {}s, \
                     so it may never have been published",
                    self.within.as_secs()
                ));
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    async fn publish_unretained(&self, topic: &str, payload: Vec<u8>) -> Result<(), String> {
        // The same first check as the retained path, and here it is the only
        // one there can be: `AsyncClient::publish` queues and returns Ok with
        // the broker down, and an unretained message cannot be read back to
        // find out whether it ever left. Without this, a request published
        // into a dead connection would be answered with a 25-second wait and
        // "the gateway did not answer", pointing the person at a gateway that
        // was never asked.
        if !self.link.is_up() {
            return Err("the broker connection is down".to_string());
        }
        // QoS 1, so the broker acknowledges it, and not retained: a gateway
        // that is offline now must not be handed this question when it
        // returns. See discovery-request.schema.json.
        self.client
            .publish(topic, QoS::AtLeastOnce, false, payload)
            .await
            .map_err(|e| e.to_string())
    }
}

/// A publisher that refuses everything, for a service started without a
/// broker connection.
///
/// Not a silent no-op: a write path that accepted a configuration and dropped
/// it would be worse than one that was never wired up.
pub struct NoPublisher;

#[async_trait]
impl Publisher for NoPublisher {
    async fn publish_retained(&self, _topic: &str, _payload: Vec<u8>) -> Result<(), String> {
        Err("this service has no broker connection".to_string())
    }

    async fn publish_unretained(&self, _topic: &str, _payload: Vec<u8>) -> Result<(), String> {
        Err("this service has no broker connection".to_string())
    }
}

/// Records what was published instead of publishing it.
///
/// Public, and in the library rather than in a test file, because two test
/// binaries need it and because what it records -- the exact topic and the
/// exact bytes -- is part of what the handlers promise. A handler that
/// published a re-serialised document, or published to
/// `config/<gw>/reported`, would pass any test that only read status codes.
pub struct Recorder {
    published: Mutex<Vec<(String, Vec<u8>)>>,
    refuse: Option<String>,
}

impl Recorder {
    pub fn shared() -> Arc<Recorder> {
        Arc::new(Self {
            published: Mutex::new(Vec::new()),
            refuse: None,
        })
    }

    /// A broker that refuses, for the case where the API has accepted a
    /// configuration and then cannot publish it.
    pub fn refusing(why: &str) -> Arc<Recorder> {
        Arc::new(Self {
            published: Mutex::new(Vec::new()),
            refuse: Some(why.to_string()),
        })
    }

    pub fn published(&self) -> Vec<(String, Vec<u8>)> {
        self.published.lock().expect("recorder lock").clone()
    }
}

#[async_trait]
impl Publisher for Recorder {
    async fn publish_retained(&self, topic: &str, payload: Vec<u8>) -> Result<(), String> {
        if let Some(why) = &self.refuse {
            return Err(why.clone());
        }
        self.published
            .lock()
            .expect("recorder lock")
            .push((topic.to_string(), payload));
        Ok(())
    }

    async fn publish_unretained(&self, topic: &str, payload: Vec<u8>) -> Result<(), String> {
        if let Some(why) = &self.refuse {
            return Err(why.clone());
        }
        // Recorded in the same list, deliberately. A test asserting what was
        // published cares about the topic and the bytes; whether the retain
        // flag was set is asserted by the handler tests that read it, and
        // keeping two lists would let a handler publish to the wrong one
        // without any test noticing.
        self.published
            .lock()
            .expect("recorder lock")
            .push((topic.to_string(), payload));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_desired_configuration_topic_names_a_gateway() {
        assert_eq!(gateway_of("config/gw1/desired"), Some("gw1"));
        // The report is the gateway's own topic and the health is a different
        // namespace: confirming a publish against either would confirm it
        // against something this service did not write.
        assert_eq!(gateway_of("config/gw1/reported"), None);
        assert_eq!(gateway_of("_meta/gw1/health"), None);
        assert_eq!(gateway_of("config/gw1/desired/extra"), None);
        assert_eq!(gateway_of("config//desired"), None);
        assert_eq!(gateway_of("config/gw1"), None);
    }

    #[test]
    fn a_revision_is_read_from_the_document_and_only_as_an_integer() {
        assert_eq!(revision_of(br#"{"revision":4}"#), Some(4));
        assert_eq!(revision_of(br#"{"revision":"4"}"#), None);
        assert_eq!(revision_of(br#"{"revision":4.5}"#), None);
        assert_eq!(revision_of(br#"{}"#), None);
        assert_eq!(revision_of(b"not json"), None);
    }

    fn cache_with(gateway: &str, revision: Value) -> Cache {
        let mut cache = Cache::default();
        cache
            .desired
            .insert(gateway.to_string(), json!({ "revision": revision }));
        cache
    }

    /// The read-back is the confirmation, so what counts as one is the whole
    /// difference between "published" and "queued somewhere".
    #[test]
    fn a_publish_is_confirmed_only_by_a_revision_at_least_as_new() {
        let cache = cache_with("gw1", json!(4));
        assert!(confirmed(&cache, "config/gw1/desired", 4));
        // Another writer got in after us. The broker did take ours.
        assert!(confirmed(&cache, "config/gw1/desired", 3));
        assert!(!confirmed(&cache, "config/gw1/desired", 5));
        // A different gateway's configuration confirms nothing about this one.
        assert!(!confirmed(&cache, "config/gw2/desired", 4));
        assert!(!confirmed(&Cache::default(), "config/gw1/desired", 1));
        assert!(
            !confirmed(&cache_with("gw1", json!("4")), "config/gw1/desired", 4),
            "a revision that is not a number was read as one"
        );
    }

    #[test]
    fn a_topic_that_names_no_gateway_can_never_be_confirmed() {
        let cache = cache_with("gw1", json!(4));
        assert!(!confirmed(&cache, "config/gw1/reported", 4));
    }

    /// A client with nobody polling its event loop, which is what a service
    /// with a dead broker has. `AsyncClient::publish` queues and returns `Ok`
    /// against it, which is the whole reason the read-back exists.
    fn unpolled_client() -> (AsyncClient, rumqttc::v5::EventLoop) {
        let options = rumqttc::v5::MqttOptions::new("test", "127.0.0.1", 1);
        AsyncClient::new(options, 10)
    }

    #[tokio::test]
    async fn a_down_connection_is_refused_at_once_and_says_which_failure_it_is() {
        let (client, _eventloop) = unpolled_client();
        let publisher = BrokerPublisher::shared_within(
            client,
            Arc::new(RwLock::new(Cache::default())),
            Arc::new(Link::new()),
            Duration::from_secs(30),
        );
        let answer = tokio::time::timeout(
            Duration::from_millis(500),
            publisher.publish_retained("config/gw1/desired", br#"{"revision":1}"#.to_vec()),
        )
        .await
        .expect("a down connection was waited out instead of answered");
        assert_eq!(answer, Err("the broker connection is down".to_string()));
    }

    /// The case this module was rewritten for: the publish call succeeds, the
    /// broker has nothing, and the old code answered 202.
    #[tokio::test]
    async fn a_publish_the_broker_never_hands_back_is_not_a_publish() {
        let link = Arc::new(Link::new());
        link.connected();
        let (client, _eventloop) = unpolled_client();
        let publisher = BrokerPublisher::shared_within(
            client,
            Arc::new(RwLock::new(Cache::default())),
            link,
            Duration::from_millis(60),
        );
        let answer = publisher
            .publish_retained("config/gw1/desired", br#"{"revision":4}"#.to_vec())
            .await
            .expect_err("a configuration no broker has was reported as published");
        assert!(
            answer.contains("revision 4") && answer.contains("config/gw1/desired"),
            "the refusal does not say what was not published: {answer}"
        );
    }

    #[tokio::test]
    async fn a_publish_the_broker_hands_back_is_confirmed() {
        let link = Arc::new(Link::new());
        link.connected();
        let cache = Arc::new(RwLock::new(Cache::default()));
        let (client, _eventloop) = unpolled_client();
        let publisher = BrokerPublisher::shared_within(
            client,
            Arc::clone(&cache),
            link,
            Duration::from_secs(5),
        );
        // What the event loop does when the subscription delivers it back.
        let filling = Arc::clone(&cache);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            filling.write().await.apply(
                "config/gw1/desired",
                br#"{"revision":4,"gateway_id":"gw1"}"#,
            );
        });
        publisher
            .publish_retained("config/gw1/desired", br#"{"revision":4}"#.to_vec())
            .await
            .expect("a configuration the broker handed back was refused");
    }

    #[tokio::test]
    async fn a_document_with_no_revision_is_refused_rather_than_sent_unconfirmed() {
        let link = Arc::new(Link::new());
        link.connected();
        let (client, _eventloop) = unpolled_client();
        let publisher = BrokerPublisher::shared_within(
            client,
            Arc::new(RwLock::new(Cache::default())),
            link,
            Duration::from_millis(60),
        );
        let answer = publisher
            .publish_retained("config/gw1/desired", b"{}".to_vec())
            .await
            .expect_err("a document nothing could confirm was reported as published");
        assert!(answer.contains("no revision"), "{answer}");
    }
}
