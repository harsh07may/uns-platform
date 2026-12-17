//! What `/healthz` says, and why.
//!
//! A control API that cannot reach Postgres cannot store a draft, and one
//! whose broker connection is down cannot publish a configuration *or* see
//! what the gateways are reporting -- its cache quietly freezes at whatever it
//! last heard. Both are the same failure this codebase keeps meeting: a
//! service that goes on reporting itself fine while doing nothing.
//!
//! The verdict is a pure function of two booleans so it can be tested without
//! either dependency, and the two are gathered by the handler.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// How long the database gets to answer `SELECT 1`.
///
/// Shorter than the container's own probe timeout, so a hung database shows up
/// here as an answer rather than as a probe that timed out -- the difference
/// between a 503 with a reason in it and a probe with nothing to read.
pub const DATABASE_PROBE: std::time::Duration = std::time::Duration::from_secs(2);

/// Runs one probe, and treats not answering in time as not answering.
///
/// A query that hangs is the failure mode that matters: a database holding a
/// lock, or a connection that will never return, leaves the probe waiting
/// rather than failing. Without the bound, `/healthz` would hang with it and
/// the container would learn nothing.
pub async fn probed<F>(probe: F, limit: std::time::Duration) -> bool
where
    F: std::future::Future<Output = bool>,
{
    tokio::time::timeout(limit, probe).await.unwrap_or(false)
}

/// Whether the broker connection is up, shared with the event loop.
///
/// Starts down. A service that has not connected yet is not ready, and
/// starting optimistic would make the first scrape after a boot say ready
/// while nothing was subscribed.
#[derive(Debug, Default)]
pub struct Link {
    up: AtomicBool,
    connections: AtomicU64,
}

impl Link {
    pub fn new() -> Self {
        Self::default()
    }

    /// Called on every `ConnAck`, not only the first: a reconnect is a new
    /// connection, and the subscriptions are made again with it.
    pub fn connected(&self) {
        self.up.store(true, Ordering::Relaxed);
        self.connections.fetch_add(1, Ordering::Relaxed);
    }

    pub fn disconnected(&self) {
        self.up.store(false, Ordering::Relaxed);
    }

    pub fn is_up(&self) -> bool {
        self.up.load(Ordering::Relaxed)
    }

    /// How many connections have been made. A number that keeps climbing is a
    /// service flapping, which reads as healthy in any single probe.
    pub fn connections(&self) -> u64 {
        self.connections.load(Ordering::Relaxed)
    }
}

/// What the probe found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    /// The database did not answer `SELECT 1`. Every write path and every
    /// read but the retained cache goes through it.
    DatabaseUnreachable,
    /// The broker connection is down. Nothing can be published, and the
    /// retained configuration and health in memory are as old as the
    /// disconnection.
    BrokerDisconnected,
    /// Both. Reported as its own state rather than as whichever was checked
    /// first, because "the database is down" sends somebody to the wrong
    /// place when the whole stack is.
    NothingAnswers,
}

impl Readiness {
    pub fn of(database: bool, broker: bool) -> Self {
        match (database, broker) {
            (true, true) => Readiness::Ready,
            (false, true) => Readiness::DatabaseUnreachable,
            (true, false) => Readiness::BrokerDisconnected,
            (false, false) => Readiness::NothingAnswers,
        }
    }

    pub fn ready(self) -> bool {
        self == Readiness::Ready
    }

    /// `200` or `503`, like the historian's: `restart: unless-stopped` acts on
    /// it, which is the point of answering honestly.
    pub fn status(self) -> u16 {
        if self.ready() {
            200
        } else {
            503
        }
    }

    /// The body, which is what an operator actually reads.
    pub fn reason(self) -> &'static str {
        match self {
            Readiness::Ready => "ok\n",
            Readiness::DatabaseUnreachable => "the database is not answering\n",
            Readiness::BrokerDisconnected => "the broker connection is down\n",
            Readiness::NothingAnswers => "neither the database nor the broker is answering\n",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_needs_both_and_says_which_is_missing() {
        assert_eq!(Readiness::of(true, true), Readiness::Ready);
        assert_eq!(Readiness::of(false, true), Readiness::DatabaseUnreachable);
        assert_eq!(Readiness::of(true, false), Readiness::BrokerDisconnected);
        assert_eq!(Readiness::of(false, false), Readiness::NothingAnswers);

        assert_eq!(Readiness::Ready.status(), 200);
        for bad in [
            Readiness::DatabaseUnreachable,
            Readiness::BrokerDisconnected,
            Readiness::NothingAnswers,
        ] {
            assert_eq!(bad.status(), 503, "{bad:?} answered 200");
            assert!(!bad.ready());
            assert_ne!(
                bad.reason(),
                Readiness::Ready.reason(),
                "{bad:?} reads like a healthy service"
            );
        }
    }

    /// A probe that does not come back is not a healthy dependency.
    #[tokio::test]
    async fn a_probe_that_does_not_answer_in_time_is_a_failure() {
        use std::time::Duration;

        assert!(probed(async { true }, Duration::from_secs(5)).await);
        assert!(!probed(async { false }, Duration::from_secs(5)).await);
        assert!(
            !probed(
                async {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    true
                },
                Duration::from_millis(1)
            )
            .await,
            "a database that never answered was reported as answering"
        );
    }

    /// A service that has not connected is not ready. Starting `up` would
    /// make every boot report ready before it had subscribed to anything.
    #[test]
    fn a_link_starts_down_and_counts_its_connections() {
        let link = Link::new();
        assert!(!link.is_up());
        assert_eq!(link.connections(), 0);

        link.connected();
        assert!(link.is_up());
        link.disconnected();
        assert!(!link.is_up());
        link.connected();
        assert!(link.is_up());
        assert_eq!(
            link.connections(),
            2,
            "a reconnect was not counted, so a flapping service looks settled"
        );
    }
}
