//! The historian: MQTT in, TimescaleDB out.
//!
//! It keeps a persistent MQTT session and acknowledges a message only once the
//! database transaction holding it has committed, so an outage of either side
//! loses nothing.

pub mod batch;
pub mod broker;
pub mod decode;
pub mod metrics;
pub mod schema;
pub mod store;
