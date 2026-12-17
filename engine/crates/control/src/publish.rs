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

use async_trait::async_trait;
use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::AsyncClient;

/// Publishes a retained document to the broker.
#[async_trait]
pub trait Publisher: Send + Sync {
    /// Publishes `payload` retained on `topic`.
    ///
    /// Returns the broker's refusal as a string. The caller turns that into a
    /// 503: a configuration that could not be published has not been applied,
    /// and saying otherwise is the failure this codebase keeps meeting.
    async fn publish_retained(&self, topic: &str, payload: Vec<u8>) -> Result<(), String>;
}

/// The real one.
pub struct BrokerPublisher {
    client: AsyncClient,
}

impl BrokerPublisher {
    /// Wrapped in an `Arc` here rather than at the call site: `AppState`
    /// holds the trait object, and there is one broker connection.
    pub fn shared(client: AsyncClient) -> Arc<dyn Publisher> {
        Arc::new(Self { client })
    }
}

#[async_trait]
impl Publisher for BrokerPublisher {
    async fn publish_retained(&self, topic: &str, payload: Vec<u8>) -> Result<(), String> {
        // QoS 1 and retained: the gateway may be offline now and must find
        // this when it reconnects, which is the whole mechanism by which
        // configuration reaches a plant.
        self.client
            .publish(topic, QoS::AtLeastOnce, true, payload)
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
}
