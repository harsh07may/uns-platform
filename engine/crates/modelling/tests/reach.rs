//! Reachability: whether a model would receive anything, and may publish.
//!
//! Grounded in the files the stack actually ships -- `testdata/models/*.json`
//! and the gateway configurations under `schemas/examples/valid` and
//! `deploy/` -- because the failure this check exists for is a disagreement
//! between two real documents, and a test that invents both sides can agree
//! with itself while the stack does not.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use modelling::model::{
    AttrId, AttrKind, Attribute, Model, Rule, RuleId, RuleKind, ShiftCalendar, Transform,
};
use modelling::reach::{check, Configs, Finding};
use serde_json::Value;

fn repo(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(rel)
}

fn read(rel: &str) -> String {
    let path = repo(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn fixture(name: &str) -> Model {
    let rel = format!("testdata/models/{name}");
    Model::from_json(&read(&rel)).unwrap_or_else(|e| panic!("parse {rel}: {e}"))
}

fn config(rel: &str) -> Value {
    serde_json::from_str(&read(rel)).unwrap_or_else(|e| panic!("parse {rel}: {e}"))
}

/// One gateway's configuration, keyed by the `gateway_id` it declares, so a
/// test cannot key it under a name the document does not carry.
fn configs(docs: [&Value; 1]) -> Configs {
    let mut out = BTreeMap::new();
    for d in docs {
        let id = d
            .get("gateway_id")
            .and_then(Value::as_str)
            .expect("the config declares a gateway_id");
        out.insert(id.to_string(), d.clone());
    }
    out
}

const DEMO: [&str; 1] = ["demo"];

fn writable() -> Vec<String> {
    DEMO.iter().map(|s| s.to_string()).collect()
}

/// A model with one attribute, for the cases where the fixtures do not carry
/// the shape under test.
fn one_attr(root: &str, gateway: &str, source: &str, raw_topic: &str) -> Model {
    Model {
        revision: "test-reach".to_string(),
        root: root.to_string(),
        attributes: vec![Attribute {
            id: AttrId(1),
            path: format!("{root}/machine/state/value"),
            raw_topic: raw_topic.to_string(),
            gateway: gateway.to_string(),
            source: source.to_string(),
            kind: AttrKind::Real,
            transform: Transform::None,
            unit: None,
        }],
        rules: Vec::new(),
        kpis: Vec::new(),
        shifts: ShiftCalendar::default(),
        sealing_fallback_s: None,
    }
}

/// The pair the stack ships has to come out clean, or every other test here is
/// measuring against a baseline that is already wrong.
#[test]
fn the_shipped_model_and_the_shipped_gateway_config_agree() {
    let model = fixture("rig.json");
    let gw = config("deploy/rig-gateway-config.json");
    // Not vacuous: there are attributes to check, and tags to check them
    // against.
    assert!(
        !model.attributes.is_empty(),
        "the fixture has no attributes"
    );
    assert_eq!(
        gw["sources"][0]["opcua"]["tags"]
            .as_array()
            .expect("tags")
            .len(),
        model.attributes.len(),
        "the config and the fixture should name the same number of points"
    );

    let findings = check(&model, &[], &configs([&gw]), &writable());
    assert_eq!(
        findings,
        Vec::new(),
        "the shipped rig model is not reachable against the shipped rig config"
    );
}

/// The shipped `water-treatment` fixture names a gateway that exists nowhere
/// in the stack. That is the reason reachability warns instead of refusing:
/// refusing would make a document the repo ships undeployable.
#[test]
fn a_gateway_that_exists_nowhere_warns_for_every_attribute_and_refuses_nothing() {
    let model = fixture("water-treatment.json");
    let findings = check(&model, &[], &Configs::new(), &writable());

    let named: Vec<u32> = findings
        .iter()
        .filter_map(|f| match f {
            Finding::GatewayNotConfigured { attr, .. } => Some(*attr),
            _ => None,
        })
        .collect();
    let mut all: Vec<u32> = model.attributes.iter().map(|a| a.id.0).collect();
    all.sort_unstable();
    let mut named_sorted = named.clone();
    named_sorted.sort_unstable();
    assert_eq!(
        named_sorted, all,
        "every attribute of an unconfigured gateway should be named, once"
    );
    assert!(
        !findings.iter().any(Finding::refuses),
        "nothing here may refuse: {findings:?}"
    );
}

#[test]
fn a_source_the_gateway_does_not_have_is_named() {
    let model = fixture("rig.json");
    let mut gw = config("deploy/rig-gateway-config.json");
    gw["sources"][0]["source_id"] = Value::from("other_plc");

    let findings = check(&model, &[], &configs([&gw]), &writable());
    assert!(
        findings.iter().all(|f| matches!(
            f,
            Finding::SourceNotConfigured { gateway, source, .. }
                if gateway == "gw_lab_1" && source == "rig_plc"
        )),
        "{findings:?}"
    );
    assert_eq!(findings.len(), model.attributes.len());
}

/// Removing a tag an active model depends on is the other direction of this
/// check: the same comparison, run when a gateway configuration is written
/// rather than when a model is.
#[test]
fn a_tag_removed_from_the_config_is_named_with_the_topic_that_stops_arriving() {
    let model = fixture("rig.json");
    let mut gw = config("deploy/rig-gateway-config.json");
    let dropped = gw["sources"][0]["opcua"]["tags"]
        .as_array_mut()
        .expect("tags")
        .remove(0);
    let dropped = dropped.as_str().expect("a node id").to_string();

    let findings = check(&model, &[], &configs([&gw]), &writable());
    assert_eq!(
        findings.len(),
        1,
        "exactly one attribute loses its tag: {findings:?}"
    );
    let Finding::TagNotCollected { raw_topic, .. } = &findings[0] else {
        panic!("{:?}", findings[0]);
    };
    assert_eq!(
        *raw_topic,
        format!("raw/gw_lab_1/rig_plc/{dropped}"),
        "the finding must name the topic that stops arriving, not the tag's index"
    );
}

/// The whole reason the encoder was ported. An S7 node id carries a `/`, the
/// gateway percent-encodes it, and a check comparing the model's `raw_topic`
/// to a joined-up config string would call the correctly encoded attribute
/// unreachable and the wrongly encoded one fine -- exactly backwards.
#[test]
fn an_escaped_node_id_is_compared_through_the_encoder() {
    let node = r#"ns=3;s="DB_Main"."Station/1""#;
    let gw = serde_json::json!({
        "revision": 1,
        "gateway_id": "gw_s7",
        "sources": [{
            "source_id": "s7",
            "protocol": "opcua",
            "opcua": {
                "endpoint": "opc.tcp://plc.example:4840",
                "security_policy": "None",
                "security_mode": "None",
                "tags": [node],
            }
        }]
    });

    let encoded = one_attr(
        "demo/plant/line",
        "gw_s7",
        "s7",
        r#"raw/gw_s7/s7/ns=3;s="DB_Main"."Station%2F1""#,
    );
    assert_eq!(
        check(&encoded, &[], &configs([&gw]), &writable()),
        Vec::new(),
        "the percent-encoded topic is the one the gateway publishes"
    );

    let raw = one_attr(
        "demo/plant/line",
        "gw_s7",
        "s7",
        &format!("raw/gw_s7/s7/{node}"),
    );
    let findings = check(&raw, &[], &configs([&gw]), &writable());
    assert!(
        matches!(findings.as_slice(), [Finding::TagNotCollected { .. }]),
        "an unescaped / makes a different topic, with an extra level: {findings:?}"
    );
}

/// Modbus names a point by its tag's `name`, not its register address, so that
/// a register that moves keeps its topic.
#[test]
fn a_modbus_tag_is_matched_by_name() {
    let gw = config("schemas/examples/valid/gateway-config/modbus-press.json");

    let by_name = one_attr(
        "demo/press/shop",
        "gw_press_shop",
        "press1",
        "raw/gw_press_shop/press1/tonnage",
    );
    assert_eq!(
        check(&by_name, &[], &configs([&gw]), &writable()),
        Vec::new()
    );

    for wrong in ["100", "holding_register/100", "Tonnage"] {
        let m = one_attr(
            "demo/press/shop",
            "gw_press_shop",
            "press1",
            &format!("raw/gw_press_shop/press1/{wrong}"),
        );
        let findings = check(&m, &[], &configs([&gw]), &writable());
        assert!(
            matches!(findings.as_slice(), [Finding::TagNotCollected { .. }]),
            "{wrong:?}: {findings:?}"
        );
    }
}

/// An ingest source has no tag list, so the most that can be said in advance
/// is whether its filter could ever deliver the topic.
#[test]
fn an_mqtt_ingest_attribute_is_matched_against_the_topic_filter() {
    let gw = config("schemas/examples/valid/gateway-config/mqtt-foreign-broker.json");
    let filter = gw["sources"][0]["mqtt"]["topic_filter"]
        .as_str()
        .expect("a topic filter");
    assert_eq!(filter, "site-b/weather/+/temperature", "the example moved");

    let inside = one_attr(
        "demo/site/b",
        "gw_site_b",
        "weather_station",
        "raw/gw_site_b/weather_station/site-b%2Fweather%2Froof%2Ftemperature",
    );
    assert_eq!(
        check(&inside, &[], &configs([&gw]), &writable()),
        Vec::new()
    );

    for outside in [
        "site-b%2Fweather%2Froof%2Fhumidity",
        "site-b%2Fweather%2Froof%2Fnorth%2Ftemperature",
        "site-b%2Fweather%2Ftemperature",
    ] {
        let m = one_attr(
            "demo/site/b",
            "gw_site_b",
            "weather_station",
            &format!("raw/gw_site_b/weather_station/{outside}"),
        );
        let findings = check(&m, &[], &configs([&gw]), &writable());
        assert!(
            matches!(findings.as_slice(), [Finding::TagNotCollected { .. }]),
            "{outside:?} is outside {filter:?}: {findings:?}"
        );
    }
}

/// A protocol a later build adds must not be reported as unreachable by an
/// older one: silence would read as "fine", and "not collected" would be a
/// claim this build cannot support.
#[test]
fn a_protocol_this_build_does_not_know_is_reported_as_such() {
    let gw = serde_json::json!({
        "revision": 1,
        "gateway_id": "gw_future",
        "sources": [{ "source_id": "drive", "protocol": "ethernet_ip" }]
    });
    let m = one_attr(
        "demo/plant/line",
        "gw_future",
        "drive",
        "raw/gw_future/drive/Speed",
    );

    let findings = check(&m, &[], &configs([&gw]), &writable());
    assert_eq!(
        findings,
        vec![Finding::ProtocolUnknown {
            attr: 1,
            gateway: "gw_future".to_string(),
            source: "drive".to_string(),
            protocol: "ethernet_ip".to_string(),
        }]
    );
    assert!(!findings[0].refuses(), "an unknown protocol may not refuse");
}

/// The test stack's broker grants the engine `topic write demo/#` and nothing
/// else, so a line authored outside it computes values the broker refuses.
#[test]
fn a_root_outside_the_writable_prefixes_is_warned_about() {
    let gw = config("deploy/rig-gateway-config.json");
    let m = one_attr(
        "plant/line1",
        "gw_lab_1",
        "rig_plc",
        "raw/gw_lab_1/rig_plc/ns=2;s=MagazineA.PartPresent",
    );
    let findings = check(&m, &[], &configs([&gw]), &writable());
    assert_eq!(
        findings,
        vec![Finding::RootNotWritable {
            root: "plant/line1".to_string(),
            writable: writable(),
        }]
    );
}

/// Level by level, not by string: the broker would not let `demonstration/...`
/// through on a `demo/#` grant, and neither may this.
#[test]
fn a_prefix_matches_whole_levels_only() {
    let gw = config("deploy/rig-gateway-config.json");
    for root in ["demonstration/line1", "demoline/1"] {
        let m = one_attr(
            root,
            "gw_lab_1",
            "rig_plc",
            "raw/gw_lab_1/rig_plc/ns=2;s=MagazineA.PartPresent",
        );
        let findings = check(&m, &[], &configs([&gw]), &writable());
        assert!(
            findings
                .iter()
                .any(|f| matches!(f, Finding::RootNotWritable { .. })),
            "{root:?} is not under demo/: {findings:?}"
        );
    }
    // And the prefix itself is writable, not only what is under it.
    let m = one_attr(
        "demo",
        "gw_lab_1",
        "rig_plc",
        "raw/gw_lab_1/rig_plc/ns=2;s=MagazineA.PartPresent",
    );
    assert!(
        !check(&m, &[], &configs([&gw]), &writable())
            .iter()
            .any(|f| matches!(f, Finding::RootNotWritable { .. })),
        "the granted prefix is itself writable"
    );
}

/// No list configured means the check cannot be made, not that every root is
/// forbidden. Warning on everything would train people to ignore warnings.
#[test]
fn no_configured_prefixes_means_the_writability_check_is_not_made() {
    let gw = config("deploy/rig-gateway-config.json");
    let m = one_attr(
        "anywhere/at/all",
        "gw_lab_1",
        "rig_plc",
        "raw/gw_lab_1/rig_plc/ns=2;s=MagazineA.PartPresent",
    );
    assert_eq!(check(&m, &[], &configs([&gw]), &[]), Vec::new());
}

/// The one finding that refuses. Two active models publishing one topic each
/// keep their own `seq`, the historian's dedup index drops whichever lands
/// second, and the retained state topic flaps between them -- so this corrupts
/// data rather than merely producing none.
///
/// Across roots it takes nested roots to happen, since every published path
/// sits under its model's root. That is the realistic case: a line authored
/// under a site that someone had already modelled whole.
#[test]
fn a_topic_collision_with_another_lines_model_refuses() {
    let gw = config("deploy/rig-gateway-config.json");
    let shared = "demo/site/line1/machine/state/value";

    let mut site = one_attr(
        "demo/site",
        "gw_lab_1",
        "rig_plc",
        "raw/gw_lab_1/rig_plc/ns=2;s=MagazineA.PartPresent",
    );
    site.revision = "site-1".to_string();
    site.attributes[0].path = shared.to_string();

    let mut line = one_attr(
        "demo/site/line1",
        "gw_lab_1",
        "rig_plc",
        "raw/gw_lab_1/rig_plc/ns=2;s=MagazineA.PartPresent",
    );
    line.revision = "line-1".to_string();
    line.attributes[0].path = shared.to_string();

    let findings = check(
        &line,
        std::slice::from_ref(&site),
        &configs([&gw]),
        &writable(),
    );
    assert_eq!(
        findings,
        vec![Finding::TopicCollision {
            path: shared.to_string(),
            revision: "site-1".to_string(),
            root: "demo/site".to_string(),
        }]
    );
    assert!(findings[0].refuses(), "a collision has to refuse");
}

/// A new revision of the same line is not a collision: activating it retires
/// the current one in the same transaction, so the two never run together. If
/// this warned, nothing could ever be revised.
#[test]
fn another_revision_of_the_same_line_is_not_a_collision() {
    let gw = config("deploy/rig-gateway-config.json");
    let mut current = fixture("rig.json");
    current.revision = "rig-1".to_string();
    let mut next = current.clone();
    next.revision = "rig-2".to_string();

    let findings = check(
        &next,
        std::slice::from_ref(&current),
        &configs([&gw]),
        &writable(),
    );
    assert_eq!(
        findings,
        Vec::new(),
        "a revision of one line collides with nothing: {findings:?}"
    );
}

/// The collision check covers every topic a model publishes, not only its
/// attributes: an event topic claimed twice has the same consequence.
#[test]
fn an_event_topic_claimed_by_two_models_is_a_collision() {
    let gw = config("deploy/rig-gateway-config.json");

    let mut line = one_attr(
        "demo/site/line1",
        "gw_lab_1",
        "rig_plc",
        "raw/gw_lab_1/rig_plc/ns=2;s=MagazineA.PartPresent",
    );
    line.revision = "line-1".to_string();
    line.attributes[0].kind = AttrKind::Boolean;
    line.rules = vec![Rule {
        id: RuleId(1),
        attr: AttrId(1),
        kind: RuleKind::RisingEdge,
        event: "part_sorted".to_string(),
    }];

    // An enclosing root with an attribute at the event's own topic. A KPI
    // could not be put there -- every KPI path sits under its own root -- but
    // an attribute of the enclosing model can.
    let mut site = one_attr(
        "demo/site",
        "gw_lab_1",
        "rig_plc",
        "raw/gw_lab_1/rig_plc/ns=2;s=MagazineA.PartPresent",
    );
    site.revision = "site-1".to_string();
    site.attributes[0].path = "demo/site/line1/events/part_sorted".to_string();

    let findings = check(
        &line,
        std::slice::from_ref(&site),
        &configs([&gw]),
        &writable(),
    );
    assert_eq!(
        findings,
        vec![Finding::TopicCollision {
            path: "demo/site/line1/events/part_sorted".to_string(),
            revision: "site-1".to_string(),
            root: "demo/site".to_string(),
        }],
        "the event topic is published by both"
    );
}

/// A configuration retained under one gateway's topic but addressed to
/// another is refused outright by the gateway reading it
/// (`gateway/internal/config.Validate`), so that gateway collects nothing --
/// which is a different thing from missing one tag, and worth saying as such.
#[test]
fn a_config_addressed_to_another_gateway_is_named_as_the_mismatch_it_is() {
    let mut gw = config("deploy/rig-gateway-config.json");
    let model = fixture("rig.json");
    gw["gateway_id"] = Value::from("gw_somewhere_else");

    // Keyed under the gateway the model names, as the retained topic would be.
    let mut configs = Configs::new();
    configs.insert("gw_lab_1".to_string(), gw);

    let findings = check(&model, &[], &configs, &writable());
    assert_eq!(findings.len(), model.attributes.len());
    assert!(
        findings.iter().all(|f| matches!(
            f,
            Finding::GatewayIdMismatch { gateway, declared, .. }
                if gateway == "gw_lab_1" && declared == "gw_somewhere_else"
        )),
        "{findings:?}"
    );
    assert!(!findings.iter().any(Finding::refuses));
}

/// A retained document with no `gateway_id` is schema-invalid -- the field is
/// required -- and the gateway refuses it for the same reason it refuses one
/// addressed elsewhere. It is reported the same way, with the absence shown
/// rather than filled in, since what the person needs to see is that nothing
/// on that topic is addressed to their gateway.
#[test]
fn a_config_with_no_gateway_id_is_reported_with_the_absence_shown() {
    let mut gw = config("deploy/rig-gateway-config.json");
    let model = fixture("rig.json");
    gw.as_object_mut().expect("an object").remove("gateway_id");

    let mut configs = Configs::new();
    configs.insert("gw_lab_1".to_string(), gw);

    let findings = check(&model, &[], &configs, &writable());
    assert!(
        findings.iter().all(|f| matches!(
            f,
            Finding::GatewayIdMismatch { declared, .. } if declared.is_empty()
        )),
        "{findings:?}"
    );
    assert_eq!(findings.len(), model.attributes.len());
}
