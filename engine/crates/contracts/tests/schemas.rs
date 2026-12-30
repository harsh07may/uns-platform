//! Fixture and round-trip tests for the generated contract types.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn schemas_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../schemas")
}

/// Every schema, by base name, derived from schemas/*.schema.json.
fn schema_names() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(schemas_dir())
        .expect("read schemas dir")
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".schema.json").map(str::to_owned))
        .collect();
    assert!(!names.is_empty(), "no schemas found in {:?}", schemas_dir());
    names.sort();
    names
}

fn load_schema(name: &str) -> Value {
    let p = schemas_dir().join(format!("{name}.schema.json"));
    serde_json::from_str(&fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {p:?}: {e}")))
        .unwrap_or_else(|e| panic!("parse {p:?}: {e}"))
}

fn compile(name: &str) -> jsonschema::Validator {
    let doc = load_schema(name);
    let base = url::Url::from_directory_path(
        schemas_dir()
            .canonicalize()
            .expect("canonicalize schemas dir"),
    )
    .expect("schemas dir as url");
    jsonschema::options()
        .with_base_uri(base.to_string())
        // draft 2020-12 treats `format` as an annotation unless assertion is
        // on. These are wire contracts: a `ts` that is not a date-time is invalid.
        .should_validate_formats(true)
        .build(&doc)
        .unwrap_or_else(|e| panic!("compile {name}: {e}"))
}

/// Fixture files for a schema under valid/ or invalid/. Panics when the
/// directory is missing or empty, so the suite can never pass vacuously.
fn fixtures(kind: &str, name: &str) -> Vec<PathBuf> {
    let dir = schemas_dir().join("examples").join(kind).join(name);
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read {dir:?}: {e}"))
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    assert!(
        !paths.is_empty(),
        "no {kind} fixtures for {name:?} in {dir:?}"
    );
    paths.sort();
    paths
}

fn read_instance(p: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(p).unwrap_or_else(|e| panic!("read {p:?}: {e}")))
        .unwrap_or_else(|e| panic!("parse {p:?}: {e}"))
}

#[test]
fn valid_examples_pass() {
    for name in schema_names() {
        let v = compile(&name);
        for p in fixtures("valid", &name) {
            let inst = read_instance(&p);
            if let Err(e) = v.validate(&inst) {
                panic!("{:?} should validate against {name}: {e}", p.file_name());
            }
        }
    }
}

#[test]
fn invalid_examples_fail() {
    for name in schema_names() {
        let v = compile(&name);
        for p in fixtures("invalid", &name) {
            let inst = read_instance(&p);
            assert!(
                v.validate(&inst).is_err(),
                "{:?} should NOT validate against {name}, but it did",
                p.file_name()
            );
        }
    }
}

/// Schemas with no generated Rust type, and so nothing for the round trip to
/// go through. `model` is the only one, deliberately: it is configuration the
/// engine reads with its own hand-written types, because typify renders a
/// union as `Variant0 … VariantN` and cannot produce `BTreeMap<i64, String>`,
/// `chrono_tz::Tz`, `Vec<NaiveTime>` or the newtype ids. Its examples are
/// still swept by `valid_examples_pass` and `invalid_examples_fail` above —
/// only the round trip skips it — and the schema is held against the types it
/// describes by `modelling/tests/model_schema.rs`. The Makefile's
/// `NOT_GENERATED` keeps the same schema out of codegen; keep the two in step.
const NOT_GENERATED: [&str; 1] = ["model"];

/// A stale exclusion is worse than none: it would name a schema that no longer
/// exists while a real one went uncovered, and skipping a round trip is silent.
/// So each entry has to name a schema that is really there, and really has an
/// agreement test standing in for the round trip.
#[test]
fn each_schema_excluded_from_the_round_trip_exists_and_is_covered_elsewhere() {
    for name in NOT_GENERATED {
        let schema = schemas_dir().join(format!("{name}.schema.json"));
        assert!(
            schema.is_file(),
            "NOT_GENERATED names {name:?}, but {schema:?} does not exist, so \
             the exclusion skips nothing and may be hiding a schema that has \
             no round trip"
        );

        let agreement =
            schemas_dir().join(format!("../engine/crates/modelling/tests/{name}_schema.rs"));
        let text = fs::read_to_string(&agreement).unwrap_or_else(|e| {
            panic!(
                "{name}.schema.json is excluded from the round trip, so \
                 {agreement:?} is what covers it instead: {e}"
            )
        });
        assert!(
            text.contains(&format!("{name}.schema.json")),
            "{agreement:?} exists but never reads {name}.schema.json, so \
             nothing holds that schema against the types it describes"
        );
    }
}

/// Deserialise a fixture into its generated type and re-serialise it.
fn round_trip(name: &str, raw: &str) -> Result<String, String> {
    fn rt<T: serde::de::DeserializeOwned + serde::Serialize>(raw: &str) -> Result<String, String> {
        let v: T = serde_json::from_str(raw).map_err(|e| format!("deserialise: {e}"))?;
        serde_json::to_string(&v).map_err(|e| format!("serialise: {e}"))
    }
    match name {
        "raw-envelope" => rt::<contracts::raw_envelope::RawEnvelope>(raw),
        "uns-envelope" => rt::<contracts::uns_envelope::UnsEnvelope>(raw),
        "alarm-notice" => rt::<contracts::alarm_notice::AlarmNotice>(raw),
        "health" => rt::<contracts::health::Health>(raw),
        "metrics" => rt::<contracts::metrics::Metrics>(raw),
        "gateway-config" => rt::<contracts::gateway_config::GatewayConfig>(raw),
        "destination-test-request" => {
            rt::<contracts::destination_test_request::DestinationTestRequest>(raw)
        }
        "destination-test-response" => {
            rt::<contracts::destination_test_response::DestinationTestResponse>(raw)
        }
        "egress-config" => rt::<contracts::egress_config::EgressConfig>(raw),
        "config-reported" => rt::<contracts::config_reported::ConfigReported>(raw),
        "discovery-request" => rt::<contracts::discovery_request::DiscoveryRequest>(raw),
        "discovery-response" => rt::<contracts::discovery_response::DiscoveryResponse>(raw),
        other => Err(format!("no type registered for schema {other:?}")),
    }
}

#[test]
fn valid_examples_round_trip() {
    for name in schema_names() {
        if NOT_GENERATED.contains(&name.as_str()) {
            continue;
        }
        let schema = load_schema(&name);
        for p in fixtures("valid", &name) {
            let raw = fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {p:?}: {e}"));
            let out =
                round_trip(&name, &raw).unwrap_or_else(|e| panic!("{:?}: {e}", p.file_name()));
            if let Some(diff) = json_diff_schema(Some(&schema), &raw, &out) {
                panic!(
                    "{:?}: round trip changed the document: {diff}",
                    p.file_name()
                );
            }
        }
    }
}

/// 2^53+1 is the smallest positive integer a float64 cannot represent. The
/// generated value enum carries an integer branch, so the exact value must
/// survive deserialise and re-serialise instead of becoming 9007199254740992.
#[test]
fn int64_value_keeps_precision() {
    let payload = r#"{"value":9007199254740993,"type":"Int64","quality":"good","ts":"2026-11-26T10:00:00Z","gw_ts":"2026-11-26T10:00:00.001Z","seq":1}"#;
    let env: contracts::raw_envelope::RawEnvelope =
        serde_json::from_str(payload).expect("deserialise");

    match env.value {
        contracts::raw_envelope::RawEnvelopeValue::Variant0(n) => {
            assert_eq!(n, 9007199254740993_i64)
        }
        other => panic!("value decoded as {other:?}, want the integer branch"),
    }

    let out = serde_json::to_string(&env).expect("serialise");
    assert_eq!(
        json_diff(payload, &out),
        None,
        "round trip changed the document"
    );
}

/// A declared floating-point type must not collapse into the integer branch
/// just because its value has no fractional part, or a Double tag would be
/// stored as an exact integer and read back with the wrong type.
#[test]
fn double_value_stays_real() {
    let payload = r#"{"value":3.5,"type":"Double","quality":"good","ts":"2026-11-26T10:00:00Z","gw_ts":"2026-11-26T10:00:00.001Z","seq":1}"#;
    let env: contracts::raw_envelope::RawEnvelope =
        serde_json::from_str(payload).expect("deserialise");

    match env.value {
        contracts::raw_envelope::RawEnvelopeValue::Variant1(f) => assert_eq!(f, 3.5),
        other => panic!("value decoded as {other:?}, want the real branch"),
    }
}

/// The UInt64 range above i64::MAX is the one residual gap in the generated
/// Rust type: the integer branch is an i64, so serde falls through to the f64
/// branch and precision is lost. The historian does not decode through this
/// type -- it reads the JSON number directly, which is exact -- so this test
/// pins both halves of that claim, and the schema's `value` description says so.
#[test]
fn uint64_above_i64_max_is_exact_only_outside_the_generated_type() {
    let payload = r#"{"value":18446744073709551615,"type":"UInt64","quality":"good","ts":"2026-11-26T10:00:00Z","gw_ts":"2026-11-26T10:00:00.001Z","seq":1}"#;

    // The path the historian uses: the JSON number keeps the exact value.
    let doc: Value = serde_json::from_str(payload).expect("parse as json");
    assert_eq!(
        doc["value"].as_u64(),
        Some(u64::MAX),
        "decoding the JSON number directly must be exact"
    );

    // The generated type cannot hold it, and must say so by not being an integer.
    let env: contracts::raw_envelope::RawEnvelope =
        serde_json::from_str(payload).expect("deserialise");
    match env.value {
        contracts::raw_envelope::RawEnvelopeValue::Variant0(n) => {
            panic!("the integer branch unexpectedly held {n}; the generated type grew a u64 branch, so update the schema's `value` description and the storage note")
        }
        contracts::raw_envelope::RawEnvelopeValue::Variant1(_) => {}
        other => panic!("value decoded as {other:?}, want the real branch"),
    }
}

// --- JSON comparison -------------------------------------------------------

/// Reports why two JSON documents differ, or None when they are equal.
/// Numbers compare by exact value: 1.0 equals 1, but an integer at or above
/// 2^53 never equals a float, because reaching a float there means precision
/// was already lost.
fn json_diff(a: &str, b: &str) -> Option<String> {
    json_diff_schema(None, a, b)
}

/// Compares two JSON documents the way a round trip through a generated type
/// should be judged. Beyond exact number comparison it consults the schema for
/// declared defaults: a field that is absent on one side and carries its
/// declared default on the other holds the same information, and the two
/// generated types disagree about which form to emit. Go's omitempty drops an
/// explicit zero; typify writes the default out. Neither loses anything, so
/// neither is a diff.
fn json_diff_schema(schema: Option<&Value>, a: &str, b: &str) -> Option<String> {
    let va: Value = match serde_json::from_str(a) {
        Ok(v) => v,
        Err(e) => return Some(format!("left is not JSON: {e}")),
    };
    let vb: Value = match serde_json::from_str(b) {
        Ok(v) => v,
        Err(e) => return Some(format!("right is not JSON: {e}")),
    };
    Comparer { root: schema }.cmp(schema, "", &va, &vb)
}

struct Comparer<'a> {
    root: Option<&'a Value>,
}

impl<'a> Comparer<'a> {
    /// Follows a local $ref so that subschemas behind "#/$defs/..." resolve.
    fn deref(&self, sub: Option<&'a Value>) -> Option<&'a Value> {
        let s = sub?;
        let Some(reference) = s.get("$ref").and_then(Value::as_str) else {
            return Some(s);
        };
        let mut cur = self.root?;
        for seg in reference.trim_start_matches("#/").split('/') {
            cur = cur.get(seg)?;
        }
        Some(cur)
    }

    fn property(&self, sub: Option<&'a Value>, key: &str) -> Option<&'a Value> {
        self.deref(sub)?.get("properties")?.get(key)
    }

    fn items(&self, sub: Option<&'a Value>) -> Option<&'a Value> {
        self.deref(sub)?.get("items")
    }

    /// Whether v is exactly the default the schema declares at this position.
    fn is_declared_default(&self, sub: Option<&'a Value>, v: &Value) -> bool {
        let Some(def) = self.deref(sub).and_then(|s| s.get("default")) else {
            return false;
        };
        Comparer { root: None }.cmp(None, "", def, v).is_none()
    }

    fn cmp(&self, sub: Option<&'a Value>, path: &str, a: &Value, b: &Value) -> Option<String> {
        match (a, b) {
            (Value::Object(ao), Value::Object(bo)) => {
                for (k, v) in ao {
                    let child = self.property(sub, k);
                    match bo.get(k) {
                        None => {
                            if self.is_declared_default(child, v) {
                                continue;
                            }
                            return Some(format!("{path}.{k}: missing on the right"));
                        }
                        Some(other) => {
                            if let Some(d) = self.cmp(child, &format!("{path}.{k}"), v, other) {
                                return Some(d);
                            }
                        }
                    }
                }
                for (k, v) in bo {
                    if ao.contains_key(k) {
                        continue;
                    }
                    if self.is_declared_default(self.property(sub, k), v) {
                        continue;
                    }
                    return Some(format!("{path}.{k}: extra on the right"));
                }
                None
            }
            (Value::Array(aa), Value::Array(ba)) => {
                if aa.len() != ba.len() {
                    return Some(format!("{path}: length {} vs {}", aa.len(), ba.len()));
                }
                let child = self.items(sub);
                for (i, (x, y)) in aa.iter().zip(ba).enumerate() {
                    if let Some(d) = self.cmp(child, &format!("{path}[{i}]"), x, y) {
                        return Some(d);
                    }
                }
                None
            }
            (Value::Number(an), Value::Number(bn)) => {
                if numbers_equal(an, bn) {
                    None
                } else {
                    Some(format!("{path}: {an} vs {bn}"))
                }
            }
            _ => {
                if a == b {
                    None
                } else {
                    Some(format!("{path}: {a} vs {b}"))
                }
            }
        }
    }
}

fn numbers_equal(a: &serde_json::Number, b: &serde_json::Number) -> bool {
    const EXACT_FLOAT_LIMIT: i128 = 1 << 53;
    let ai = as_int(a);
    let bi = as_int(b);
    match (ai, bi) {
        // Both integral: exact comparison, no float anywhere.
        (Some(x), Some(y)) => x == y,
        // Mixed: equal only when the integer is small enough that a float can
        // still hold it exactly. Above that, a float means lost precision.
        (Some(x), None) | (None, Some(x)) => {
            if x.abs() >= EXACT_FLOAT_LIMIT {
                return false;
            }
            let f = if ai.is_some() { b.as_f64() } else { a.as_f64() };
            f.is_some_and(|f| f == x as f64)
        }
        (None, None) => match (a.as_f64(), b.as_f64()) {
            (Some(x), Some(y)) => x == y,
            _ => a == b,
        },
    }
}

fn as_int(n: &serde_json::Number) -> Option<i128> {
    n.as_i64()
        .map(i128::from)
        .or_else(|| n.as_u64().map(i128::from))
}
