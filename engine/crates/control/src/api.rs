//! The read API's response shapes.
//!
//! These mirror `web/src/types/api.ts` field for field. That file is written
//! by hand rather than generated, for the reason recorded in `CLAUDE.md`: no
//! generator in this repository can express a discriminated union, and the
//! source variants need one. So the two are held together by a test that
//! round-trips this module's JSON through the console's own type, not by a
//! generator -- see `tests/shapes.rs`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Quality as the UI names it. Stored as 0/1/2; served as words, because a
/// console that shows `2` has pushed its decoding onto the reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Good,
    Stale,
    Bad,
}

impl Quality {
    /// The stored codes, from `deploy/timescale/init.sql`. Anything else is a
    /// row this build does not understand, and `Bad` is the safe reading of
    /// it: a value we cannot vouch for must not show a green lamp.
    pub fn from_code(code: i16) -> Self {
        match code {
            0 => Quality::Good,
            1 => Quality::Stale,
            _ => Quality::Bad,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Reading {
    pub path: String,
    pub value: Value,
    pub unit: Option<String>,
    pub quality: Quality,
    /// Event time, as the envelope carried it.
    pub ts: String,
    /// Seconds between that event time and the moment this response was built.
    ///
    /// Served rather than left to the browser on purpose. The console would
    /// otherwise subtract the reading's timestamp from the viewer's own clock,
    /// so a laptop a minute out would show every tag a minute stale, or a
    /// minute in the future. The age is a fact about the data; only this
    /// service knows it.
    pub age_s: f64,
    /// The raw topic this was derived from. Lineage.
    pub source: String,
    pub model: String,
    pub seq: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourceSummary {
    pub source_id: String,
    pub protocol: String,
    /// Where it collects from, rendered for display.
    pub address: String,
    pub connected: Option<bool>,
    pub since: Option<String>,
    pub tag_count: usize,
    /// The source as configured, for the detail panel. Passed through from
    /// `config/<gw>/desired` rather than re-typed, so a protocol this build
    /// does not know still reaches the UI intact.
    pub config: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GatewaySummary {
    pub gateway_id: String,
    /// From retained `_meta/<gw>/health`, so this is current, not stored.
    /// `None` once it is older than the staleness horizon: see
    /// `overview::assemble`.
    pub health: Option<Value>,
    pub desired_revision: Option<i64>,
    pub reported_revision: Option<i64>,
    /// `desired` and `reported` disagree, or the two disagree about which
    /// sources exist at all.
    pub config_mismatch: bool,
    /// Why they disagree, in words the console can show. Empty when they do not.
    pub mismatch_detail: Vec<String>,
    pub sources: Vec<SourceSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelSummary {
    pub revision: String,
    pub root: String,
    pub attribute_count: usize,
    pub rule_count: usize,
    pub events: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Freshness {
    /// How far behind the newest stored health row is from the retained one.
    pub historian_lag_s: f64,
    pub served_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Overview {
    pub site: String,
    pub gateways: Vec<GatewaySummary>,
    pub readings: Vec<Reading>,
    pub models: Vec<ModelSummary>,
    pub freshness: Freshness,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stored quality codes are 0, 1, 2. A code this build has never seen
    /// must not read as good: the lamp it lights is a claim about a plant.
    #[test]
    fn an_unknown_quality_code_reads_as_bad() {
        assert_eq!(Quality::from_code(0), Quality::Good);
        assert_eq!(Quality::from_code(1), Quality::Stale);
        assert_eq!(Quality::from_code(2), Quality::Bad);
        for unknown in [3_i16, 7, -1, i16::MAX, i16::MIN] {
            assert_eq!(
                Quality::from_code(unknown),
                Quality::Bad,
                "quality code {unknown} is not one this build knows, and it \
                 was not read as bad; an unrecognised code showing a good \
                 lamp is the console vouching for a value it cannot read",
            );
        }
    }

    /// The console switches on these exact strings.
    #[test]
    fn quality_serialises_as_the_words_the_console_switches_on() {
        let json = serde_json::to_string(&[Quality::Good, Quality::Stale, Quality::Bad]).unwrap();
        assert_eq!(json, r#"["good","stale","bad"]"#);
    }
}
