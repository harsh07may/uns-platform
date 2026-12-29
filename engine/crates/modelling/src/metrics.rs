//! What the engine reports about itself, over MQTT and on `/metrics`, and the
//! answer `/healthz` gives.
//!
//! Every figure is declared once, in [`EXPORTED`], with its kind. The name and
//! the kind are one decision: a `_total` is a counter, and a counter served as
//! a gauge makes `rate()` and `increase()` quietly wrong. The Prometheus text,
//! the MQTT message and the test that pins both all read that one table.
//!
//! A scrape reads every value once, in [`Metrics::snapshot`], and renders from
//! that. Six separate reads for one scrape is how two metrics in one response
//! came to describe two instants in the gateway.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use serde_json::{json, Value};

/// Counters only ever go up; gauges are a reading of now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Counter,
    Gauge,
}

#[derive(Debug, Clone, Copy)]
pub struct Exported {
    pub name: &'static str,
    pub help: &'static str,
    pub kind: Kind,
}

/// Declares a service's figures: one `Id` per figure, and an `EXPORTED` table
/// in the same order.
///
/// Exported because the control API declares its own set and must not declare
/// it a second way. What is shared is the shape and the rendering, never the
/// figures: a counter the control API exports is not one the engine has.
#[macro_export]
macro_rules! figures {
    ($($id:ident => $name:literal, $kind:ident, $help:literal;)*) => {
        /// One figure's slot. The discriminant indexes [`EXPORTED`] and the
        /// value array, so the two cannot drift apart.
        #[derive(Debug, Clone, Copy)]
        #[repr(usize)]
        #[allow(clippy::enum_variant_names)]
        pub enum Id { $($id),* }

        /// Everything this service exports, in one place.
        pub const EXPORTED: &[$crate::metrics::Exported] = &[
            $($crate::metrics::Exported {
                name: $name,
                help: $help,
                kind: $crate::metrics::Kind::$kind,
            }),*
        ];
    };
}

figures! {
    RawMapped => "raw_mapped_total", Counter, "Raw messages routed to at least one attribute.";
    RawUnmapped => "raw_unmapped_total", Counter, "Raw messages for a topic no model maps.";
    DecodeErrors => "decode_errors_total", Counter, "Messages that did not match their contract.";
    Published => "published_total", Counter, "Messages the engine produced for the UNS tree.";
    LateDropped => "late_dropped_total", Counter, "Samples whose window had already sealed, counted and not folded.";
    OutOfOrder => "out_of_order_total", Counter, "Readings older than the newest of their attribute, which are not passed through its rule.";
    DuplicatesDropped => "duplicates_dropped_total", Counter, "Live messages the startup replay had already folded.";
    Unrepresentable => "unrepresentable_values_total", Counter, "Readings the value type cannot hold, such as an unsigned 64-bit counter above i64::MAX.";
    TransformErrors => "transform_errors_total", Counter, "Samples a transform could not apply to.";
    FutureTimestamps => "future_timestamps_total", Counter, "Samples stamped ahead of wall clock and clamped to it.";
    ReplayedRows => "replayed_rows_total", Counter, "Rows read back from samples at start.";
    ReplayUnpublished => "replay_unpublished_total", Counter, "Values and events of a restart that were too many to publish after it.";
    WindowsClosed => "windows_closed_total", Counter, "Windows closed (computed and published); a reopened window counts again under windows_reopened_total.";
    WindowsReopened => "windows_reopened_total", Counter, "Closed windows reopened by late data and republished.";
    CheckpointsSaved => "checkpoints_saved_total", Counter, "Checkpoints written.";
    CheckpointFailures => "checkpoint_failures_total", Counter, "Checkpoint writes that failed.";
    ModelsLoaded => "models_loaded", Gauge, "Models running.";
    ModelsRejected => "models_rejected", Gauge, "Stored models that failed validation and were not run.";
    Replaying => "replaying", Gauge, "1 while the start-up replay is running.";
    CheckpointFailing => "checkpoint_failing", Gauge, "1 while the last checkpoint could not be saved.";
    DrainingGateways => "draining_gateways", Gauge, "Gateways whose buffer the engine believes is still draining, summed over models; a window does not close or reopen while this is non-zero.";
    DirtyWindows => "dirty_windows", Gauge, "Closed windows that have taken data and wait to be republished.";
    BrokerConnections => "broker_connections_total", Counter, "Broker connections made; each one holds every gateway as draining until it reports.";
    OpenWindows => "open_windows", Gauge, "Windows accumulating, across all models.";
    QueueDepth => "queue_depth", Gauge, "Messages received and not yet processed.";
    Unconfirmed => "unconfirmed", Gauge, "Messages published that the broker has not confirmed yet.";
}

const COUNT: usize = EXPORTED.len();

/// How long the processing task may go without beating before `/healthz`
/// calls it stalled. It beats about once a second, and its longest legitimate
/// pause is a checkpoint save, which is bounded well under this.
pub const STALL_AFTER_MS: u64 = 30_000;

/// What `/healthz` says, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    /// The engine has not finished reading its models, so what it would say
    /// about them is not known yet.
    Starting,
    /// Models are stored and active, and not one of them could be run. An
    /// engine with no models at all is `Ready`: that is a new install, and it
    /// has nothing to do.
    AllModelsRejected,
    /// The last checkpoint could not be saved, so a restart now would lose
    /// state. Recovers on the next good save: the state is current, not
    /// historical.
    CheckpointFailing,
    /// The processing task has stopped beating. This is the failure the
    /// historian had, a task parked forever inside a call that never returned,
    /// with nothing logged and the container reporting itself healthy.
    ProcessorStalled,
}

impl Readiness {
    pub fn status(self) -> u16 {
        match self {
            Readiness::Ready => 200,
            _ => 503,
        }
    }

    pub fn reason(self) -> &'static str {
        match self {
            Readiness::Ready => "ok\n",
            Readiness::Starting => "starting\n",
            Readiness::AllModelsRejected => "every active model was rejected\n",
            Readiness::CheckpointFailing => "cannot save a checkpoint\n",
            Readiness::ProcessorStalled => "the processing task has stalled\n",
        }
    }
}

/// One reading of every figure.
#[derive(Debug, Clone)]
pub struct Snapshot {
    values: [f64; COUNT],
}

impl Snapshot {
    /// The named figure. A name the engine does not export is a mistake in
    /// the caller, so it panics rather than reading as zero.
    pub fn get(&self, name: &str) -> f64 {
        match EXPORTED.iter().position(|e| e.name == name) {
            Some(i) => self.values[i],
            None => panic!("{name} is not an exported metric"),
        }
    }
}

/// Shared between the processing task, the poll task and the HTTP handlers.
#[derive(Debug)]
pub struct Metrics {
    values: [AtomicU64; COUNT],
    snapshots: AtomicU64,
    started: Instant,
    /// Milliseconds since `started` at the last beat, plus one so that zero
    /// means "never beat" and a stall is only judged once beating has begun.
    beat: AtomicU64,
    booted: AtomicBool,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            values: std::array::from_fn(|_| AtomicU64::new(0)),
            snapshots: AtomicU64::new(0),
            started: Instant::now(),
            beat: AtomicU64::new(0),
            booted: AtomicBool::new(false),
        }
    }
}

impl Metrics {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&self, id: Id, n: u64) {
        self.values[id as usize].fetch_add(n, Ordering::Relaxed);
    }

    pub fn inc(&self, id: Id) {
        self.add(id, 1);
    }

    pub fn set(&self, id: Id, v: u64) {
        self.values[id as usize].store(v, Ordering::Relaxed);
    }

    pub fn get(&self, id: Id) -> u64 {
        self.values[id as usize].load(Ordering::Relaxed)
    }

    /// Decrements a gauge, saturating at zero.
    pub fn dec(&self, id: Id) {
        self.values[id as usize].update(Ordering::Relaxed, Ordering::Relaxed, |v| {
            v.saturating_sub(1)
        });
    }

    pub fn set_models_loaded(&self, n: u64) {
        self.set(Id::ModelsLoaded, n);
    }

    /// `service::boot` calls this once, when it has read every stored model.
    pub fn set_booted(&self) {
        self.booted.store(true, Ordering::Relaxed);
    }

    pub fn set_replaying(&self, on: bool) {
        self.set(Id::Replaying, u64::from(on));
    }

    pub fn set_checkpoint_failing(&self, on: bool) {
        self.set(Id::CheckpointFailing, u64::from(on));
    }

    /// The processing task calls this every time round its loop.
    pub fn heartbeat(&self) {
        self.beat.store(self.now_ms() + 1, Ordering::Relaxed);
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    pub fn readiness(&self) -> Readiness {
        self.readiness_at(self.now_ms())
    }

    /// `readiness` against an explicit clock, so a test can step past the
    /// stall bound without sleeping.
    pub fn readiness_at(&self, now_ms: u64) -> Readiness {
        if self.get(Id::ModelsLoaded) == 0 {
            if !self.booted.load(Ordering::Relaxed) {
                return Readiness::Starting;
            }
            if self.get(Id::ModelsRejected) != 0 {
                return Readiness::AllModelsRejected;
            }
        }
        if self.get(Id::CheckpointFailing) != 0 {
            return Readiness::CheckpointFailing;
        }
        // A replay runs before the processing task exists, and the stall
        // check starts with its first beat.
        let beat = self.beat.load(Ordering::Relaxed);
        if beat != 0 && now_ms.saturating_sub(beat - 1) > STALL_AFTER_MS {
            return Readiness::ProcessorStalled;
        }
        Readiness::Ready
    }

    /// How many snapshots have been taken. A scrape must take exactly one.
    pub fn snapshots_taken(&self) -> u64 {
        self.snapshots.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshots.fetch_add(1, Ordering::Relaxed);
        Snapshot {
            values: std::array::from_fn(|i| self.values[i].load(Ordering::Relaxed) as f64),
        }
    }

    /// The metrics message's `values`, matching the metrics schema: a flat map
    /// of names to numbers.
    pub fn values(&self) -> Value {
        let s = self.snapshot();
        let mut map = serde_json::Map::new();
        for (i, e) in EXPORTED.iter().enumerate() {
            map.insert(e.name.to_string(), json!(s.values[i]));
        }
        Value::Object(map)
    }

    /// The same figures in Prometheus text format, from one snapshot.
    pub fn prometheus(&self) -> String {
        let s = self.snapshot();
        render(EXPORTED, &s.values)
    }
}

/// Prometheus text for one reading of one table.
///
/// Separate from [`Metrics`] because the control API exports its own figures
/// and must not render them its own way: a `_total` served as a gauge makes
/// `rate()` quietly wrong, and finding that out twice is worse than finding
/// it out once. `values` is positional against `exported`, which is what the
/// [`figures!`] macro guarantees.
pub fn render(exported: &[Exported], values: &[f64]) -> String {
    assert_eq!(
        exported.len(),
        values.len(),
        "a reading with {} values cannot describe {} figures",
        values.len(),
        exported.len()
    );
    let mut out = String::new();
    for (i, e) in exported.iter().enumerate() {
        let kind = match e.kind {
            Kind::Counter => "counter",
            Kind::Gauge => "gauge",
        };
        out.push_str(&format!(
            "# HELP {name} {help}\n# TYPE {name} {kind}\n{name} {value}\n",
            name = e.name,
            help = e.help,
            value = values[i]
        ));
    }
    out
}

/// A table of atomic figures, for a service whose set is declared by
/// [`figures!`].
///
/// The engine's own [`Metrics`] is richer -- it carries a heartbeat and a
/// readiness verdict shaped by what an engine can be wrong about -- so this is
/// the plain part: N counters, read as one snapshot.
#[derive(Debug)]
pub struct Counters<const N: usize> {
    values: [AtomicU64; N],
}

impl<const N: usize> Default for Counters<N> {
    fn default() -> Self {
        Self {
            values: std::array::from_fn(|_| AtomicU64::new(0)),
        }
    }
}

impl<const N: usize> Counters<N> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&self, id: usize, n: u64) {
        self.values[id].fetch_add(n, Ordering::Relaxed);
    }

    pub fn inc(&self, id: usize) {
        self.add(id, 1);
    }

    pub fn set(&self, id: usize, v: u64) {
        self.values[id].store(v, Ordering::Relaxed);
    }

    pub fn get(&self, id: usize) -> u64 {
        self.values[id].load(Ordering::Relaxed)
    }

    /// One reading of every figure, in `EXPORTED` order.
    pub fn read(&self) -> Vec<f64> {
        (0..N)
            .map(|i| self.values[i].load(Ordering::Relaxed) as f64)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_names_are_unique() {
        let mut names: Vec<&str> = EXPORTED.iter().map(|e| e.name).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len());
    }

    #[test]
    fn an_id_indexes_its_own_entry() {
        // The macro keeps these aligned; this pins that it does.
        assert_eq!(
            EXPORTED[Id::LateDropped as usize].name,
            "late_dropped_total"
        );
        assert_eq!(EXPORTED[Id::QueueDepth as usize].name, "queue_depth");
    }

    #[test]
    fn an_engine_with_nothing_to_run_is_ready_but_one_that_could_run_nothing_is_not() {
        let m = Metrics::new();
        assert_eq!(m.readiness_at(0), Readiness::Starting);
        assert_eq!(Readiness::Starting.status(), 503);

        m.set_booted();
        assert_eq!(m.readiness_at(0), Readiness::Ready);

        m.set(Id::ModelsRejected, 2);
        assert_eq!(m.readiness_at(0), Readiness::AllModelsRejected);
        assert_eq!(Readiness::AllModelsRejected.status(), 503);

        // One bad model beside a good one is reported, not fatal.
        m.set_models_loaded(1);
        assert_eq!(m.readiness_at(0), Readiness::Ready);
    }

    #[test]
    fn a_processor_that_stops_beating_is_stalled_but_one_that_never_started_is_not() {
        let m = Metrics::new();
        m.set_models_loaded(1);
        // No beat yet: the engine is still booting.
        assert_eq!(m.readiness_at(10 * STALL_AFTER_MS), Readiness::Ready);

        m.heartbeat();
        let beat = m.beat.load(Ordering::Relaxed) - 1;
        assert_eq!(m.readiness_at(beat + STALL_AFTER_MS), Readiness::Ready);
        assert_eq!(
            m.readiness_at(beat + STALL_AFTER_MS + 1),
            Readiness::ProcessorStalled
        );
        assert_eq!(Readiness::ProcessorStalled.status(), 503);
    }

    #[test]
    fn a_gauge_can_go_down_and_never_below_zero() {
        let m = Metrics::new();
        m.inc(Id::QueueDepth);
        m.dec(Id::QueueDepth);
        m.dec(Id::QueueDepth);
        assert_eq!(m.get(Id::QueueDepth), 0);
    }
}
