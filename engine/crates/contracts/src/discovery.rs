//! The discovery rules the schemas deliberately do not express.
//!
//! The same rules as `gateway/internal/contracts/discovery.go`, in the
//! language the control API is written in, and for the same reason `shape.rs`
//! exists in two languages: the gateway is what runs a browse, so its
//! validator is the contract, but the control API refuses a request *before*
//! publishing it, because a request published and refused comes back on a
//! topic the person who wrote it is not watching.
//!
//! Why the rules are not in the schemas: `oneOf` and `if`/`then` may not be
//! used in a schema this repository generates from. See `shape.rs` for the
//! evidence, and `discovery-response.schema.json` for the second generator
//! defect these schemas ran into -- an optional array serialises the same
//! whether it is empty or absent, which is why `nodes` is required.

use std::sync::OnceLock;

use serde_json::Value;

use crate::discovery_request::{DiscoveryRequest, DiscoveryRequestMode, DiscoveryRequestProtocol};
use crate::discovery_response::{DiscoveryResponse, DiscoveryResponseStatus};

const REQUEST_SCHEMA: &str = include_str!("../../../../schemas/discovery-request.schema.json");
const RESPONSE_SCHEMA: &str = include_str!("../../../../schemas/discovery-response.schema.json");

fn compile(name: &'static str, text: &str) -> jsonschema::Validator {
    let doc: Value = serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("the embedded {name} schema is JSON: {e}"));
    jsonschema::options()
        // draft 2020-12 treats `format` as an annotation unless assertion is
        // on. `ts` is a wire contract.
        .should_validate_formats(true)
        .build(&doc)
        .unwrap_or_else(|e| panic!("the embedded {name} schema compiles: {e}"))
}

fn request_schema() -> &'static jsonschema::Validator {
    static V: OnceLock<jsonschema::Validator> = OnceLock::new();
    V.get_or_init(|| compile("discovery-request", REQUEST_SCHEMA))
}

fn response_schema() -> &'static jsonschema::Validator {
    static V: OnceLock<jsonschema::Validator> = OnceLock::new();
    V.get_or_init(|| compile("discovery-response", RESPONSE_SCHEMA))
}

/// The whole acceptance path for a discovery request: schema, decode, rules.
///
/// Every problem rather than the first, like `shape::validate_config` and for
/// the same reason: this answers an editor, and fixing a request one refusal
/// per round trip is what a write API exists to stop.
pub fn validate_request(doc: &Value) -> Result<DiscoveryRequest, Vec<String>> {
    let errors: Vec<String> = request_schema()
        .iter_errors(doc)
        .map(|e| e.to_string())
        .collect();
    if !errors.is_empty() {
        return Err(errors);
    }
    let req: DiscoveryRequest = serde_json::from_value(doc.clone())
        .map_err(|e| vec![format!("the document does not decode: {e}")])?;
    check_request(&req)?;
    Ok(req)
}

/// The rules the request schema cannot express.
pub fn check_request(r: &DiscoveryRequest) -> Result<(), Vec<String>> {
    let mut problems = Vec::new();
    exactly_one_connection_block(r, &mut problems);
    let id = r.source_id.as_str();
    match r.mqtt.as_ref().map(|m| m.topic_filter.as_ref()) {
        None => {}
        Some(None) => {
            if r.mode != DiscoveryRequestMode::Connect {
                problems.push(format!(
                    "source {id}: say which topics to listen to; a broker cannot say what it \
                     carries"
                ));
            }
        }
        Some(Some(filter)) => {
            if let Some(prefix) = crate::shape::matches_reserved_filter(filter.as_str()) {
                problems.push(format!(
                    "source {id}: topic_filter {:?} can match this platform's own {prefix}/ \
                     namespace; observing that is not device discovery, it is reading \
                     back this gateway's own output",
                    filter.as_str(),
                ));
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

/// Exactly one connection object, matching `protocol` -- except for
/// a browse over modbus_tcp, which carries none.
///
/// The asymmetry is the contract. Modbus TCP has no discovery, so there is
/// nothing to browse and no block to carry; a request to is answered with a
/// refusal, which is the answer the form shows as the reason it asks for a
/// register map by hand. Whether the device is there can be asked all the same.
fn exactly_one_connection_block(r: &DiscoveryRequest, problems: &mut Vec<String>) {
    let id = r.source_id.as_str();
    let mut present: Vec<&str> = Vec::new();
    if r.opcua.is_some() {
        present.push("opcua");
    }
    if r.mqtt.is_some() {
        present.push("mqtt");
    }
    if r.modbus_tcp.is_some() {
        present.push("modbus_tcp");
    }

    let browse = r.mode != DiscoveryRequestMode::Connect;
    if browse && r.protocol == DiscoveryRequestProtocol::ModbusTcp {
        if !present.is_empty() {
            problems.push(format!(
                "source {id}: protocol is \"modbus_tcp\", which has no discovery and \
                 takes no connection object, but {} is present",
                present.join(" and ")
            ));
        }
        return;
    }

    let want = match r.protocol {
        DiscoveryRequestProtocol::Opcua => "opcua",
        DiscoveryRequestProtocol::Mqtt => "mqtt",
        DiscoveryRequestProtocol::ModbusTcp => "modbus_tcp",
    };
    match present.len() {
        0 => problems.push(format!(
            "source {id}: protocol is {want:?} but there is no {want:?} connection object"
        )),
        1 if present[0] != want => problems.push(format!(
            "source {id}: protocol is {want:?} but the connection object is {:?}; \
             the two must name the same driver",
            present[0]
        )),
        1 => {}
        n => problems.push(format!(
            "source {id}: {n} connection objects ({}) but a request browses one device",
            present.join(", ")
        )),
    }
}

/// The whole acceptance path for a gateway's answer.
///
/// Checked on receipt, not only where it is built. A gateway builds its own
/// responses and could be trusted with them, but this service reads them off a
/// broker that any holder of a gateway's certificate may publish to, and a
/// response claiming `ok` with no nodes and no error would show a person an
/// empty address space and no reason for it.
pub fn validate_response(doc: &Value) -> Result<DiscoveryResponse, Vec<String>> {
    let errors: Vec<String> = response_schema()
        .iter_errors(doc)
        .map(|e| e.to_string())
        .collect();
    if !errors.is_empty() {
        return Err(errors);
    }
    let res: DiscoveryResponse = serde_json::from_value(doc.clone())
        .map_err(|e| vec![format!("the document does not decode: {e}")])?;
    check_response(&res)?;
    Ok(res)
}

/// The one pairing the response schema leaves to hand: `status` against
/// `error`.
pub fn check_response(r: &DiscoveryResponse) -> Result<(), Vec<String>> {
    let mut problems = Vec::new();

    let reason = r.error.as_ref().map(|e| e.as_str().trim()).unwrap_or("");
    match r.status {
        DiscoveryResponseStatus::Ok => {
            if !reason.is_empty() {
                problems.push(format!(
                    "status is \"ok\" but an error is given ({reason:?}); a discovery \
                     either succeeded or has a reason it did not"
                ));
            }
        }
        DiscoveryResponseStatus::Refused | DiscoveryResponseStatus::Failed => {
            let status = match r.status {
                DiscoveryResponseStatus::Refused => "refused",
                _ => "failed",
            };
            if reason.is_empty() {
                problems.push(format!(
                    "status is {status:?} but no error is given; a refusal a person \
                     cannot read is a blank panel"
                ));
            }
            if !r.nodes.is_empty() {
                problems.push(format!(
                    "status is {status:?} but {} nodes are listed; nothing was discovered",
                    r.nodes.len()
                ));
            }
        }
    }

    // Addresses become raw topics once chosen, so two nodes sharing one would
    // offer a person two entries that collect to the same place.
    let mut seen: Vec<&str> = Vec::new();
    for n in &r.nodes {
        let address = n.address.as_str();
        if seen.contains(&address) {
            problems.push(format!(
                "two discovered nodes are both at address {address:?}"
            ));
        } else {
            seen.push(address);
        }

        // `seen` counts messages observed and `sample` is one of them. One
        // without the other is half a fact: "seen 400 times" beside no
        // payload, or a payload beside no count.
        let has_sample = n.sample.as_ref().map(|s| !s.as_str().is_empty()) == Some(true);
        // `seen` is a NonZero in the generated type, so its presence is the
        // whole question: the schema's minimum of 1 already rules out a zero.
        let has_seen = n.seen.is_some();
        if has_sample != has_seen {
            problems.push(format!(
                "node {address:?} carries {} but not the other; observation produces both",
                if has_sample {
                    "a sample"
                } else {
                    "a seen count"
                }
            ));
        }
    }

    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn opcua_request() -> Value {
        json!({
            "gateway_id": "gw_lab_1",
            "correlation_id": "0f8c2a4b6d1e3f50",
            "source_id": "rig_plc",
            "protocol": "opcua",
            "opcua": {
                "endpoint": "opc.tcp://testserver:4840",
                "security_policy": "Basic256Sha256",
                "security_mode": "SignAndEncrypt"
            }
        })
    }

    fn mqtt_request(filter: &str) -> Value {
        json!({
            "gateway_id": "gw_site_b",
            "correlation_id": "4d9e7b1a2c8f6035",
            "source_id": "weather_station",
            "protocol": "mqtt",
            "mqtt": {
                "broker_url": "mqtts://sensors.site-b.example:8883",
                "topic_filter": filter
            }
        })
    }

    #[test]
    fn a_matching_pair_is_accepted() {
        validate_request(&opcua_request()).expect("a matching opcua pair");
        validate_request(&mqtt_request("site-b/#")).expect("a matching mqtt pair");
    }

    #[test]
    fn the_connection_must_be_the_one_the_protocol_names() {
        let mut no_block = opcua_request();
        no_block.as_object_mut().unwrap().remove("opcua");
        let problems = validate_request(&no_block).expect_err("no connection object");
        assert!(
            problems
                .iter()
                .any(|p| p.contains("no \"opcua\" connection")),
            "got {problems:?}"
        );

        let mut wrong_block = opcua_request();
        wrong_block.as_object_mut().unwrap().remove("opcua");
        wrong_block["mqtt"] = mqtt_request("site-b/#")["mqtt"].clone();
        let problems = validate_request(&wrong_block).expect_err("the wrong connection object");
        assert!(
            problems.iter().any(|p| p.contains("same driver")),
            "got {problems:?}"
        );

        let mut both = opcua_request();
        both["mqtt"] = mqtt_request("site-b/#")["mqtt"].clone();
        let problems = validate_request(&both).expect_err("two connection objects");
        assert!(
            problems.iter().any(|p| p.contains("browses one device")),
            "got {problems:?}"
        );
    }

    #[test]
    fn modbus_carries_no_connection() {
        let bare = json!({
            "gateway_id": "gw1",
            "correlation_id": "a1b2c3d4e5f60718",
            "source_id": "press_meter",
            "protocol": "modbus_tcp"
        });
        validate_request(&bare).expect("a bare modbus_tcp request is the whole contract");

        let mut with_one = bare.clone();
        with_one["opcua"] = opcua_request()["opcua"].clone();
        let problems = validate_request(&with_one).expect_err("modbus with a connection");
        assert!(
            problems.iter().any(|p| p.contains("has no discovery")),
            "got {problems:?}"
        );
    }

    #[test]
    fn only_a_browse_of_a_broker_needs_a_topic() {
        let mut r = mqtt_request("");
        r["mqtt"].as_object_mut().unwrap().remove("topic_filter");
        r["mode"] = json!("connect");
        validate_request(&r).expect("a broker can be tried without a topic");
        r["mode"] = json!("browse");
        let problems = validate_request(&r).expect_err("nothing to listen to");
        assert!(problems[0].contains("which topics"), "got {problems:?}");
    }

    #[test]
    fn a_filter_into_our_own_namespaces_is_refused() {
        for filter in [
            "#",
            "raw/#",
            "raw/+/+",
            "+/gw1/#",
            "config/+/desired",
            "_meta/#",
        ] {
            let problems = validate_request(&mqtt_request(filter))
                .expect_err(&format!("{filter} reaches our own namespaces"));
            assert!(
                problems.iter().any(|p| p.contains("not device discovery")),
                "{filter}: got {problems:?}"
            );
        }
        for filter in ["site-b/#", "plant/+/temperature", "raw"] {
            validate_request(&mqtt_request(filter))
                .unwrap_or_else(|p| panic!("{filter} is outside our namespaces: {p:?}"));
        }
    }

    fn ok_response() -> Value {
        json!({
            "gateway_id": "gw_lab_1",
            "correlation_id": "0f8c2a4b6d1e3f50",
            "source_id": "rig_plc",
            "protocol": "opcua",
            "status": "ok",
            "ts": "2026-12-18T09:14:02Z",
            "nodes": []
        })
    }

    /// An empty list is a real answer -- a folder with no children, a filter
    /// nobody published on -- and it is the shape the gateway itself produces.
    #[test]
    fn an_empty_discovery_is_a_success() {
        validate_response(&ok_response()).expect("ok with no nodes is an empty folder");
    }

    #[test]
    fn status_is_paired_with_error() {
        let mut ok_with_error = ok_response();
        ok_with_error["error"] = json!("connect: i/o timeout");
        validate_response(&ok_with_error).expect_err("a success carrying an error");

        for status in ["refused", "failed"] {
            let mut no_reason = ok_response();
            no_reason["status"] = json!(status);
            let problems = validate_response(&no_reason).unwrap_err();
            assert!(
                problems.iter().any(|p| p.contains("blank panel")),
                "{status} with no error: got {problems:?}"
            );

            let mut with_nodes = ok_response();
            with_nodes["status"] = json!(status);
            with_nodes["error"] = json!("something went wrong");
            with_nodes["nodes"] = json!([{
                "address": "ns=2;s=A", "name": "A",
                "has_children": false, "readable": true
            }]);
            let problems = validate_response(&with_nodes).unwrap_err();
            assert!(
                problems
                    .iter()
                    .any(|p| p.contains("nothing was discovered")),
                "{status} listing nodes: got {problems:?}"
            );
        }
    }

    #[test]
    fn duplicate_addresses_are_refused() {
        let mut doc = ok_response();
        doc["nodes"] = json!([
            {"address": "ns=2;s=A", "name": "A", "has_children": false, "readable": true},
            {"address": "ns=2;s=A", "name": "again", "has_children": false, "readable": true}
        ]);
        let problems = validate_response(&doc).expect_err("two nodes at one address");
        assert!(
            problems.iter().any(|p| p.contains("ns=2;s=A")),
            "the error must name the address, got {problems:?}"
        );
    }

    #[test]
    fn a_sample_and_its_count_travel_together() {
        let mut both = ok_response();
        both["nodes"] = json!([{
            "address": "plant/a", "name": "plant/a",
            "has_children": false, "readable": true,
            "sample": "18.4", "seen": 4
        }]);
        validate_response(&both).expect("a sample with its count is what observation produces");

        let mut sample_only = ok_response();
        sample_only["nodes"] = json!([{
            "address": "plant/a", "name": "plant/a",
            "has_children": false, "readable": true,
            "sample": "18.4"
        }]);
        validate_response(&sample_only).expect_err("a sample with no count");

        let mut count_only = ok_response();
        count_only["nodes"] = json!([{
            "address": "plant/a", "name": "plant/a",
            "has_children": false, "readable": true,
            "seen": 4
        }]);
        validate_response(&count_only).expect_err("a count with no sample");
    }

    /// `nodes` absent is not the same as `nodes` empty to a reader, and the
    /// schema requires it precisely because the two serialise alike. A
    /// document that leaves it out came from something that is not holding to
    /// this contract.
    #[test]
    fn a_response_without_nodes_at_all_is_refused() {
        let mut doc = ok_response();
        doc.as_object_mut().unwrap().remove("nodes");
        validate_response(&doc).expect_err("nodes is required, never absent");
    }
}
