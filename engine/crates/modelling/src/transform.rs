//! Transforms: one reading in, one reading out, no memory of earlier ones.
//!
//! A transform changes how a value is expressed, never what it means. Rules and
//! KPIs, which do remember, are built on top of this in later modules.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::model::{AttrId, SourceId, Transform, Value};

/// How far to trust a sample. Ordered so the worst wins: a KPI computed across
/// an outage carries the worst quality any of its inputs had, so folding a
/// window is `max`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Quality {
    Good,
    Stale,
    Bad,
}

/// The one shape every later stage consumes, whether it arrived live or from a
/// replay. A `Bad` sample carries `Value::Null`.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub attr: AttrId,
    pub source: SourceId,
    pub value: Value,
    pub quality: Quality,
    pub ts: DateTime<Utc>,
    /// See [`crate::replay::StoredRow::read_at`].
    pub read_at: DateTime<Utc>,
}

#[derive(Debug, Error, PartialEq)]
pub enum TransformError {
    #[error("{transform} needs {expected}, got {got}")]
    WrongKind {
        transform: &'static str,
        expected: &'static str,
        got: &'static str,
    },
    #[error("enum_to_text has no mapping for code {0}")]
    UnmappedCode(i64),
    #[error("bit_to_state bit {0} is outside a 64-bit word")]
    BitOutOfRange(u8),
    #[error("no known conversion from unit {from} to unit {to}")]
    UnknownUnit { from: String, to: String },
}

/// Known unit conversions as `(from, to, factor, offset)`, meaning
/// `value * factor + offset`.
///
/// This is the one transform whose behaviour is not fully in configuration:
/// `Transform::Unit` carries no factor, so the arithmetic lives here. Kept to
/// what is needed; a pair not listed is an error, never a passthrough.
const UNIT_CONVERSIONS: &[(&str, &str, f64, f64)] = &[
    ("degC", "degF", 1.8, 32.0),
    ("degF", "degC", 1.0 / 1.8, -32.0 / 1.8),
];

fn kind_name(v: &Value) -> &'static str {
    match v {
        Value::Bool(_) => "a boolean",
        Value::Int(_) => "an integer",
        Value::Real(_) => "a real",
        Value::Text(_) => "text",
        Value::Null => "null",
    }
}

fn as_number(transform: &'static str, v: &Value) -> Result<f64, TransformError> {
    match v {
        Value::Int(i) => Ok(*i as f64),
        Value::Real(r) => Ok(*r),
        other => Err(TransformError::WrongKind {
            transform,
            expected: "a number",
            got: kind_name(other),
        }),
    }
}

fn as_integer(transform: &'static str, v: &Value) -> Result<i64, TransformError> {
    match v {
        Value::Int(i) => Ok(*i),
        other => Err(TransformError::WrongKind {
            transform,
            expected: "an integer",
            got: kind_name(other),
        }),
    }
}

/// Apply a transform to one value. `Null` passes through every transform
/// unchanged: a bad sample's null must not become zero, and is not an error.
pub fn apply(t: &Transform, v: &Value) -> Result<Value, TransformError> {
    if *v == Value::Null {
        return Ok(Value::Null);
    }
    match t {
        Transform::None => Ok(v.clone()),
        Transform::Scale { factor, offset } => {
            Ok(Value::Real(as_number("scale", v)? * factor + offset))
        }
        Transform::Unit { from, to } => {
            let n = as_number("unit", v)?;
            let (_, _, factor, offset) = UNIT_CONVERSIONS
                .iter()
                .find(|(f, t, _, _)| f == from && t == to)
                .ok_or_else(|| TransformError::UnknownUnit {
                    from: from.clone(),
                    to: to.clone(),
                })?;
            Ok(Value::Real(n * factor + offset))
        }
        Transform::EnumToText(codes) => {
            let code = as_integer("enum_to_text", v)?;
            codes
                .get(&code)
                .map(|s| Value::Text(s.clone()))
                .ok_or(TransformError::UnmappedCode(code))
        }
        Transform::BitToState { bit, on, off } => {
            let word = as_integer("bit_to_state", v)?;
            if *bit >= 64 {
                return Err(TransformError::BitOutOfRange(*bit));
            }
            let set = (word >> bit) & 1 == 1;
            Ok(Value::Text(if set { on } else { off }.clone()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn codes() -> Transform {
        Transform::EnumToText(BTreeMap::from([
            (0, "idle".to_string()),
            (2, "running".to_string()),
        ]))
    }

    fn bit(n: u8) -> Transform {
        Transform::BitToState {
            bit: n,
            on: "open".into(),
            off: "closed".into(),
        }
    }

    #[test]
    fn scale_applies_factor_then_offset() {
        let t = Transform::Scale {
            factor: 2.0,
            offset: 1.0,
        };
        assert_eq!(apply(&t, &Value::Real(3.0)), Ok(Value::Real(7.0)));
        assert_eq!(apply(&t, &Value::Int(3)), Ok(Value::Real(7.0)));
    }

    #[test]
    fn unit_converts_a_known_pair_and_names_both_units_for_an_unknown_one() {
        let t = Transform::Unit {
            from: "degC".into(),
            to: "degF".into(),
        };
        assert_eq!(apply(&t, &Value::Real(100.0)), Ok(Value::Real(212.0)));
        let unknown = Transform::Unit {
            from: "furlong".into(),
            to: "fortnight".into(),
        };
        let err = apply(&unknown, &Value::Real(1.0)).unwrap_err();
        assert_eq!(
            err,
            TransformError::UnknownUnit {
                from: "furlong".into(),
                to: "fortnight".into()
            }
        );
        let msg = err.to_string();
        assert!(msg.contains("furlong") && msg.contains("fortnight"));
    }

    #[test]
    fn enum_to_text_maps_a_known_code_and_errors_on_an_unknown_one() {
        assert_eq!(
            apply(&codes(), &Value::Int(2)),
            Ok(Value::Text("running".into()))
        );
        assert_eq!(
            apply(&codes(), &Value::Int(9)),
            Err(TransformError::UnmappedCode(9))
        );
    }

    #[test]
    fn bit_to_state_reads_the_named_bit() {
        assert_eq!(
            apply(&bit(2), &Value::Int(0b100)),
            Ok(Value::Text("open".into()))
        );
        assert_eq!(
            apply(&bit(1), &Value::Int(0b100)),
            Ok(Value::Text("closed".into()))
        );
        assert_eq!(
            apply(&bit(64), &Value::Int(1)),
            Err(TransformError::BitOutOfRange(64))
        );
    }

    #[test]
    fn a_null_value_passes_through_every_transform_unchanged() {
        let all = [
            Transform::None,
            Transform::Scale {
                factor: 2.0,
                offset: 1.0,
            },
            Transform::Unit {
                from: "degC".into(),
                to: "degF".into(),
            },
            Transform::Unit {
                from: "furlong".into(),
                to: "fortnight".into(),
            },
            codes(),
            bit(0),
        ];
        for t in &all {
            assert_eq!(apply(t, &Value::Null), Ok(Value::Null), "{t:?}");
        }
    }

    #[test]
    fn a_transform_on_the_wrong_kind_errors_rather_than_coercing() {
        let scale = Transform::Scale {
            factor: 1.0,
            offset: 0.0,
        };
        for (t, v) in [
            (&scale, Value::Text("7".into())),
            (&scale, Value::Bool(true)),
            (&codes(), Value::Real(2.0)),
            (&codes(), Value::Text("2".into())),
            (&bit(0), Value::Bool(true)),
        ] {
            assert!(
                matches!(apply(t, &v), Err(TransformError::WrongKind { .. })),
                "{t:?} on {v:?}"
            );
        }
    }

    #[test]
    fn quality_orders_so_the_worst_wins() {
        assert!(Quality::Good < Quality::Stale && Quality::Stale < Quality::Bad);
        assert_eq!(
            [Quality::Good, Quality::Bad, Quality::Stale]
                .into_iter()
                .max(),
            Some(Quality::Bad)
        );
    }
}
