//! The Rust shape rules, held to the gateway's.
//!
//! `testdata/gateway-config-vectors.json` is generated from
//! `gateway/internal/contracts.ValidateConfig` by `make gen`. Every verdict in
//! it is the gateway's own, so this test is the whole answer to "will the
//! control API refuse exactly what the gateway would refuse". A divergence
//! here is a `202` followed by a `rejected` report, or -- worse -- a
//! configuration refused by the API that the plant would have run.
//!
//! Only `accepted` is compared. Two languages wording one refusal identically
//! is not the contract, and pretending it is would make every improved message
//! a cross-language failure.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use contracts::gateway_config::GatewayConfig;
use contracts::shape::{validate_config, validate_document};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize)]
struct Case {
    why: String,
    document: Value,
    accepted: bool,
    #[serde(default)]
    refused_by: String,
    #[serde(default)]
    go_error: String,
}

#[derive(Debug, Deserialize)]
struct Vectors {
    cases: Vec<Case>,
}

fn vectors_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/gateway-config-vectors.json")
}

fn vectors() -> Vectors {
    let path = vectors_path();
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read {path:?} (run `make gen`): {e}"));
    let v: Vectors = serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {path:?}: {e}"));
    // An emptied or truncated file would make every assertion below vacuous,
    // which is the way a cross-language guard fails silently.
    assert!(
        v.cases.len() >= 150,
        "only {} vectors: the file looks truncated, run `make gen`",
        v.cases.len()
    );
    v
}

/// What this file is for: the same verdict, case for case.
///
/// `validate_document` is the whole path -- schema, decode, rules -- because
/// that is what "will the gateway accept this" means, and what the API calls.
/// A vector refused by the schema and accepted by the rules (an empty
/// `topic_filter`, which the rules never see) would otherwise read as a
/// disagreement when there is none.
#[test]
fn the_rust_rules_agree_with_the_gateways_on_every_vector() {
    let v = vectors();
    let (mut accepted, mut refused) = (0, 0);

    for case in &v.cases {
        let verdict = validate_document(&case.document);
        assert_eq!(
            verdict.is_ok(),
            case.accepted,
            "{}: the gateway {} this and Rust {} it\n  go ({}): {}\n  rust: {:?}\n{}",
            case.why,
            if case.accepted { "accepts" } else { "refuses" },
            if verdict.is_ok() {
                "accepts"
            } else {
                "refuses"
            },
            if case.refused_by.is_empty() {
                "accepted"
            } else {
                &case.refused_by
            },
            case.go_error,
            verdict.as_ref().err(),
            serde_json::to_string_pretty(&case.document).unwrap()
        );
        if case.accepted {
            accepted += 1;
        } else {
            refused += 1;
        }
    }

    // A file of nothing but acceptances, or nothing but refusals, would pass a
    // validator stuck at one answer.
    assert!(accepted >= 40, "only {accepted} accepted vectors");
    assert!(refused >= 40, "only {refused} refused vectors");

    // Both layers have to be represented, or this test could pass against an
    // implementation missing one of them entirely.
    let by_schema = v.cases.iter().filter(|c| c.refused_by == "schema").count();
    let by_shape = v.cases.iter().filter(|c| c.refused_by == "shape").count();
    assert!(
        by_schema >= 5,
        "only {by_schema} vectors are refused by the schema"
    );
    assert!(
        by_shape >= 20,
        "only {by_shape} vectors are refused by the rules"
    );
    println!("{accepted} accepted, {by_schema} refused by schema, {by_shape} by the rules");
}

/// The generator sweeps a matrix; this asserts the matrix is actually in the
/// file. A generator that silently stopped emitting the discriminator cases
/// would leave the test above passing over whatever remained.
#[test]
fn the_vectors_still_cover_the_cases_they_were_written_for() {
    let v = vectors();
    let whys: Vec<&str> = v.cases.iter().map(|c| c.why.as_str()).collect();
    let expected = [
        "protocol opcua with opcua",
        "protocol opcua with modbus_tcp",
        "protocol modbus_tcp with mqtt",
        "protocol mqtt with all three",
        "protocol mqtt with nothing",
        r##"mqtt topic_filter "#""##,
        r##"mqtt topic_filter "raw/#""##,
        r##"mqtt topic_filter "raw""##,
        r##"mqtt topic_filter "+/#""##,
        "modbus coil of type bool",
        "modbus coil of type int16",
        "modbus holding_register of type bool",
        "two modbus tags with one name",
        "two sources with one id",
        "no sources at all",
        "all three protocols, the last one refused",
    ];
    for want in expected {
        assert!(
            whys.contains(&want),
            "the vector file no longer covers {want:?}"
        );
    }

    // Every (area, type) pair, which is where a validator that checked one
    // direction of the bit/register rule passes half the matrix wrongly.
    let mut by_area: BTreeMap<&str, usize> = BTreeMap::new();
    for why in &whys {
        if let Some(rest) = why.strip_prefix("modbus ") {
            if let Some((area, _)) = rest.split_once(" of type ") {
                *by_area.entry(area).or_default() += 1;
            }
        }
    }
    assert_eq!(
        by_area.len(),
        4,
        "not every modbus area is swept: {by_area:?}"
    );
    for (area, count) in &by_area {
        assert_eq!(*count, 9, "{area} is swept over {count} types, not 9");
    }
}

// --- what the vectors deliberately do not pin ------------------------------

/// The gateway reports one error to a log; this one answers an editor, so it
/// reports every problem. The vectors compare verdicts and cannot see this.
#[test]
fn a_configuration_with_several_faults_reports_all_of_them() {
    let doc = serde_json::json!({
        "gateway_id": "gw1",
        "revision": 3,
        "sources": [
            {   // the settings block does not match, and the filter is ours
                "source_id": "a",
                "protocol": "modbus_tcp",
                "mqtt": {
                    "broker": "mqtts://sensors.example:8883",
                    "topic_filter": "raw/#",
                    "payload": "json_value",
                    "type": "Double"
                }
            },
            {   // two faults of its own, and the same id as a third source
                "source_id": "b",
                "protocol": "modbus_tcp",
                "modbus_tcp": {
                    "host": "10.0.0.1",
                    "tags": [
                        { "name": "x", "area": "coil", "address": 0, "type": "int16" },
                        { "name": "x", "area": "holding_register", "address": 65535, "type": "int32" }
                    ]
                }
            },
            {
                "source_id": "b",
                "protocol": "opcua",
                "opcua": {
                    "endpoint": "opc.tcp://plc:4840",
                    "security_policy": "Basic256Sha256",
                    "security_mode": "SignAndEncrypt",
                    "tags": ["ns=2;s=A"]
                }
            }
        ]
    });
    let config: GatewayConfig = serde_json::from_value(doc).expect("decodes");
    let problems = validate_config(&config).expect_err("this configuration is wrong several ways");
    assert!(
        problems.len() >= 5,
        "only {} problem(s) reported, so fixing this takes {} round trips: {problems:#?}",
        problems.len(),
        problems.len()
    );

    let all = problems.join("\n");
    for expected in [
        "the settings object is \"mqtt\"", // the discriminator
        "raw/ namespace",                  // the loop
        "two tags are both named",         // the duplicate
        "holds single bits",               // coil carrying int16
        "runs past 65535",                 // the address space
        "two sources are both named",      // the duplicate id
    ] {
        assert!(
            all.contains(expected),
            "no problem mentions {expected:?}:\n{all}"
        );
    }
}

/// The shipped examples are what someone copies when writing their first
/// configuration. If the API refused one of them, the first thing a person
/// tried would fail.
#[test]
fn every_shipped_example_is_accepted() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../schemas/examples/valid/gateway-config");
    let mut checked = 0;
    for entry in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("read {dir:?}: {e}")) {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("read the example");
        let config: GatewayConfig =
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path:?} does not decode: {e}"));
        if let Err(problems) = validate_config(&config) {
            panic!("{path:?} is a shipped example and was refused: {problems:#?}");
        }
        checked += 1;
    }
    assert!(checked >= 3, "only {checked} examples found in {dir:?}");
}

/// The rig's own configuration, which the stack runs every day.
#[test]
fn the_rigs_configuration_is_accepted() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../deploy/rig-gateway-config.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path:?}: {e}"));
    let config: GatewayConfig =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path:?} does not decode: {e}"));
    assert!(
        validate_config(&config).is_ok(),
        "the configuration the rig runs was refused: {:#?}",
        validate_config(&config).err()
    );
}
