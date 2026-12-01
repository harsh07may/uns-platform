//! What the historian reports about itself, over MQTT and on /metrics.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use hdrhistogram::Histogram;
use serde_json::{json, Value};

/// Metrics is shared between the ingest loop and the reporters.
#[derive(Debug)]
pub struct Metrics {
    rows_inserted: AtomicU64,
    duplicates_dropped: AtomicU64,
    decode_errors: AtomicU64,
    /// True while a batch cannot be stored. Read by /healthz, so a historian
    /// that has stopped storing stops claiming to be healthy.
    stalled: AtomicBool,
    /// Flush durations in microseconds. Kept whole rather than windowed: the
    /// figure an operator wants from a historian is the behaviour since it
    /// started, not the last ten seconds.
    flush_us: Mutex<Histogram<u64>>,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            rows_inserted: AtomicU64::new(0),
            duplicates_dropped: AtomicU64::new(0),
            decode_errors: AtomicU64::new(0),
            stalled: AtomicBool::new(false),
            // One microsecond to ten minutes, three significant figures.
            flush_us: Mutex::new(
                Histogram::new_with_bounds(1, 600_000_000, 3).expect("histogram bounds"),
            ),
        }
    }
}

impl Metrics {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_inserted(&self, n: usize) {
        self.rows_inserted.fetch_add(n as u64, Ordering::Relaxed);
    }

    pub fn add_duplicates(&self, n: usize) {
        self.duplicates_dropped
            .fetch_add(n as u64, Ordering::Relaxed);
    }

    pub fn set_stalled(&self, stalled: bool) {
        self.stalled.store(stalled, Ordering::Relaxed);
    }

    pub fn stalled(&self) -> bool {
        self.stalled.load(Ordering::Relaxed)
    }

    pub fn add_decode_error(&self) {
        self.decode_errors.fetch_add(1, Ordering::Relaxed);
    }

    pub fn observe_flush(&self, d: Duration) {
        if let Ok(mut h) = self.flush_us.lock() {
            // Only fails outside the histogram's bounds, which for a flush of
            // over ten minutes means the figure is beyond anything useful.
            let _ = h.record(d.as_micros().max(1) as u64);
        }
    }

    pub fn rows_inserted(&self) -> u64 {
        self.rows_inserted.load(Ordering::Relaxed)
    }

    pub fn duplicates_dropped(&self) -> u64 {
        self.duplicates_dropped.load(Ordering::Relaxed)
    }

    pub fn decode_errors(&self) -> u64 {
        self.decode_errors.load(Ordering::Relaxed)
    }

    pub fn flush_ms_p95(&self) -> f64 {
        match self.flush_us.lock() {
            Ok(h) if !h.is_empty() => h.value_at_quantile(0.95) as f64 / 1000.0,
            _ => 0.0,
        }
    }

    /// values is the metrics message body, matching the metrics schema.
    pub fn values(&self) -> Value {
        json!({
            "rows_inserted_total": self.rows_inserted(),
            "duplicates_dropped_total": self.duplicates_dropped(),
            "flush_ms_p95": self.flush_ms_p95(),
            "decode_errors_total": self.decode_errors(),
        })
    }

    /// prometheus renders the same figures in Prometheus text format.
    pub fn prometheus(&self) -> String {
        let mut out = String::new();
        for (name, help, kind, value) in [
            (
                "rows_inserted_total",
                "Sample rows stored since start.",
                "counter",
                self.rows_inserted() as f64,
            ),
            (
                "duplicates_dropped_total",
                "Rows already stored, ignored on insert.",
                "counter",
                self.duplicates_dropped() as f64,
            ),
            (
                "decode_errors_total",
                "Messages that did not match their contract.",
                "counter",
                self.decode_errors() as f64,
            ),
            (
                "flush_ms_p95",
                "95th percentile time to store one batch.",
                "gauge",
                self.flush_ms_p95(),
            ),
        ] {
            out.push_str(&format!(
                "# HELP {name} {help}\n# TYPE {name} {kind}\n{name} {value}\n"
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_accumulate() {
        let m = Metrics::new();
        m.add_inserted(5);
        m.add_inserted(3);
        m.add_duplicates(2);
        m.add_decode_error();

        assert_eq!(m.rows_inserted(), 8);
        assert_eq!(m.duplicates_dropped(), 2);
        assert_eq!(m.decode_errors(), 1);
    }

    #[test]
    fn flush_p95_is_reported_in_milliseconds() {
        let m = Metrics::new();
        for ms in 1..=100 {
            m.observe_flush(Duration::from_millis(ms));
        }
        let p95 = m.flush_ms_p95();
        assert!(
            (94.0..=96.0).contains(&p95),
            "p95 = {p95} ms, want 95 +/- 1"
        );
    }

    #[test]
    fn p95_is_zero_before_anything_is_observed() {
        assert_eq!(Metrics::new().flush_ms_p95(), 0.0);
    }

    #[test]
    fn prometheus_output_names_every_metric() {
        let text = Metrics::new().prometheus();
        for name in [
            "rows_inserted_total",
            "duplicates_dropped_total",
            "decode_errors_total",
            "flush_ms_p95",
        ] {
            assert!(text.contains(name), "/metrics is missing {name}:\n{text}");
        }
    }

    /// The message body is published on the metrics topic, so it has to match
    /// the metrics schema's shape: a map of names to numbers.
    #[test]
    fn values_is_a_flat_map_of_numbers() {
        let m = Metrics::new();
        m.add_inserted(1);
        let values = m.values();
        let object = values.as_object().expect("an object");
        assert_eq!(object.len(), 4);
        for (name, v) in object {
            assert!(v.is_number(), "{name} is not a number: {v}");
        }
    }
}
