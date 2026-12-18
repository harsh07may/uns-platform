//! What the control API reports about itself.
//!
//! The engine's figures answer "is the data plane keeping up". These answer a
//! different question -- "is anybody being refused, and does what is
//! configured match what is running" -- so they are their own table. What is
//! shared with the engine is the declaration macro and the Prometheus
//! rendering (`modelling::metrics`), never the figures themselves.
//!
//! The gauges here are not held in memory: drafts outstanding, gateways
//! running behind, and lines running a revision other than the active one all
//! live in Postgres and the retained cache. They are read at scrape time, in
//! [`crate::http::metrics_scrape`], rather than maintained by every handler
//! that might change them -- a counter that each write path has to remember to
//! adjust is a counter that drifts, and these move with nobody writing at all:
//! a gateway catches up on its own, and an engine restart changes what is
//! running without a request reaching this service.

use modelling::figures;
use modelling::metrics::{render, Counters};

figures! {
    WritesAccepted => "control_writes_accepted_total", Counter, "Writes that changed something: a draft stored, a revision activated, a draft deleted, a configuration published.";
    WritesRefused => "control_writes_refused_total", Counter, "Writes refused because the document or the state was wrong -- the caller's answer to fix.";
    WritesFailed => "control_writes_failed_total", Counter, "Writes this service meant to make and could not: a query that failed, a broker that would not take the publish.";
    Unauthorised => "control_unauthorised_total", Counter, "Requests refused for a missing or wrong bearer token.";
    ReachabilityWarnings => "control_reachability_warnings_total", Counter, "Reachability findings reported to a caller, over every write and validation.";
    AuditWriteFailures => "control_audit_write_failures_total", Counter, "Audit rows that could not be written. Any value above zero means the trail has holes.";
    DiscoveriesRequested => "control_discoveries_requested_total", Counter, "Device browses asked for, whatever came of them.";
    DiscoveriesUnanswered => "control_discoveries_unanswered_total", Counter, "Browses where the gateway never answered in time. A rising share of requested means gateways that are offline, overloaded, or not subscribed to their own discover topic.";
    DraftsOutstanding => "control_drafts_outstanding", Gauge, "Model revisions in the draft state, read at scrape time.";
    GatewaysBehind => "control_gateways_behind", Gauge, "Gateways whose reported revision is below their desired one, read at scrape time.";
    GatewaysSilent => "control_gateways_silent", Gauge, "Gateways with a desired configuration that have never reported anything.";
    LinesOutOfStep => "control_lines_out_of_step", Gauge, "Lines whose active revision is not what the modelling engine reports running, read at scrape time. Zero while the engine is not reporting, so alert on control_engine_reporting too.";
    EngineReporting => "control_engine_reporting", Gauge, "1 while the modelling engine's retained health carries the revisions it has loaded; 0 when it is silent, offline, or publishing health this API cannot read.";
}

/// The figures, shared between the handlers and the scrape.
pub type Figures = Counters<{ EXPORTED.len() }>;

/// Adds one to a figure.
pub fn inc(f: &Figures, id: Id) {
    f.inc(id as usize);
}

/// Adds `n` to a figure. A write reporting four warnings moved the warning
/// counter by four, not by one: the question it answers is how much a console
/// is being told, not how often.
pub fn add(f: &Figures, id: Id, n: u64) {
    f.add(id as usize, n);
}

/// Sets a gauge.
pub fn set(f: &Figures, id: Id, v: u64) {
    f.set(id as usize, v);
}

pub fn get(f: &Figures, id: Id) -> u64 {
    f.get(id as usize)
}

/// Everything, in Prometheus text format, from one reading.
pub fn prometheus(f: &Figures) -> String {
    render(EXPORTED, &f.read())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_names_are_unique_and_prefixed() {
        let mut names: Vec<&str> = EXPORTED.iter().map(|e| e.name).collect();
        let before = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(before, names.len(), "two figures share a name");
        for e in EXPORTED {
            assert!(
                e.name.starts_with("control_"),
                "{} would collide with another service's figure in one Prometheus instance",
                e.name
            );
        }
    }

    /// A counter served as a gauge makes `rate()` and `increase()` quietly
    /// wrong, which is the kind of mistake nobody finds from a dashboard.
    #[test]
    fn a_total_is_a_counter_and_a_counter_is_a_total() {
        use modelling::metrics::Kind;
        for e in EXPORTED {
            assert_eq!(
                e.name.ends_with("_total"),
                matches!(e.kind, Kind::Counter),
                "{} is named one way and typed the other",
                e.name
            );
        }
    }

    #[test]
    fn an_id_indexes_its_own_entry() {
        assert_eq!(
            EXPORTED[Id::WritesRefused as usize].name,
            "control_writes_refused_total"
        );
        assert_eq!(
            EXPORTED[Id::GatewaysBehind as usize].name,
            "control_gateways_behind"
        );
    }

    #[test]
    fn the_rendering_carries_every_figure_with_its_type() {
        let f = Figures::new();
        inc(&f, Id::WritesAccepted);
        add(&f, Id::ReachabilityWarnings, 4);
        set(&f, Id::DraftsOutstanding, 7);
        let text = prometheus(&f);

        for e in EXPORTED {
            assert!(
                text.contains(&format!("# HELP {} ", e.name)),
                "{} has no HELP line",
                e.name
            );
        }
        assert!(text.contains("# TYPE control_writes_accepted_total counter"));
        assert!(text.contains("# TYPE control_drafts_outstanding gauge"));
        assert!(text.contains("\ncontrol_writes_accepted_total 1\n"));
        assert!(text.contains("\ncontrol_reachability_warnings_total 4\n"));
        assert!(text.contains("\ncontrol_drafts_outstanding 7\n"));
        assert!(
            text.contains("\ncontrol_writes_refused_total 0\n"),
            "a figure nothing has touched must still be exported, or an alert \
             on it never fires until the first failure: {text}"
        );
    }
}
