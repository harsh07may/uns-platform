//! Reading from Postgres. Nothing here writes.
//!
//! Three questions, and nothing else: what the models define, what the newest
//! stored value is for each of their paths, and how far behind the historian
//! is. Gateway configuration is not among them: `connections` holds what it is
//! made from, and `cache` what each gateway was last sent.
//!
//! **The overview is about what is running**, so both model queries here are
//! restricted to active revisions. A draft is stored in the same tables, and
//! including one would put a second tree in the console -- on the same paths,
//! since a draft of a line shares its root -- with no value ever arriving on
//! it, because the engine is not running it. The lifecycle is served
//! separately, by `GET /v1/lines`, where the state of each revision is the
//! point rather than a detail.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde_json::Value;
use tokio_postgres::Client;

use crate::api::Quality;

/// One model, as the console lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelRow {
    pub revision: String,
    pub root: String,
    pub rule_count: usize,
    pub events: Vec<String>,
}

/// One attribute: a node of the tree, with its unit and its lineage.
#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    pub model_revision: String,
    pub path: String,
    pub raw_topic: String,
    pub unit: Option<String>,
}

/// The newest stored sample for one topic.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredValue {
    pub value: Value,
    pub quality: i16,
    pub time: DateTime<Utc>,
    pub seq: i64,
}

/// Rebuilds a JSON value from the three stored columns.
///
/// The columns are a pair plus a fallback, not alternatives:
/// `num_i64` is the exact integer where the type is integral, `num` the
/// approximate double present for every numeric sample, and `txt` carries
/// strings -- including a UInt64 above `i64::MAX`, which is stored as an exact
/// decimal string because it fits neither numeric column. Reading `num` first
/// would silently round an Int64 counter above 2^53, which is the whole reason
/// `num_i64` exists. See docs/decisions/0001-large-integer-tag-values.md.
pub fn value_from_columns(num: Option<f64>, num_i64: Option<i64>, txt: Option<String>) -> Value {
    if let Some(i) = num_i64 {
        return Value::from(i);
    }
    if let Some(t) = txt {
        // Booleans are stored as text by the historian's literal decoding.
        return match t.as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => Value::String(t),
        };
    }
    match num {
        Some(f) => serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number),
        None => Value::Null,
    }
}

pub async fn models(client: &Client) -> Result<Vec<ModelRow>, tokio_postgres::Error> {
    let rows = client
        .query(
            "SELECT m.revision,
                    m.root,
                    count(r.id)                                   AS rule_count,
                    coalesce(array_agg(DISTINCT r.event)
                             FILTER (WHERE r.event IS NOT NULL), '{}') AS events
               FROM models m
               LEFT JOIN model_rules r ON r.model_revision = m.revision
              WHERE m.state = 'active'
              GROUP BY m.revision, m.root
              ORDER BY m.revision",
            &[],
        )
        .await?;

    Ok(rows
        .iter()
        .map(|r| ModelRow {
            revision: r.get("revision"),
            root: r.get("root"),
            rule_count: r.get::<_, i64>("rule_count") as usize,
            events: r.get("events"),
        })
        .collect())
}

pub async fn attributes(client: &Client) -> Result<Vec<Attribute>, tokio_postgres::Error> {
    let rows = client
        .query(
            "SELECT a.model_revision, a.path, a.raw_topic, a.unit
               FROM model_attributes a
               JOIN models m ON m.revision = a.model_revision
              WHERE m.state = 'active'
              ORDER BY a.model_revision, a.path",
            &[],
        )
        .await?;

    Ok(rows
        .iter()
        .map(|r| Attribute {
            model_revision: r.get("model_revision"),
            path: r.get("path"),
            raw_topic: r.get("raw_topic"),
            unit: r.get("unit"),
        })
        .collect())
}

/// The newest stored sample for each UNS topic.
///
/// `DISTINCT ON` over `(topic_id)` ordered by time then seq: the seq tiebreak
/// is what makes a correction win over the value it corrects. Two samples can
/// share an event time -- that is what `seq` exists for -- and ordering by
/// time alone would pick between them arbitrarily, so a corrected value could
/// show the superseded reading at random.
pub async fn newest_values(
    client: &Client,
) -> Result<BTreeMap<String, StoredValue>, tokio_postgres::Error> {
    let rows = client
        .query(
            "SELECT DISTINCT ON (s.topic_id)
                    t.topic, s.num, s.num_i64, s.txt, s.quality, s.time, s.seq
               FROM samples s
               JOIN topics t ON t.id = s.topic_id
              WHERE t.kind = 'uns'
              ORDER BY s.topic_id, s.time DESC, s.seq DESC",
            &[],
        )
        .await?;

    Ok(rows
        .iter()
        .map(|r| {
            (
                r.get::<_, String>("topic"),
                StoredValue {
                    value: value_from_columns(r.get("num"), r.get("num_i64"), r.get("txt")),
                    quality: r.get("quality"),
                    time: r.get("time"),
                    seq: r.get("seq"),
                },
            )
        })
        .collect())
}

/// Newest stored health row per service, for the historian-lag measurement.
///
/// Two layers keep metrics topics out, and they mask each other: the `LIKE`
/// narrows at the database, and the `strip_prefix`/`strip_suffix` pair below
/// is what actually decides. Loosening either one alone changes nothing
/// observable, which `tests/postgres.rs` records -- so read the `LIKE` as an
/// index-friendly narrowing, not as the guard. The escaped `\_` matters only
/// in that it makes the pattern mean what it reads as: unescaped, `_` is a
/// single-character wildcard.
pub async fn stored_health(
    client: &Client,
) -> Result<BTreeMap<String, DateTime<Utc>>, tokio_postgres::Error> {
    let rows = client
        .query(
            "SELECT t.topic, max(s.time) AS newest
               FROM samples s
               JOIN topics t ON t.id = s.topic_id
              WHERE t.kind = 'meta' AND t.topic LIKE '\\_meta/%/health'
              GROUP BY t.topic",
            &[],
        )
        .await?;

    Ok(rows
        .iter()
        .filter_map(|r| {
            let topic: String = r.get("topic");
            let svc = topic
                .strip_prefix("_meta/")
                .and_then(|r| r.strip_suffix("/health"))?;
            Some((svc.to_string(), r.get("newest")))
        })
        .collect())
}

/// How many model revisions are sitting in the draft state.
///
/// A gauge for `/metrics`, counted when asked. Drafts accumulate when a
/// console writes them and nobody activates them, which is invisible from
/// anywhere else: the engine runs only active revisions, so a hundred
/// abandoned drafts change nothing an operator would otherwise notice.
pub async fn draft_count(client: &Client) -> Result<u64, tokio_postgres::Error> {
    let row = client
        .query_one(
            "SELECT count(*) AS n FROM models WHERE state = 'draft'",
            &[],
        )
        .await?;
    let n: i64 = row.get("n");
    Ok(n.max(0) as u64)
}

/// One point of history.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Point {
    pub ts: String,
    pub value: Value,
    /// The same word the overview serves, not the stored code.
    ///
    /// The mapping from 0/1/2 lives in `Quality::from_code` and nowhere else.
    /// Serving the code here would have the console re-implement it, and a
    /// console whose idea of "stale" drifted from the service's would show a
    /// green lamp on a value the service had already given up on.
    pub quality: Quality,
    pub seq: Option<i64>,
    /// The unit it was stored with; `None` when there was none, and for
    /// everything stored before units were.
    pub unit: Option<String>,
}

/// History for one topic, oldest first, bounded.
pub async fn history(
    client: &Client,
    topic: &str,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<Point>, tokio_postgres::Error> {
    // Newest `limit` rows in the window, then flipped to oldest-first. Taking
    // the oldest instead would hand back the start of a long window and call
    // it the history, hiding everything recent -- the opposite of useful.
    let rows = client
        .query(
            "SELECT * FROM (
                 SELECT s.time, s.num, s.num_i64, s.txt, s.quality, s.seq, s.unit
                   FROM samples s
                   JOIN topics t ON t.id = s.topic_id
                  WHERE t.topic = $1 AND s.time >= $2 AND s.time <= $3
                  ORDER BY s.time DESC, s.seq DESC
                  LIMIT $4
             ) newest ORDER BY time ASC, seq ASC",
            &[&topic, &from, &to, &limit],
        )
        .await?;

    Ok(rows
        .iter()
        .map(|r| {
            let seq: i64 = r.get("seq");
            Point {
                ts: r.get::<_, DateTime<Utc>>("time").to_rfc3339(),
                value: value_from_columns(r.get("num"), r.get("num_i64"), r.get("txt")),
                quality: Quality::from_code(r.get("quality")),
                seq: if seq < 0 { None } else { Some(seq) },
                unit: r.get("unit"),
            }
        })
        .collect())
}

/// One hour of a numeric topic, from the summary the historian keeps.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Hour {
    pub hour: DateTime<Utc>,
    pub unit: Option<String>,
    /// How many good readings the rest is made from.
    pub readings: i64,
    pub min: f64,
    pub max: f64,
    /// Of the readings, each counting once, however long it held.
    pub average: f64,
    pub first: f64,
    pub last: f64,
}

/// A topic hour by hour, oldest first: the newest `limit` of them, as in
/// [`history`]. An hour counts when it starts within the window.
pub async fn hourly(
    client: &Client,
    topic: &str,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<Hour>, tokio_postgres::Error> {
    let rows = client
        .query(
            "SELECT * FROM (
                 SELECT h.hour, h.unit, h.readings, h.min, h.max, h.average, h.first, h.last
                   FROM samples_hourly h
                   JOIN topics t ON t.id = h.topic_id
                  WHERE t.topic = $1 AND h.hour >= $2 AND h.hour <= $3
                  ORDER BY h.hour DESC, h.unit
                  LIMIT $4
             ) newest ORDER BY hour ASC, unit",
            &[&topic, &from, &to, &limit],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| Hour {
            hour: r.get("hour"),
            unit: r.get("unit"),
            readings: r.get("readings"),
            min: r.get("min"),
            max: r.get("max"),
            average: r.get("average"),
            first: r.get("first"),
            last: r.get("last"),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The reason `num_i64` exists. An Int64 counter above 2^53 has no exact
    /// double, so reading `num` first would hand back a different number than
    /// the plant reported -- silently, and only for the largest counters.
    #[test]
    fn an_exact_integer_is_preferred_over_the_approximate_double() {
        let exact = 9_007_199_254_740_993_i64;
        let approx = exact as f64; // 9007199254740992.0
        assert_ne!(exact as f64 as i64, exact, "the premise: the double lies");

        assert_eq!(
            value_from_columns(Some(approx), Some(exact), None),
            json!(exact),
            "num_i64 holds the value the plant reported; num is the lossy \
             copy kept for charting, and must never win"
        );
    }

    /// A UInt64 above i64::MAX fits neither numeric column and is stored as an
    /// exact decimal string. It must come back as that string, not as the
    /// double beside it.
    #[test]
    fn a_uint64_above_the_signed_range_comes_back_as_its_exact_string() {
        let huge = "18446744073709551615";
        assert_eq!(
            value_from_columns(Some(1.8446744073709552e19), None, Some(huge.into())),
            json!(huge)
        );
    }

    #[test]
    fn booleans_stored_as_text_come_back_as_booleans() {
        assert_eq!(
            value_from_columns(None, None, Some("true".into())),
            json!(true)
        );
        assert_eq!(
            value_from_columns(None, None, Some("false".into())),
            json!(false)
        );
        assert_eq!(
            value_from_columns(None, None, Some("running".into())),
            json!("running")
        );
    }

    /// The console reads `quality` and renders a lamp from it. Serving the
    /// stored 0/1/2 here would make the console re-implement the mapping, and
    /// a console whose idea of "stale" drifted from the service's would put a
    /// green lamp on a value the service had already given up on.
    #[test]
    fn a_history_point_carries_the_quality_word_rather_than_the_stored_code() {
        let point = Point {
            ts: "2026-12-09T17:00:00+00:00".into(),
            value: json!(4957.5),
            quality: Quality::Stale,
            seq: Some(16),
            unit: Some("bar".into()),
        };
        let wire = serde_json::to_value(&point).unwrap();
        assert_eq!(wire["quality"], json!("stale"));
        assert!(
            !wire["quality"].is_number(),
            "a code on the wire is the console's problem to decode, twice"
        );
    }

    #[test]
    fn a_real_comes_back_as_its_double_and_nothing_comes_back_as_null() {
        assert_eq!(value_from_columns(Some(0.5), None, None), json!(0.5));
        assert_eq!(value_from_columns(None, None, None), Value::Null);
        // NaN has no JSON representation; null is the honest rendering.
        assert_eq!(value_from_columns(Some(f64::NAN), None, None), Value::Null);
    }
}
