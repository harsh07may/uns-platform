//! `schemas/model.schema.json` against the types the engine actually runs.
//!
//! The model types are hand-written rather than generated, because `typify`
//! renders a union as `Variant0(i64) … VariantN` and has no way to produce
//! `BTreeMap<i64, String>`, `chrono_tz::Tz`, `Vec<NaiveTime>` or the newtype
//! ids — generating them would make the engine's API worse, not safer. So the
//! schema is a published contract maintained beside the types, and nothing but
//! a test stops the two drifting. This is that test.
//!
//! It holds three things together at once:
//!
//! * every variant of each tagged enum, via an exhaustive wildcard-free match,
//!   so **adding a Rust variant stops this file compiling** until someone
//!   decides what the schema should say about it;
//! * the set of tags those variants serialize as, against the set the schema
//!   declares, so a variant missing from either side fails;
//! * the bytes the engine serializes, against the schema, so an optional field
//!   the engine writes as `null` cannot be a shape the schema rejects.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use modelling::model::{
    AttrId, AttrKind, Attribute, Kpi, KpiId, KpiInput, KpiKind, Model, Rule, RuleId, RuleKind,
    ShiftCalendar, Transform, Value, MAX_SEALING_FALLBACK_S, MAX_SHIFT_STARTS,
};

fn schemas_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../schemas")
}

fn read_schema(name: &str) -> serde_json::Value {
    let path = schemas_dir().join(name);
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

fn model_schema() -> serde_json::Value {
    read_schema("model.schema.json")
}

fn validator(schema: &serde_json::Value) -> jsonschema::Validator {
    jsonschema::validator_for(schema).expect("model.schema.json is a valid JSON Schema")
}

/// Validates `doc`, and on failure reports every problem with its location,
/// because one missing field can cascade into a dozen `oneOf` complaints and
/// the first alone rarely says which.
fn check(v: &jsonschema::Validator, what: &str, doc: &serde_json::Value) {
    let problems: Vec<String> = v
        .iter_errors(doc)
        .map(|e| format!("  at {}: {e}", e.instance_path))
        .collect();
    assert!(
        problems.is_empty(),
        "{what} does not match model.schema.json:\n{}",
        problems.join("\n")
    );
}

/// The titles of a `$defs` entry's `oneOf` branches, which this schema uses as
/// the tag each branch matches. Reading them rather than hard-coding them is
/// what makes a branch missing from the schema a failure here.
fn one_of_titles(schema: &serde_json::Value, def: &str) -> BTreeSet<String> {
    schema["$defs"][def]["oneOf"]
        .as_array()
        .unwrap_or_else(|| panic!("$defs.{def} has no oneOf"))
        .iter()
        .map(|branch| {
            branch["title"]
                .as_str()
                .unwrap_or_else(|| panic!("a $defs.{def} branch has no title"))
                .to_string()
        })
        .collect()
}

fn enum_values(schema: &serde_json::Value, pointer: &str) -> BTreeSet<String> {
    schema
        .pointer(pointer)
        .unwrap_or_else(|| panic!("{pointer} is not in the schema"))
        .as_array()
        .unwrap_or_else(|| panic!("{pointer} is not an array"))
        .iter()
        .map(|v| {
            v.as_str()
                .expect("an enum value is not a string")
                .to_string()
        })
        .collect()
}

/// The tag a serialized value carries, read back off the JSON rather than
/// asserted, so the comparison is against what serde really writes.
fn tag_of(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value).unwrap()["kind"]
        .as_str()
        .expect("an adjacently tagged value serialized without a `kind`")
        .to_string()
}

// --- one instance per variant ---------------------------------------------
//
// Each of these ends in a wildcard-free match over the values it returns. The
// match is the guard: a new variant will not compile until it is listed, and
// the tag-set assertions below then fail until the schema accepts it too.

fn every_transform() -> Vec<Transform> {
    let all = vec![
        Transform::None,
        Transform::Scale {
            factor: 2.5,
            offset: -40.0,
        },
        Transform::Unit {
            from: "degC".to_string(),
            to: "degF".to_string(),
        },
        // A negative code and zero, because the schema spells the key pattern
        // out and `^[0-9]+$` would have been wrong.
        Transform::EnumToText(BTreeMap::from([
            (0, "off".to_string()),
            (-1, "fault".to_string()),
        ])),
        // The top bit, which is the edge of what the schema allows and what
        // `transform::apply` accepts.
        Transform::BitToState {
            bit: 63,
            on: "running".to_string(),
            off: "stopped".to_string(),
        },
    ];
    for t in &all {
        match t {
            Transform::None
            | Transform::Scale { .. }
            | Transform::Unit { .. }
            | Transform::EnumToText(_)
            | Transform::BitToState { .. } => {}
        }
    }
    all
}

fn every_rule_kind() -> Vec<RuleKind> {
    let all = vec![
        RuleKind::RisingEdge,
        RuleKind::FallingEdge,
        RuleKind::Threshold { above: 12.5 },
        RuleKind::CounterDelta { max_step: 100 },
    ];
    for k in &all {
        match k {
            RuleKind::RisingEdge
            | RuleKind::FallingEdge
            | RuleKind::Threshold { .. }
            | RuleKind::CounterDelta { .. } => {}
        }
    }
    all
}

fn every_kpi_kind() -> Vec<KpiKind> {
    let all = vec![
        KpiKind::Count,
        KpiKind::Ratio,
        KpiKind::Rate,
        KpiKind::TimeInState,
        KpiKind::CycleTime,
        KpiKind::Oee,
    ];
    for k in &all {
        match k {
            KpiKind::Count
            | KpiKind::Ratio
            | KpiKind::Rate
            | KpiKind::TimeInState
            | KpiKind::CycleTime
            | KpiKind::Oee => {}
        }
    }
    all
}

fn every_attr_kind() -> Vec<AttrKind> {
    let all = vec![
        AttrKind::Boolean,
        AttrKind::Integer,
        AttrKind::Real,
        AttrKind::Text,
    ];
    for k in &all {
        match k {
            AttrKind::Boolean | AttrKind::Integer | AttrKind::Real | AttrKind::Text => {}
        }
    }
    all
}

/// Every `Value`, which is what a KPI's `equals` may hold. `Value` is
/// `untagged`, so these have no `kind` and are compared against the schema's
/// type list instead of a tag set.
fn every_value() -> Vec<Value> {
    let all = vec![
        Value::Bool(true),
        // The extremes, because a schema that said `"type": "integer"` with a
        // bound would reject them.
        Value::Int(i64::MIN),
        Value::Int(i64::MAX),
        Value::Real(-1.5),
        Value::Text("auto".to_string()),
        Value::Null,
    ];
    for v in &all {
        match v {
            Value::Bool(_) | Value::Int(_) | Value::Real(_) | Value::Text(_) | Value::Null => {}
        }
    }
    all
}

fn every_kpi_input() -> Vec<KpiInput> {
    let all = vec![
        KpiInput::Event("cycle_completed".to_string()),
        KpiInput::Attr {
            attr: AttrId(0),
            equals: Some(Value::Bool(true)),
        },
        // `equals: None` serializes as an explicit `null`, since nothing in
        // these types is `skip_serializing_if`. That shape is part of the
        // contract whether a hand-written file ever uses it or not.
        KpiInput::Attr {
            attr: AttrId(1),
            equals: None,
        },
    ];
    for i in &all {
        match i {
            KpiInput::Event(_) | KpiInput::Attr { .. } => {}
        }
    }
    all
}

// --- the shipped fixtures -------------------------------------------------

const FIXTURES: [&str; 2] = ["rig.json", "water-treatment.json"];

fn fixture_text(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/models")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

#[test]
fn both_shipped_fixtures_match_the_schema_as_written() {
    let schema = model_schema();
    let v = validator(&schema);
    for name in FIXTURES {
        let doc: serde_json::Value = serde_json::from_str(&fixture_text(name)).unwrap();
        check(&v, name, &doc);
    }
}

#[test]
fn a_fixture_round_tripped_through_the_engine_still_matches_the_schema() {
    let schema = model_schema();
    let v = validator(&schema);
    for name in FIXTURES {
        let model = Model::from_json(&fixture_text(name)).unwrap();
        let out = serde_json::to_value(&model).unwrap();
        // The point of this one: the engine writes every absent option as an
        // explicit null, so what it emits is a different document from what it
        // read, and a control API handing a model to a UI emits this one.
        check(&v, &format!("{name} re-serialized by the engine"), &out);
    }
}

// --- the schema against every variant -------------------------------------

#[test]
fn the_schema_accepts_every_transform_and_declares_exactly_those_kinds() {
    let schema = model_schema();
    let v = validator(&schema);

    let mut tags = BTreeSet::new();
    for t in every_transform() {
        let mut model = minimal();
        model.attributes[0].transform = t.clone();
        let doc = serde_json::to_value(&model).unwrap();
        check(&v, &format!("a model whose transform is {t:?}"), &doc);
        tags.insert(tag_of(&t));
    }

    assert_eq!(
        tags,
        one_of_titles(&schema, "transform"),
        "the transform kinds the engine serializes and the branches \
         $defs.transform declares have diverged"
    );
}

#[test]
fn the_schema_accepts_every_rule_kind_and_declares_exactly_those_kinds() {
    let schema = model_schema();
    let v = validator(&schema);

    let mut tags = BTreeSet::new();
    for k in every_rule_kind() {
        let mut model = minimal();
        model.rules = vec![Rule {
            id: RuleId(0),
            attr: AttrId(0),
            kind: k.clone(),
            event: "something_happened".to_string(),
        }];
        let doc = serde_json::to_value(&model).unwrap();
        check(&v, &format!("a model whose rule kind is {k:?}"), &doc);
        tags.insert(tag_of(&k));
        // The engine's own name for the kind is what the schema branch is
        // titled, so a rename in one place has to happen in the other.
        assert_eq!(k.name(), tag_of(&k), "RuleKind::name disagrees with serde");
    }

    assert_eq!(
        tags,
        one_of_titles(&schema, "ruleKind"),
        "the rule kinds the engine serializes and the branches \
         $defs.ruleKind declares have diverged"
    );
}

#[test]
fn the_schema_accepts_every_kpi_input_and_declares_exactly_those_kinds() {
    let schema = model_schema();
    let v = validator(&schema);

    let mut tags = BTreeSet::new();
    for input in every_kpi_input() {
        let mut model = minimal();
        model.kpis = vec![Kpi {
            id: KpiId(0),
            path: format!("{ROOT}/kpi/something"),
            kind: KpiKind::Count,
            inputs: vec![input.clone()],
            unit: None,
            ideal_cycle_time_s: None,
        }];
        let doc = serde_json::to_value(&model).unwrap();
        check(&v, &format!("a model whose KPI input is {input:?}"), &doc);
        tags.insert(tag_of(&input));
    }

    assert_eq!(
        tags,
        one_of_titles(&schema, "kpiInput"),
        "the KPI input kinds the engine serializes and the branches \
         $defs.kpiInput declares have diverged"
    );
}

#[test]
fn the_schema_accepts_every_equals_value() {
    let schema = model_schema();
    let v = validator(&schema);

    for value in every_value() {
        let mut model = minimal();
        model.kpis = vec![Kpi {
            id: KpiId(0),
            path: format!("{ROOT}/kpi/something"),
            kind: KpiKind::TimeInState,
            inputs: vec![KpiInput::Attr {
                attr: AttrId(0),
                equals: Some(value.clone()),
            }],
            unit: None,
            ideal_cycle_time_s: None,
        }];
        let doc = serde_json::to_value(&model).unwrap();
        check(&v, &format!("a model whose equals is {value:?}"), &doc);
    }
}

#[test]
fn the_schema_declares_exactly_the_attribute_and_kpi_kinds_the_engine_has() {
    let schema = model_schema();

    let attr: BTreeSet<String> = every_attr_kind()
        .iter()
        .map(|k| {
            // as_str is what the database column stores, so a drift between it
            // and serde would corrupt a stored model, not just a file.
            let serialized = serde_json::to_value(k).unwrap();
            assert_eq!(
                k.as_str(),
                serialized.as_str().unwrap(),
                "AttrKind::as_str disagrees with serde"
            );
            k.as_str().to_string()
        })
        .collect();
    assert_eq!(
        attr,
        enum_values(&schema, "/$defs/attribute/properties/kind/enum"),
        "the attribute kinds the engine has and the ones the schema lists \
         have diverged"
    );

    let kpi: BTreeSet<String> = every_kpi_kind()
        .iter()
        .map(|k| {
            let serialized = serde_json::to_value(k).unwrap();
            assert_eq!(
                k.as_str(),
                serialized.as_str().unwrap(),
                "KpiKind::as_str disagrees with serde"
            );
            k.as_str().to_string()
        })
        .collect();
    assert_eq!(
        kpi,
        enum_values(&schema, "/$defs/kpi/properties/kind/enum"),
        "the KPI kinds the engine has and the ones the schema lists have \
         diverged"
    );
}

// --- the bounds the schema restates ---------------------------------------

#[test]
fn the_bounds_in_the_schema_are_the_constants_the_engine_enforces() {
    let schema = model_schema();

    assert_eq!(
        schema["properties"]["sealing_fallback_s"]["maximum"]
            .as_f64()
            .expect("sealing_fallback_s has no maximum"),
        MAX_SEALING_FALLBACK_S,
        "the schema's sealing fallback ceiling is not MAX_SEALING_FALLBACK_S"
    );
    assert_eq!(
        schema["$defs"]["shiftCalendar"]["properties"]["starts"]["maxItems"]
            .as_u64()
            .expect("starts has no maxItems") as usize,
        MAX_SHIFT_STARTS,
        "the schema's shift-start ceiling is not MAX_SHIFT_STARTS, so one of \
         the two allows a calendar whose 257th window collides with its first"
    );
    assert_eq!(
        schema["$defs"]["id"]["maximum"]
            .as_u64()
            .expect("id has no maximum"),
        u64::from(u32::MAX),
        "the schema's id ceiling is not u32::MAX, the width AttrId, RuleId \
         and KpiId actually have"
    );
}

/// The defect this one exists for shipped: a model naming the gateway
/// `gw-lab-1` loaded, validated and ran, and waited for readings for ever,
/// because no gateway can be configured with a hyphenated id. The engine now
/// refuses it — and so must the schema, with the same pattern, read out of the
/// gateway's own contract rather than copied into this file.
#[test]
fn the_gateway_and_source_pattern_is_the_gateways_own() {
    let model = model_schema();
    let gateway = read_schema("gateway-config.schema.json");

    let theirs = [
        gateway
            .pointer("/properties/gateway_id/pattern")
            .and_then(serde_json::Value::as_str),
        gateway
            .pointer("/$defs/source/properties/source_id/pattern")
            .and_then(serde_json::Value::as_str),
    ];
    let ours = model["$defs"]["plantId"]["pattern"]
        .as_str()
        .expect("$defs.plantId has no pattern");

    for (i, pattern) in theirs.iter().enumerate() {
        let pattern = pattern.unwrap_or_else(|| {
            panic!(
                "gateway-config.schema.json no longer states an id pattern at \
                 position {i}; model.schema.json's {ours:?} may now be wrong, \
                 and a model naming an unconfigurable gateway would load and \
                 wait for readings for ever"
            )
        });
        assert_eq!(
            pattern, ours,
            "model.schema.json constrains a gateway or source id with {ours:?} \
             while the gateway's own contract uses {pattern:?}; the looser of \
             the two admits a model describing a feed that cannot exist"
        );
    }
}

// --- the negative half ---------------------------------------------------
//
// A schema that accepted every document would pass everything above. What
// stops it is `schemas/examples/invalid/model/`: one file per fault, swept by
// `contracts/tests/schemas.rs`, which asserts each one is refused and panics
// if the directory is empty. Those cases are data rather than code because
// that is where every other schema's are, and because an authoring tool wants
// to read them. Nothing is restated here.

// --- the smallest model this file can mutate ------------------------------

const ROOT: &str = "demo/site/area/line";

/// One attribute, no rules, no KPIs. Shaped to be valid so that a test that
/// changes one thing knows that is the only thing changed.
fn minimal() -> Model {
    Model {
        revision: "r1".to_string(),
        root: ROOT.to_string(),
        attributes: vec![Attribute {
            id: AttrId(0),
            path: format!("{ROOT}/press/state/running"),
            raw_topic: "raw/gw_lab_1/rig_plc/ns=2;s=Press.Running".to_string(),
            gateway: "gw_lab_1".to_string(),
            source: "rig_plc".to_string(),
            kind: AttrKind::Boolean,
            transform: Transform::None,
            unit: None,
        }],
        rules: vec![],
        kpis: vec![],
        shifts: ShiftCalendar::default(),
        sealing_fallback_s: None,
    }
}
