//! Batching: how many rows to hold and how long to wait before storing them.
//!
//! The two limits pull against each other. A large batch is what makes the
//! replay path fast, because one transaction and one fsync cover thousands of
//! rows. A short wait is what keeps live data fresh, because a sample is not
//! stored, and not acknowledged, until its batch commits.

use std::time::{Duration, Instant};

use crate::decode::Row;

/// Rows are stored when either limit is reached.
#[derive(Debug, Clone, Copy)]
pub struct Batcher {
    pub max_rows: usize,
    pub max_wait: Duration,
}

impl Default for Batcher {
    fn default() -> Self {
        Self {
            max_rows: 5000,
            max_wait: Duration::from_millis(500),
        }
    }
}

/// Pending holds what has been decoded but not yet stored, together with the
/// MQTT packet ids that must be acknowledged once it is.
///
/// The acknowledgements are deliberately coupled to the rows: a message is
/// acknowledged only after the transaction holding it commits, so the broker
/// redelivers anything a crash lost.
#[derive(Debug, Default)]
pub struct Pending {
    rows: Vec<Row>,
    acks: Vec<u16>,
    since: Option<Instant>,
}

impl Pending {
    pub fn new() -> Self {
        Self::default()
    }

    /// add records a decoded message. `pkid` is the packet id to acknowledge
    /// once these rows are stored; zero means nothing to acknowledge, as for a
    /// QoS 0 message.
    pub fn add(&mut self, rows: Vec<Row>, pkid: u16) {
        if self.since.is_none() {
            self.since = Some(Instant::now());
        }
        self.rows.extend(rows);
        if pkid != 0 {
            self.acks.push(pkid);
        }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn acks(&self) -> &[u16] {
        &self.acks
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.acks.is_empty()
    }

    /// waited is how long the oldest pending row has been waiting.
    pub fn waited(&self) -> Duration {
        self.since.map(|t| t.elapsed()).unwrap_or_default()
    }

    /// ready reports whether either limit has been reached.
    pub fn ready(&self, b: &Batcher) -> bool {
        if self.is_empty() {
            return false;
        }
        self.rows.len() >= b.max_rows || self.waited() >= b.max_wait
    }

    /// clear empties the batch after it has been stored and acknowledged.
    pub fn clear(&mut self) {
        self.rows.clear();
        self.acks.clear();
        self.since = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn row() -> Row {
        Row {
            topic: "raw/gw1/plc1/x".into(),
            kind: "raw",
            time: Utc::now(),
            num: Some(1.0),
            num_i64: None,
            txt: None,
            quality: 0,
            seq: 1,
            unit: None,
        }
    }

    #[test]
    fn an_empty_batch_is_never_ready() {
        let p = Pending::new();
        assert!(!p.ready(&Batcher::default()));
    }

    #[test]
    fn a_full_batch_is_ready_before_its_wait_elapses() {
        let b = Batcher {
            max_rows: 3,
            max_wait: Duration::from_secs(60),
        };
        let mut p = Pending::new();
        p.add(vec![row(), row()], 1);
        assert!(!p.ready(&b), "two rows of three is not full");
        p.add(vec![row()], 2);
        assert!(p.ready(&b), "three rows reaches the limit");
    }

    #[test]
    fn a_waiting_batch_is_ready_before_it_fills() {
        let b = Batcher {
            max_rows: 10_000,
            max_wait: Duration::ZERO,
        };
        let mut p = Pending::new();
        p.add(vec![row()], 1);
        assert!(p.ready(&b), "the wait has already elapsed");
    }

    /// A message with nothing to acknowledge still has to be stored, or a QoS
    /// 0 publish would sit in the batch holding up the ones behind it.
    #[test]
    fn rows_without_an_ack_still_count() {
        let b = Batcher {
            max_rows: 1,
            max_wait: Duration::from_secs(60),
        };
        let mut p = Pending::new();
        p.add(vec![row()], 0);
        assert!(p.ready(&b));
        assert!(p.acks().is_empty());
    }

    #[test]
    fn clearing_resets_the_wait() {
        let mut p = Pending::new();
        p.add(vec![row()], 1);
        assert!(!p.is_empty());
        p.clear();
        assert!(p.is_empty());
        assert_eq!(p.waited(), Duration::ZERO);
    }
}
