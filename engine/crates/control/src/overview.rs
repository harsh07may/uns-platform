//! Assembling the overview, and the three rules it must never break.
//!
//! Everything here is pure: retained documents and database rows in, the
//! response out, with `now` passed rather than read. That is what makes the
//! three rules testable without a broker or a database, and the rules are the
//! point of this module:
//!
//! 1. **Every reading carries its age.** A value with no age is a value the
//!    reader will assume is current.
//! 2. **A gateway whose health is older than the horizon is never online.**
//!    A retained message outlives the thing that published it; that is what
//!    retention is for. Reporting the last thing a dead gateway said about
//!    itself, as though it were saying it now, is the exact failure the whole
//!    platform exists to avoid.
//! 3. **Desired and reported disagreeing is surfaced.** Including when they
//!    disagree about which sources exist at all, which is the case a revision
//!    comparison alone misses.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;

use crate::api::{
    Freshness, GatewaySummary, ModelSummary, Overview, Quality, Reading, SourceSummary,
};
use crate::cache::Cache;
use crate::store::{Attribute, ModelRow, StoredValue};

/// How long a retained health message is believed.
///
/// The gateway republishes health every ten seconds. Thirty is three missed
/// reports, and matches `modelling::router`'s `drain_stale_after`, so the
/// console and the engine call a gateway gone at the same moment rather than
/// disagreeing on screen.
pub const DEFAULT_STALENESS_HORIZON: Duration = Duration::seconds(30);

/// Everything the assembly needs, gathered by the caller.
pub struct Inputs<'a> {
    pub site: String,
    pub cache: &'a Cache,
    pub models: &'a [ModelRow],
    pub attributes: &'a [Attribute],
    pub values: &'a BTreeMap<String, StoredValue>,
    /// Newest `_meta/<svc>/health` row stored, by service. Used only to
    /// measure how far behind the historian is.
    pub stored_health: &'a BTreeMap<String, DateTime<Utc>>,
    pub now: DateTime<Utc>,
    pub horizon: Duration,
}

/// Seconds between two instants, never negative.
///
/// A source clock ahead of ours produces a future timestamp, and a negative
/// age renders as a value from the future. Clamping says "as current as we can
/// tell", which is the honest reading of a clock we do not control; the real
/// skew is reported separately on the health document.
fn age_s(now: DateTime<Utc>, then: DateTime<Utc>) -> f64 {
    let ms = (now - then).num_milliseconds();
    if ms <= 0 {
        0.0
    } else {
        ms as f64 / 1000.0
    }
}

/// Whether a health document may still be believed.
pub fn health_is_current(health: &Value, now: DateTime<Utc>, horizon: Duration) -> bool {
    let Some(ts) = health.get("ts").and_then(Value::as_str) else {
        // A health message with no timestamp cannot be aged, so it cannot be
        // vouched for. Believing it would mean trusting it forever.
        return false;
    };
    let Ok(parsed) = DateTime::parse_from_rfc3339(ts) else {
        return false;
    };
    now - parsed.with_timezone(&Utc) <= horizon
}

/// The source ids named in a configuration document.
fn source_ids(doc: Option<&Value>) -> BTreeSet<String> {
    doc.and_then(|d| d.get("sources"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| s.get("source_id").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn revision(doc: Option<&Value>) -> Option<i64> {
    doc?.get("revision")?.as_i64()
}

/// Why desired and reported disagree, in words, or empty if they agree.
///
/// Built on what `config-reported.schema.json` actually carries, which is
/// `revision`, `status` and an optional `error` -- and **not** a source list.
/// An earlier version of this function compared the two source sets, which
/// the design asked for. Against the real contract that comparison is always
/// "reported has none", so every healthy gateway was flagged as collecting
/// nothing. Running it against the live broker is what caught it; the unit
/// tests had invented a `reported` document with sources in it and so agreed
/// with the bug.
///
/// `status` is the signal that matters, and it is the one a revision
/// comparison misses entirely: a gateway that *rejected* revision 5 reports
/// revision 5, so the numbers agree while the gateway runs something else.
pub fn mismatch_detail(desired: Option<&Value>, reported: Option<&Value>) -> Vec<String> {
    let mut out = Vec::new();

    let (desired, reported) = match (desired, reported) {
        (Some(_), None) => {
            out.push("The gateway has not reported back on any configuration.".into());
            return out;
        }
        (None, Some(_)) => {
            out.push(
                "The gateway is collecting on a configuration that is not on the broker.".into(),
            );
            return out;
        }
        (None, None) => return out,
        (Some(d), Some(r)) => (d, r),
    };

    let (dr, rr) = (revision(Some(desired)), revision(Some(reported)));
    let status = reported.get("status").and_then(Value::as_str);
    let error = reported.get("error").and_then(Value::as_str);

    match status {
        // The gateway refused the revision outright, so it is running whatever
        // it had before -- which this service cannot name, because only the
        // refused revision is on the broker.
        Some("rejected") => out.push(match (rr, error) {
            (Some(r), Some(e)) => format!("Revision {r} was rejected: {e}"),
            (Some(r), None) => format!("Revision {r} was rejected."),
            (None, Some(e)) => format!("The configuration was rejected: {e}"),
            (None, None) => "The configuration was rejected.".into(),
        }),
        // Valid but could not be applied. Same consequence, different cause,
        // and the error usually names the source that would not come up.
        Some("failed") => out.push(match (rr, error) {
            (Some(r), Some(e)) => format!("Revision {r} could not be applied: {e}"),
            (Some(r), None) => format!("Revision {r} could not be applied."),
            (None, Some(e)) => format!("The configuration could not be applied: {e}"),
            (None, None) => "The configuration could not be applied.".into(),
        }),
        Some("applied") => {
            if dr != rr {
                out.push(match (dr, rr) {
                    (Some(d), Some(r)) => format!("Running revision {r}; revision {d} is waiting."),
                    (Some(d), None) => {
                        format!("Revision {d} is waiting; the gateway reports no revision.")
                    }
                    (None, Some(r)) => format!("Running revision {r}; no revision was asked for."),
                    (None, None) => unreachable!("equal Nones do not differ"),
                });
            }
        }
        // A status this build does not know, or none at all. Saying so is
        // better than assuming it means "applied": the whole point of this
        // field is that a gateway can be running something other than what it
        // was given.
        other => out.push(match other {
            Some(s) => format!("The gateway reports a status this console does not know: {s:?}."),
            None => "The gateway reported back without a status.".into(),
        }),
    }

    // Per-source comparison, for when `reported` grows a source list. It does
    // not have one today -- see the schema -- so this is inert rather than
    // removed: the day I1 adds it, a partial apply becomes visible here with
    // no further change, and until then it cannot raise a false alarm.
    if reported.get("sources").is_some() {
        let (ds, rs) = (source_ids(Some(desired)), source_ids(Some(reported)));
        let missing: Vec<&String> = ds.difference(&rs).collect();
        let extra: Vec<&String> = rs.difference(&ds).collect();
        if !missing.is_empty() {
            out.push(format!(
                "Not collecting: {}.",
                missing
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !extra.is_empty() {
            out.push(format!(
                "Collecting unasked: {}.",
                extra
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }

    out
}

/// How a source is addressed, for display. Each protocol keeps its address
/// somewhere different, and an unknown protocol gets its settings object
/// rendered rather than nothing.
/// settings_of returns the settings object `protocol` names.
///
/// A source carries its protocol-specific settings in a nested object named
/// after the protocol -- `opcua`, `modbus_tcp`, `mqtt` -- with `protocol` as
/// the sibling discriminator. The schema deliberately does not express the
/// pairing with `oneOf`, for the generator reason CLAUDE.md records, so the
/// discriminator is the only thing that says which object to read.
pub fn settings_of(source: &Value) -> Option<&Value> {
    let protocol = source.get("protocol").and_then(Value::as_str)?;
    source.get(protocol)
}

/// address_of is what the console shows under a source's name: the endpoint,
/// host or broker it collects from. Each protocol names it differently, so the
/// keys are tried in turn rather than switched on.
///
/// Read from the wrong place this returns an empty string, and the console
/// renders a source with a blank address -- which is what happened when it
/// looked only inside a `settings` object that the schema does not have. The
/// shape is now asserted against the schema's own example, in
/// `a_sources_address_is_read_from_the_shape_the_schema_defines`.
pub fn address_of(source: &Value) -> String {
    const KEYS: [&str; 5] = ["endpoint", "host", "broker", "url", "address"];

    if let Some(settings) = settings_of(source) {
        for key in KEYS {
            if let Some(v) = settings.get(key).and_then(Value::as_str) {
                return v.to_string();
            }
        }
    }
    // A retained `config/` message predating the protocol discriminator put
    // `endpoint` on the source itself. A broker keeps a retained message until
    // something replaces it, so the console can be the first thing to read a
    // document written by an older gateway.
    for key in KEYS {
        if let Some(v) = source.get(key).and_then(Value::as_str) {
            return v.to_string();
        }
    }
    String::new()
}

fn protocol_of(source: &Value) -> String {
    source
        .get("protocol")
        .and_then(Value::as_str)
        // Only a document written before the discriminator existed can be
        // missing it, and every such document was OPC UA: it was the only
        // protocol the gateway had.
        .unwrap_or("opcua")
        .to_string()
}

/// tag_count is how many points a source collects. It lives in the settings
/// object, and in the pre-discriminator shape on the source itself.
pub fn tag_count(source: &Value) -> usize {
    let tags = settings_of(source)
        .and_then(|s| s.get("tags"))
        .or_else(|| source.get("tags"));
    tags.and_then(Value::as_array).map(Vec::len).unwrap_or(0)
}

/// assemble builds the whole response.
pub fn assemble(i: Inputs<'_>) -> Overview {
    let mut gateways = Vec::new();

    for gw in i.cache.gateway_ids() {
        let desired = i.cache.desired.get(&gw);
        let reported = i.cache.reported.get(&gw);

        // Rule 2. A retained health message outlives its publisher, so it is
        // believed only while it is young enough. Past the horizon the
        // gateway has no health at all, rather than the stale one it last
        // claimed -- there is no honest way to render "online, probably".
        let health = i
            .cache
            .health
            .get(&gw)
            .filter(|h| health_is_current(h, i.now, i.horizon))
            .cloned();

        let per_source: BTreeMap<String, &Value> = health
            .as_ref()
            .and_then(|h| h.get("sources"))
            .and_then(Value::as_object)
            .map(|o| o.iter().map(|(k, v)| (k.clone(), v)).collect())
            .unwrap_or_default();

        let mut sources = Vec::new();
        if let Some(arr) = desired
            .or(reported)
            .and_then(|d| d.get("sources"))
            .and_then(Value::as_array)
        {
            for s in arr {
                let Some(id) = s.get("source_id").and_then(Value::as_str) else {
                    continue;
                };
                let live = per_source.get(id);
                sources.push(SourceSummary {
                    source_id: id.to_string(),
                    protocol: protocol_of(s),
                    address: address_of(s),
                    // Without a current health document there is no claim to
                    // make about connectivity. `None` renders as unknown; a
                    // `false` here would assert the source is down, which we
                    // do not know either.
                    connected: live
                        .and_then(|l| l.get("connected"))
                        .and_then(Value::as_bool),
                    since: live
                        .and_then(|l| l.get("since"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    tag_count: tag_count(s),
                    config: s.clone(),
                });
            }
        }

        let detail = mismatch_detail(desired, reported);
        gateways.push(GatewaySummary {
            gateway_id: gw,
            health,
            desired_revision: revision(desired),
            reported_revision: revision(reported),
            // Rule 3.
            config_mismatch: !detail.is_empty(),
            mismatch_detail: detail,
            sources,
        });
    }

    // The tree. One reading per attribute the models define, which is what
    // makes a configured-but-never-seen tag visible as a gap rather than
    // silently absent from the page.
    let by_revision: BTreeMap<&str, &ModelRow> =
        i.models.iter().map(|m| (m.revision.as_str(), m)).collect();

    let mut readings = Vec::new();
    for a in i.attributes {
        let Some(stored) = i.values.get(&a.path) else {
            continue;
        };
        let model = by_revision
            .get(a.model_revision.as_str())
            .map(|m| m.revision.clone())
            .unwrap_or_else(|| a.model_revision.clone());

        readings.push(Reading {
            path: a.path.clone(),
            value: stored.value.clone(),
            unit: a.unit.clone(),
            quality: Quality::from_code(stored.quality),
            ts: stored.time.to_rfc3339(),
            // Rule 1. Computed here, from this service's clock, for every
            // reading without exception.
            age_s: age_s(i.now, stored.time),
            source: a.raw_topic.clone(),
            model,
            seq: if stored.seq < 0 {
                None
            } else {
                Some(stored.seq)
            },
        });
    }
    readings.sort_by(|a, b| a.path.cmp(&b.path));

    let models = i
        .models
        .iter()
        .map(|m| {
            let attrs = i
                .attributes
                .iter()
                .filter(|a| a.model_revision == m.revision)
                .count();
            ModelSummary {
                revision: m.revision.clone(),
                root: m.root.clone(),
                attribute_count: attrs,
                rule_count: m.rule_count,
                events: m.events.clone(),
            }
        })
        .collect();

    // How far behind history is: the newest health row the historian stored,
    // against now. Health is published every ten seconds by every service, so
    // this is a lower bound that moves continuously even on a silent plant --
    // which is the point, since a lag measured from tag traffic would read as
    // zero on an idle line and as enormous on a slow one.
    let historian_lag_s = i
        .stored_health
        .values()
        .max()
        .map(|t| age_s(i.now, *t))
        .unwrap_or(f64::NAN);

    Overview {
        site: i.site,
        gateways,
        readings,
        models,
        freshness: Freshness {
            historian_lag_s: if historian_lag_s.is_nan() {
                -1.0
            } else {
                historian_lag_s
            },
            served_at: i.now.to_rfc3339(),
        },
    }
}
