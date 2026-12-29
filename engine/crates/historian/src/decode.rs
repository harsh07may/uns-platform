//! Turning MQTT messages into rows.
//!
//! The historian stores whatever the broker carries, so the first job is to
//! tell the topic namespaces apart, and the second is to read each payload
//! according to its contract.

use std::sync::OnceLock;

use chrono::{DateTime, Utc};
use serde_json::Value;
use thiserror::Error;

/// Quality codes as stored: good 0, stale 1, bad 2.
const QUALITY_GOOD: i16 = 0;
const QUALITY_STALE: i16 = 1;
const QUALITY_BAD: i16 = 2;

/// Rows that are not raw carry no sequence number, and the dedup index needs a
/// value, so they share this one.
pub const NO_SEQ: i64 = -1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopicKind {
    Raw,
    Uns,
    MetaHealth,
    MetaMetrics,
    /// Carried on the broker but not history: configuration.
    Ignore,
}

/// A single stored value.
///
/// `num` and `num_i64` are a pair, not alternatives. `num` is the approximate
/// double populated for every numeric sample, so charting and aggregation work
/// for all tags without knowing the declared type. `num_i64` is the exact
/// value for integral types, which a double cannot hold above 2^53: an Int64
/// counter at 9007199254740993 would read back as 9007199254740992. A UInt64
/// above i64::MAX fits neither, and is stored as an exact decimal string in
/// `txt`. See docs/decisions/0001-large-integer-tag-values.md.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub topic: String,
    pub kind: &'static str,
    pub time: DateTime<Utc>,
    pub num: Option<f64>,
    pub num_i64: Option<i64>,
    pub txt: Option<String>,
    pub quality: i16,
    pub seq: i64,
    /// What the line said the value was measured in at the time. A raw value
    /// has none: a device does not say.
    pub unit: Option<String>,
}

#[derive(Debug, Error)]
pub enum DecodeError {
    #[error("payload is not JSON: {0}")]
    NotJson(#[from] serde_json::Error),
    #[error("payload does not match the {schema} schema: {detail}")]
    Schema {
        schema: &'static str,
        detail: String,
    },
    #[error("field {field} is missing or not a {want}")]
    Field {
        field: &'static str,
        want: &'static str,
    },
    #[error("timestamp {0:?} is not an RFC 3339 date-time")]
    Timestamp(String),
}

/// classify decides which namespace a topic belongs to.
pub fn classify(topic: &str) -> TopicKind {
    if topic.starts_with("raw/") {
        return TopicKind::Raw;
    }
    if topic.starts_with("config/") {
        return TopicKind::Ignore;
    }
    // Discovery, like configuration, is control traffic rather than history.
    // This subscription is `#`, so a browse arrives here, and without this
    // line it would fall through to the UNS branch below and be counted as a
    // malformed UNS envelope -- one decode error per browse, for a message
    // that was never history. Nothing is lost by dropping it: what a browse
    // found is recorded in `control_audit`, which keeps the document as the
    // gateway answered it.
    if topic.starts_with("discover/") {
        return TopicKind::Ignore;
    }
    // Who has to be told of an alarm. The alarms service stores alarms itself.
    if topic.starts_with("_alarm/") {
        return TopicKind::Ignore;
    }
    if let Some(rest) = topic.strip_prefix("_meta/") {
        // _meta/<service>/health and _meta/<service>/metrics.
        return match rest.split_once('/') {
            Some((_, "health")) => TopicKind::MetaHealth,
            Some((_, "metrics")) => TopicKind::MetaMetrics,
            _ => TopicKind::Ignore,
        };
    }
    TopicKind::Uns
}

/// decode turns one message into the rows it should store. A topic that is not
/// history yields none.
///
/// An empty payload yields none either. In MQTT a zero-length retained publish
/// is how a retained message is cleared, and every subscriber sees it: reading
/// that as a malformed payload counted thousands of decode errors for what is
/// really an instruction to the broker, not data.
pub fn decode(topic: &str, payload: &[u8]) -> Result<Vec<Row>, DecodeError> {
    if payload.is_empty() {
        return Ok(Vec::new());
    }
    match classify(topic) {
        TopicKind::Ignore => Ok(Vec::new()),
        TopicKind::Raw => decode_raw(topic, payload),
        TopicKind::Uns => decode_uns(topic, payload),
        TopicKind::MetaHealth => decode_health(topic, payload),
        TopicKind::MetaMetrics => decode_metrics(topic, payload),
    }
}

fn decode_raw(topic: &str, payload: &[u8]) -> Result<Vec<Row>, DecodeError> {
    let doc: Value = serde_json::from_slice(payload)?;
    validate("raw-envelope", &doc)?;

    let declared = doc
        .get("type")
        .and_then(Value::as_str)
        .ok_or(DecodeError::Field {
            field: "type",
            want: "string",
        })?;

    let (num, num_i64, txt) = value_by_type(doc.get("value").unwrap_or(&Value::Null), declared);

    Ok(vec![Row {
        topic: topic.to_string(),
        kind: "raw",
        time: timestamp(&doc, "ts")?,
        num,
        num_i64,
        txt,
        quality: quality(&doc)?,
        seq: doc
            .get("seq")
            .and_then(Value::as_i64)
            .ok_or(DecodeError::Field {
                field: "seq",
                want: "integer",
            })?,
        unit: None,
    }])
}

fn decode_uns(topic: &str, payload: &[u8]) -> Result<Vec<Row>, DecodeError> {
    let doc: Value = serde_json::from_slice(payload)?;
    validate("uns-envelope", &doc)?;

    let (num, num_i64, txt) = value_by_literal(doc.get("value").unwrap_or(&Value::Null));

    Ok(vec![Row {
        topic: topic.to_string(),
        kind: "uns",
        time: timestamp(&doc, "ts")?,
        num,
        num_i64,
        txt,
        quality: quality(&doc)?,
        // Optional on the envelope: Plan 1 publishers never set it.
        seq: doc.get("seq").and_then(Value::as_i64).unwrap_or(NO_SEQ),
        unit: doc.get("unit").and_then(Value::as_str).map(str::to_string),
    }])
}

fn decode_health(topic: &str, payload: &[u8]) -> Result<Vec<Row>, DecodeError> {
    let doc: Value = serde_json::from_slice(payload)?;
    validate("health", &doc)?;

    let status = doc
        .get("status")
        .and_then(Value::as_str)
        .ok_or(DecodeError::Field {
            field: "status",
            want: "string",
        })?;

    Ok(vec![Row {
        topic: topic.to_string(),
        kind: "meta",
        time: timestamp(&doc, "ts")?,
        num: None,
        num_i64: None,
        txt: Some(status.to_string()),
        // Health is a statement about a service, not a measured value, so it
        // is always stored as good.
        quality: QUALITY_GOOD,
        seq: NO_SEQ,
        unit: None,
    }])
}

/// Metrics become one row per entry, under a topic suffixed with the metric
/// name, so each metric has its own history to chart.
fn decode_metrics(topic: &str, payload: &[u8]) -> Result<Vec<Row>, DecodeError> {
    let doc: Value = serde_json::from_slice(payload)?;
    validate("metrics", &doc)?;

    let time = timestamp(&doc, "ts")?;
    let values = doc
        .get("values")
        .and_then(Value::as_object)
        .ok_or(DecodeError::Field {
            field: "values",
            want: "object",
        })?;

    let mut rows = Vec::with_capacity(values.len());
    for (name, value) in values {
        let (num, num_i64, txt) = value_by_literal(value);
        rows.push(Row {
            topic: format!("{topic}/{name}"),
            kind: "meta",
            time,
            num,
            num_i64,
            txt,
            quality: QUALITY_GOOD,
            seq: NO_SEQ,
            unit: None,
        });
    }
    Ok(rows)
}

/// value_by_type reads a raw envelope's value according to the type the source
/// declared, which is what keeps integral values exact.
fn value_by_type(value: &Value, declared: &str) -> (Option<f64>, Option<i64>, Option<String>) {
    let integral = matches!(
        declared,
        "SByte" | "Byte" | "Int16" | "UInt16" | "Int32" | "UInt32" | "Int64" | "UInt64"
    );

    match value {
        Value::Null => (None, None, None),
        Value::Bool(b) => (Some(if *b { 1.0 } else { 0.0 }), None, None),
        Value::String(s) => (None, None, Some(s.clone())),
        Value::Number(n) if integral => {
            // num stays populated as the approximation every numeric query can
            // use; num_i64 carries the exact value when it fits.
            let approx = n.as_f64();
            if let Some(i) = n.as_i64() {
                (approx, Some(i), None)
            } else {
                // A UInt64 above i64::MAX fits neither a double nor a BIGINT,
                // so the exact digits go to txt rather than being rounded away.
                (approx, None, Some(n.to_string()))
            }
        }
        Value::Number(n) => (n.as_f64(), None, None),
        // Arrays and objects have no place in the value union; the gateway
        // publishes those as a bad-quality null, so reaching here means a
        // producer that does not follow the contract.
        _ => (None, None, None),
    }
}

/// value_by_literal reads a value with no declared type, as the UNS envelope
/// and metrics messages carry: an integral literal stays an integer.
fn value_by_literal(value: &Value) -> (Option<f64>, Option<i64>, Option<String>) {
    match value {
        Value::Null => (None, None, None),
        Value::Bool(b) => (Some(if *b { 1.0 } else { 0.0 }), None, None),
        Value::String(s) => (None, None, Some(s.clone())),
        Value::Number(n) => {
            let approx = n.as_f64();
            if n.is_f64() {
                (approx, None, None)
            } else if let Some(i) = n.as_i64() {
                (approx, Some(i), None)
            } else {
                (approx, None, Some(n.to_string()))
            }
        }
        _ => (None, None, None),
    }
}

fn quality(doc: &Value) -> Result<i16, DecodeError> {
    match doc.get("quality").and_then(Value::as_str) {
        Some("good") => Ok(QUALITY_GOOD),
        Some("stale") => Ok(QUALITY_STALE),
        Some("bad") => Ok(QUALITY_BAD),
        _ => Err(DecodeError::Field {
            field: "quality",
            want: "one of good, stale, bad",
        }),
    }
}

fn timestamp(doc: &Value, field: &'static str) -> Result<DateTime<Utc>, DecodeError> {
    let raw = doc
        .get(field)
        .and_then(Value::as_str)
        .ok_or(DecodeError::Field {
            field,
            want: "date-time string",
        })?;
    DateTime::parse_from_rfc3339(raw)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|_| DecodeError::Timestamp(raw.to_string()))
}

// --- schema validation -----------------------------------------------------

// The schemas are embedded rather than read from disk: the historian runs in a
// container with no repository checkout, and a validator that silently found no
// schema would accept anything.
const RAW_ENVELOPE: &str = include_str!("../../../../schemas/raw-envelope.schema.json");
const UNS_ENVELOPE: &str = include_str!("../../../../schemas/uns-envelope.schema.json");
const HEALTH: &str = include_str!("../../../../schemas/health.schema.json");
const METRICS: &str = include_str!("../../../../schemas/metrics.schema.json");

struct Validators {
    raw: jsonschema::Validator,
    uns: jsonschema::Validator,
    health: jsonschema::Validator,
    metrics: jsonschema::Validator,
}

static VALIDATORS: OnceLock<Validators> = OnceLock::new();

fn validators() -> &'static Validators {
    VALIDATORS.get_or_init(|| {
        let build = |name: &str, text: &str| {
            let doc: Value = serde_json::from_str(text)
                .unwrap_or_else(|e| panic!("embedded {name} schema is not JSON: {e}"));
            jsonschema::options()
                // draft 2020-12 treats `format` as an annotation unless
                // assertion is on. These are wire contracts: a `ts` that is
                // not a date-time is invalid.
                .should_validate_formats(true)
                .build(&doc)
                .unwrap_or_else(|e| panic!("embedded {name} schema does not compile: {e}"))
        };
        Validators {
            raw: build("raw-envelope", RAW_ENVELOPE),
            uns: build("uns-envelope", UNS_ENVELOPE),
            health: build("health", HEALTH),
            metrics: build("metrics", METRICS),
        }
    })
}

fn validate(schema: &'static str, doc: &Value) -> Result<(), DecodeError> {
    let v = validators();
    let validator = match schema {
        "raw-envelope" => &v.raw,
        "uns-envelope" => &v.uns,
        "health" => &v.health,
        "metrics" => &v.metrics,
        other => panic!("no validator for {other}"),
    };
    validator.validate(doc).map_err(|e| DecodeError::Schema {
        schema,
        detail: e.to_string(),
    })
}
