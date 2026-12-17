//! The health message the engine publishes, against the contract it publishes
//! it under.
//!
//! Two things are worth a test here and neither is visible from the type. The
//! schema says `additionalProperties: false`, so a field added to the payload
//! and not to `schemas/health.schema.json` is a message every consumer that
//! validates will reject -- which is the gateway, the historian's decoder and
//! the console's generated types. And the retained-topic asymmetry: the live
//! report and the last will share `_meta/modelling/health`, so a will that
//! carried a revision list would outlive the process and go on naming models
//! that nothing is running.

use chrono::{TimeZone, Utc};
use jsonschema::Validator;
use serde_json::Value;

fn validator() -> Validator {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../schemas/health.schema.json");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let schema: Value = serde_json::from_str(&text).expect("the schema is json");
    jsonschema::validator_for(&schema).expect("the schema compiles")
}

fn published(status: &str, revisions: Option<&[String]>) -> Value {
    let at = Utc.with_ymd_and_hms(2026, 12, 17, 10, 0, 0).unwrap();
    let bytes = modelling::broker::health_payload(status, revisions, at);
    serde_json::from_slice(&bytes).expect("the payload is json")
}

fn check(doc: &Value) {
    let v = validator();
    if let Err(e) = v.validate(doc) {
        panic!("the engine published something its own schema rejects: {e}\n{doc:#}");
    }
}

#[test]
fn an_online_report_names_every_revision_it_loaded() {
    let loaded = [
        "line1-2026-12-02".to_string(),
        "line2-2026-12-09".to_string(),
    ];
    let doc = published("online", Some(&loaded));
    check(&doc);

    assert_eq!(doc["status"], "online");
    assert_eq!(
        doc["revisions"],
        serde_json::json!(["line1-2026-12-02", "line2-2026-12-09"]),
        "the list, in load order, is the only thing that says what is running"
    );
    assert_eq!(doc["ts"], "2026-12-17T10:00:00+00:00");
    assert!(
        !doc["version"].as_str().expect("a version").is_empty(),
        "health is also how a deploy is identified"
    );
}

/// An engine that loaded nothing is running nothing, and says so. This is not
/// the same as not answering, which is why it is an empty list and not an
/// absent field.
#[test]
fn an_engine_with_no_models_reports_an_empty_list_rather_than_no_list() {
    let doc = published("online", Some(&[]));
    check(&doc);
    assert_eq!(doc["revisions"], serde_json::json!([]));
}

/// The will is retained on the same topic as the live report. A list in it
/// would be the last thing a subscriber receives for a process that is gone.
#[test]
fn the_offline_message_claims_nothing_is_loaded_by_listing_nothing_at_all() {
    let doc = published("offline", None);
    check(&doc);
    assert_eq!(doc["status"], "offline");
    assert_eq!(
        doc.get("revisions"),
        None,
        "an offline message must not carry a list; `[]` would read as a \
         running engine with no models"
    );
}

/// `additionalProperties: false` makes this the test that catches a field
/// added to the payload and not to the contract.
#[test]
fn the_payload_carries_nothing_the_contract_does_not_declare() {
    let schema: Value = serde_json::from_str(
        &std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../schemas/health.schema.json"),
        )
        .expect("read the schema"),
    )
    .expect("the schema is json");
    let declared = schema["properties"]
        .as_object()
        .expect("the schema declares properties");

    for status in ["online", "offline"] {
        let loaded = ["r1".to_string()];
        let doc = published(status, Some(&loaded));
        for field in doc.as_object().expect("an object").keys() {
            assert!(
                declared.contains_key(field),
                "the engine publishes `{field}`, which health.schema.json does \
                 not declare; every validating consumer would reject the message"
            );
        }
    }
}
