//! The control API: everything the console shows, and the model lifecycle it
//! writes.
//!
//! Three sources, because no one of them has it all:
//!
//! - **Retained MQTT** for gateway configuration and health. Postgres holds
//!   neither: the historian ignores `config/` entirely and keeps only the
//!   status word from a health message. See `cache`.
//! - **Postgres** for the model -- the tree, units, lineage -- and for the
//!   newest stored value of every path in it.
//! - **This service's clock**, for the one thing neither of the above can
//!   supply: how old all of it is.
//!
//! The honesty rule, which is why the third source is listed as a source:
//! values here are *newest stored*, not *now*. Every reading carries its age
//! and the historian's lag is served beside them, so a console cannot show a
//! number without showing how much to trust it.

/// The value, or the refusal as the reply.
macro_rules! try_or {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
}

pub mod alarms;
pub mod api;
pub mod auth;
pub mod backup;
pub mod bundle;
pub mod cache;
pub mod chart;
pub mod connections;
pub mod discover;
pub mod endpoints;
pub mod engine;
pub mod health;
pub mod http;
pub mod identity;
pub mod integrations;
pub mod lines;
pub mod metrics;
pub mod openapi;
pub mod overview;
pub mod publish;
pub mod runtimes;
pub mod seal;
pub mod storage;
pub mod store;
pub mod transactions;

/// The service name, used as the MQTT client id and in its meta topics.
pub const SERVICE: &str = "control";
