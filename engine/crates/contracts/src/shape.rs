//! The gateway-configuration rules the schema deliberately does not express.
//!
//! The same rules as `gateway/internal/contracts/source.go`, in the language
//! the control API is written in, and held to that file's verdicts by
//! `tests/shape_parity.rs` over vectors the Go validator generates.
//!
//! **Why there are two of them.** The gateway is what runs a configuration, so
//! its validator is the contract; the control API refuses a configuration
//! *before* publishing it, because publishing it and leaving the
//! gateway to report `rejected` seconds later would put the failure on a topic
//! the person who wrote it is not watching. One implementation cannot be in
//! two processes, so the cost is two, and the vectors are what keep that cost
//! at "they agree" rather than "they looked similar in December".
//!
//! **Why the rules are here and not in the schema.** The natural spelling is
//! `oneOf` or `if`/`then`. Neither may be used in a schema this repository
//! generates from: `go-jsonschema` silently drops every `oneOf` branch and
//! emits `interface{}` for `if`/`then`, while the runtime validator honours
//! both -- so a document validates and is then decoded into a struct missing
//! the fields its branch carried, with no error raised anywhere. CLAUDE.md
//! records the evidence.
//!
//! This file is hand-written and lives beside the generated modules on
//! purpose, mirroring the Go package's layout, so that the two halves of one
//! contract are found in one place in both languages.

use std::sync::OnceLock;

use serde_json::Value;

use crate::gateway_config::{
    GatewayConfig, ModbusTagArea, ModbusTagType, ModbusTcpSettings, MqttSettings,
    MqttSettingsPayload, MqttSettingsType, Source, SourceProtocol,
};

/// The schema is embedded rather than read from disk: the control API runs in
/// a container with no repository checkout, and a validator that silently
/// found no schema would accept anything.
const GATEWAY_CONFIG_SCHEMA: &str = include_str!("../../../../schemas/gateway-config.schema.json");

fn compile(schema: &str) -> jsonschema::Validator {
    let doc: Value = serde_json::from_str(schema).expect("the embedded schema is JSON");
    jsonschema::options()
        // draft 2020-12 treats `format` as an annotation unless assertion
        // is on. This is a wire contract.
        .should_validate_formats(true)
        .build(&doc)
        .expect("the embedded schema compiles")
}

fn schema() -> &'static jsonschema::Validator {
    static VALIDATOR: OnceLock<jsonschema::Validator> = OnceLock::new();
    VALIDATOR.get_or_init(|| compile(GATEWAY_CONFIG_SCHEMA))
}

/// The schema alone, for a configuration of `egress`. The rules beside it are
/// applied to each destination and route as somebody saves it.
pub fn validate_egress(doc: &Value) -> Result<(), Vec<String>> {
    static VALIDATOR: OnceLock<jsonschema::Validator> = OnceLock::new();
    let errors: Vec<String> = VALIDATOR
        .get_or_init(|| {
            compile(include_str!(
                "../../../../schemas/egress-config.schema.json"
            ))
        })
        .iter_errors(doc)
        .map(|e| e.to_string())
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// The whole acceptance path for a submitted configuration: the schema, then
/// the decode, then the rules below.
///
/// One call, because all three must pass before a gateway will run a document
/// and the caller does not care which layer refused -- only the API's own
/// response does, and it can tell from the messages. Running them in this
/// order matters: the schema catches what the decoder does not (unknown
/// fields, duplicated tags), the decode applies the schema's declared defaults,
/// and the rules then run on the configuration the drivers will actually see.
/// It is `gateway/internal/config.Parse` in Rust, minus the parts that depend
/// on the gateway's own environment.
pub fn validate_document(doc: &Value) -> Result<GatewayConfig, Vec<String>> {
    let errors: Vec<String> = schema().iter_errors(doc).map(|e| e.to_string()).collect();
    if !errors.is_empty() {
        return Err(errors);
    }
    // Decoding after the schema has passed, so a failure here is a constraint
    // the generated types express and the schema does not, rather than a
    // malformed document.
    let config: GatewayConfig = serde_json::from_value(doc.clone())
        .map_err(|e| vec![format!("the document does not decode: {e}")])?;
    validate_config(&config)?;
    Ok(config)
}

/// This platform's own namespaces on its own broker.
///
/// `raw/` is the loop: a gateway collecting from it republishes into it,
/// including its own output, which it then collects again. `_meta/` and
/// `config/` are quieter but no better -- a gateway's own health and desired
/// configuration rewritten as device data and stored as history.
const RESERVED: [&str; 3] = ["raw", "_meta", "config"];

/// Every problem with a configuration, or `Ok(())`.
///
/// Every problem rather than the first, unlike the gateway's, which returns
/// one error because it is reporting to a log. This one answers an editor, and
/// a person fixing a configuration one refusal per round trip is the thing a
/// write API exists to stop. The vectors hold the two to the same *verdict*,
/// which is the contract; the count and the wording are not.
pub fn validate_config(c: &GatewayConfig) -> Result<(), Vec<String>> {
    let mut problems = Vec::new();
    let mut seen: Vec<&str> = Vec::new();

    for s in &c.sources {
        let id = s.source_id.as_str();
        if seen.contains(&id) {
            // Source ids become raw topics, so two sources sharing one would
            // publish two devices' readings to one topic.
            problems.push(format!("two sources are both named {id:?}"));
        } else {
            seen.push(id);
        }
        validate_source(s, &mut problems);
    }

    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

fn validate_source(s: &Source, problems: &mut Vec<String>) {
    let id = s.source_id.as_str();
    // The pairing is checked first and the settings are checked anyway: a
    // source carrying both an `opcua` block and a `modbus_tcp` one has two
    // things wrong with it, and reporting only the first would hide the
    // second until the next round trip.
    exactly_one_settings_block(s, problems);
    if let Some(m) = &s.mqtt {
        for p in validate_mqtt(m) {
            problems.push(format!("source {id}: {p}"));
        }
    }
    if let Some(m) = &s.modbus_tcp {
        for p in validate_modbus(m) {
            problems.push(format!("source {id}: {p}"));
        }
    }
}

/// Exactly one settings object, and it must be the one `protocol` names.
///
/// This is the rule the whole file exists for. A source whose `protocol` says
/// `modbus_tcp` and whose only settings block is `opcua` would be started by
/// the Modbus driver with no registers at all, and nothing anywhere would say
/// why.
fn exactly_one_settings_block(s: &Source, problems: &mut Vec<String>) {
    let id = s.source_id.as_str();
    let mut present: Vec<&str> = Vec::new();
    if s.opcua.is_some() {
        present.push("opcua");
    }
    if s.modbus_tcp.is_some() {
        present.push("modbus_tcp");
    }
    if s.mqtt.is_some() {
        present.push("mqtt");
    }

    let want = match s.protocol {
        SourceProtocol::Opcua => "opcua",
        SourceProtocol::ModbusTcp => "modbus_tcp",
        SourceProtocol::Mqtt => "mqtt",
    };
    match present.len() {
        0 => problems.push(format!(
            "source {id}: protocol is {want:?} but there is no {want:?} settings object"
        )),
        1 if present[0] != want => problems.push(format!(
            "source {id}: protocol is {want:?} but the settings object is {:?}; \
             the two must name the same driver",
            present[0]
        )),
        1 => {}
        n => problems.push(format!(
            "source {id}: {n} settings objects ({}) but a source speaks one protocol",
            present.join(", ")
        )),
    }
}

/// Whether a topic filter could match any topic inside a reserved namespace.
///
/// Filter matching, not string matching. `#` alone matches everything, `+/x`
/// matches `raw/x`, and `raw` with no slash matches only the topic `raw`,
/// which is not inside the namespace at all. Comparing prefixes as text gets
/// every one of those wrong.
///
/// Public, and named rather than copied, because discovery asks the same
/// question of a filter somebody typed into a browse. Two implementations of
/// "could this reach our own namespaces" would be two chances to get the
/// wildcard cases wrong, and the one in the browse path is the one nobody
/// would think to test.
pub fn matches_reserved_filter(filter: &str) -> Option<&'static str> {
    matches_reserved(filter)
}

fn matches_reserved(filter: &str) -> Option<&'static str> {
    RESERVED
        .iter()
        .copied()
        .find(|first| filter_can_match(filter, first))
}

/// Whether `filter` could match some topic whose first level is `first`.
fn filter_can_match(filter: &str, first: &str) -> bool {
    if filter.is_empty() {
        return false;
    }
    let mut levels = filter.split('/');
    let head = levels.next().unwrap_or_default();
    // `#` matches the whole tree from here, deeper levels included.
    if head == "#" {
        return true;
    }
    // `+` matches any single level, so it matches this one -- but it must
    // still reach something below it to be *inside* the namespace. The same
    // goes for a literal first level: a filter of exactly `raw` matches the
    // single topic `raw`, which this platform never publishes to.
    if head == "+" || head == first {
        return levels.next().is_some();
    }
    false
}

fn validate_mqtt(m: &MqttSettings) -> Vec<String> {
    let mut problems = Vec::new();
    let filter = m.topic_filter.as_str();
    if let Some(prefix) = matches_reserved(filter) {
        problems.push(format!(
            "topic_filter {filter:?} can match this platform's own {prefix}/ namespace; \
             a gateway collecting from there republishes the platform's traffic as \
             device data, and from raw/ it collects its own output"
        ));
    }

    let pointer = m.pointer.as_ref().map(|p| p.as_str()).unwrap_or("");
    match m.payload {
        MqttSettingsPayload::JsonPointer if pointer.is_empty() => {
            problems.push("payload is json_pointer but no pointer is given".to_string());
        }
        MqttSettingsPayload::JsonPointer => {}
        _ if !pointer.is_empty() => {
            problems.push(format!(
                "pointer is set but payload is {:?}, which does not use one",
                payload_name(&m.payload)
            ));
        }
        _ => {}
    }

    // `type` has no default on purpose. A foreign broker's messages are
    // whatever that broker's owner decided, and a defaulted Double would have
    // the gateway decide for them -- then publish every string payload as a
    // null with quality bad and call the configuration valid.
    match (&m.payload, &m.type_) {
        (MqttSettingsPayload::RawString, Some(t)) if *t != MqttSettingsType::String => {
            problems.push(format!(
                "payload is raw_string but type is {:?}; raw_string takes the body as \
                 a string and has no JSON type to convert from",
                type_name(t)
            ));
        }
        (MqttSettingsPayload::RawString, _) => {}
        (payload, None) => {
            problems.push(format!(
                "payload is {:?} but no type is given; the declared type is what a \
                 message is checked against, so there is nothing to check without it",
                payload_name(payload)
            ));
        }
        (_, Some(_)) => {}
    }
    problems
}

/// How many 16-bit registers a Modbus type occupies.
///
/// `None` for a type this build does not know, which is load-bearing:
/// `validate_modbus` refuses it, so a type added to the schema and not added
/// here is refused at configuration time rather than read as one register and
/// returned as a plausible wrong number.
pub fn words_for(t: &ModbusTagType) -> Option<u32> {
    match t {
        ModbusTagType::Bool | ModbusTagType::Int16 | ModbusTagType::Uint16 => Some(1),
        ModbusTagType::Int32 | ModbusTagType::Uint32 | ModbusTagType::Float32 => Some(2),
        ModbusTagType::Int64 | ModbusTagType::Uint64 | ModbusTagType::Float64 => Some(4),
    }
}

fn validate_modbus(m: &ModbusTcpSettings) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen: Vec<&str> = Vec::new();

    for t in &m.tags {
        let name = t.name.as_str();
        if seen.contains(&name) {
            // Names become raw topics, so two tags sharing one would publish
            // to the same topic and the newer would look like a correction of
            // the older.
            problems.push(format!("two tags are both named {name:?}"));
        } else {
            seen.push(name);
        }

        let bit_area = matches!(t.area, ModbusTagArea::Coil | ModbusTagArea::DiscreteInput);
        let is_bool = t.type_ == ModbusTagType::Bool;
        if bit_area != is_bool {
            let area = area_name(&t.area);
            problems.push(format!(
                "tag {name} is {area} of type {}: {area} holds single bits and carries \
                 only bool, while the register areas carry everything but bool",
                type_label(&t.type_)
            ));
        }

        let Some(words) = words_for(&t.type_) else {
            problems.push(format!(
                "tag {name} is of type {}, whose register width is not known here",
                type_label(&t.type_)
            ));
            continue;
        };
        // In u32: a multi-word read that runs off the end of the address space
        // would be an exception response every poll, forever, and the sum of a
        // u16 address and a width does not fit a u16.
        if u32::from(t.address) + words - 1 > 65535 {
            problems.push(format!(
                "tag {name} at address {} is a {} spanning {words} registers, \
                 which runs past 65535",
                t.address,
                type_label(&t.type_)
            ));
        }
    }
    problems
}

fn payload_name(p: &MqttSettingsPayload) -> &'static str {
    match p {
        MqttSettingsPayload::JsonValue => "json_value",
        MqttSettingsPayload::JsonPointer => "json_pointer",
        MqttSettingsPayload::RawString => "raw_string",
    }
}

fn type_name(t: &MqttSettingsType) -> &'static str {
    match t {
        MqttSettingsType::Boolean => "Boolean",
        MqttSettingsType::Int64 => "Int64",
        MqttSettingsType::Double => "Double",
        MqttSettingsType::String => "String",
    }
}

fn area_name(a: &ModbusTagArea) -> &'static str {
    match a {
        ModbusTagArea::Coil => "coil",
        ModbusTagArea::DiscreteInput => "discrete_input",
        ModbusTagArea::HoldingRegister => "holding_register",
        ModbusTagArea::InputRegister => "input_register",
    }
}

fn type_label(t: &ModbusTagType) -> &'static str {
    match t {
        ModbusTagType::Bool => "bool",
        ModbusTagType::Int16 => "int16",
        ModbusTagType::Uint16 => "uint16",
        ModbusTagType::Int32 => "int32",
        ModbusTagType::Uint32 => "uint32",
        ModbusTagType::Int64 => "int64",
        ModbusTagType::Uint64 => "uint64",
        ModbusTagType::Float32 => "float32",
        ModbusTagType::Float64 => "float64",
    }
}
