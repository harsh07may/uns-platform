import assert from "node:assert/strict";
import { test } from "node:test";
import {
  blankDraft,
  blankModbusTag,
  blankSource,
  fromDocument,
  liveTags,
  problemsAt,
  problemsOf,
  readNumber,
  toDocument,
  typeForArea,
  typesFor,
  usesPointer,
  usesType,
  usesWordOrder,
  wordsFor,
  type Draft,
} from "./gatewayDraft.ts";

/** An OPC UA source that is complete, to vary one field at a time from. */
function good(): Draft {
  const draft = blankDraft("line_one", 4);
  draft.sources[0].opcua.endpoint = "opc.tcp://plc.example:4840";
  draft.sources[0].opcua.tags = ["ns=2;s=Pump/Speed"];
  return draft;
}

function modbusSource(): Draft {
  const draft = blankDraft("line_one", 1);
  const s = draft.sources[0];
  s.protocol = "modbus_tcp";
  s.modbus_tcp.host = "10.0.0.5";
  s.modbus_tcp.tags = [
    { name: "level", area: "holding_register", address: "40", type: "int16", word_order: "" },
  ];
  return draft;
}

function mqttSource(): Draft {
  const draft = blankDraft("line_one", 1);
  const s = draft.sources[0];
  s.protocol = "mqtt";
  s.mqtt.broker = "mqtts://foreign.example:8883";
  s.mqtt.topic_filter = "plant/+/temperature";
  s.mqtt.payload = "json_value";
  s.mqtt.type = "Double";
  return draft;
}

// --- the rule the whole file exists for ------------------------------------

test("only the settings block the protocol names is sent", () => {
  const draft = good();
  // Typed into Modbus, looked at MQTT, went back to OPC UA.
  draft.sources[0].modbus_tcp.host = "10.0.0.5";
  draft.sources[0].mqtt.broker = "mqtt://elsewhere:1883";
  const source = toDocument(draft).sources as Record<string, unknown>[];
  assert.deepEqual(Object.keys(source[0]).sort(), ["opcua", "protocol", "source_id"]);
});

test("switching protocol keeps what was typed in the other blocks", () => {
  const draft = good();
  draft.sources[0].modbus_tcp.host = "10.0.0.5";
  draft.sources[0].protocol = "modbus_tcp";
  assert.equal(draft.sources[0].opcua.endpoint, "opc.tcp://plc.example:4840");
  const source = (toDocument(draft).sources as Record<string, unknown>[])[0];
  assert.deepEqual(Object.keys(source).sort(), ["modbus_tcp", "protocol", "source_id"]);
});

// --- ids and revision ------------------------------------------------------

test("a gateway id with a hyphen is refused here rather than by the API", () => {
  const draft = good();
  draft.gateway_id = "line-one";
  assert.deepEqual(problemsAt(problemsOf(draft), "gateway_id"), [
    "a gateway id may hold only a-z, 0-9 and _",
  ]);
});

test("a blank gateway id is required, not malformed", () => {
  const draft = good();
  draft.gateway_id = "";
  assert.deepEqual(problemsAt(problemsOf(draft), "gateway_id"), ["this is required"]);
});

test("two sources with one id are caught before the publish", () => {
  const draft = good();
  draft.sources.push({ ...blankSource("source_1"), opcua: draft.sources[0].opcua });
  assert.deepEqual(problemsAt(problemsOf(draft), "sources.1.source_id"), [
    "another source is already named source_1",
  ]);
});

test("a revision below one is refused", () => {
  const draft = good();
  draft.revision = "0";
  assert.deepEqual(problemsAt(problemsOf(draft), "revision"), ["the smallest allowed is 1"]);
});

test("a complete draft has nothing wrong with it", () => {
  assert.deepEqual(problemsOf(good()), []);
  assert.deepEqual(problemsOf(modbusSource()), []);
  assert.deepEqual(problemsOf(mqttSource()), []);
});

test("a configuration with no sources at all is refused", () => {
  const draft = good();
  draft.sources = [];
  assert.deepEqual(problemsAt(problemsOf(draft), "sources"), [
    "a configuration needs at least one source",
  ]);
});

// --- numbers ---------------------------------------------------------------

test("a blank optional number is left out, not sent as zero", () => {
  assert.deepEqual(readNumber("queue_size", ""), {});
  const opcua = (toDocument(good()).sources as Record<string, unknown>[])[0].opcua;
  assert.equal("queue_size" in (opcua as Record<string, unknown>), false);
});

test("a blank required number is a problem, not a zero", () => {
  assert.deepEqual(readNumber("address", "  "), { message: "this is required" });
});

test("a number that is not whole is named rather than coerced", () => {
  assert.deepEqual(readNumber("port", "8.5"), { message: "8.5 is not a whole number" });
  assert.deepEqual(readNumber("port", "502x"), { message: "502x is not a whole number" });
});

test("surrounding spaces do not make a number malformed", () => {
  assert.deepEqual(readNumber("port", " 502 "), { value: 502 });
});

test("each bound is the schema's own", () => {
  assert.deepEqual(readNumber("queue_size", "10001"), { message: "the largest allowed is 10000" });
  assert.deepEqual(readNumber("unit_id", "256"), { message: "the largest allowed is 255" });
  assert.deepEqual(readNumber("unit_id", "0"), { value: 0 });
  assert.deepEqual(readNumber("poll_interval_ms", "9"), { message: "the smallest allowed is 10" });
  assert.deepEqual(readNumber("max_registers_per_read", "126"), {
    message: "the largest allowed is 125",
  });
  assert.deepEqual(readNumber("sampling_interval_ms", "0"), { value: 0 });
});

// --- OPC UA ----------------------------------------------------------------

test("an endpoint that is not opc.tcp is refused with the scheme named", () => {
  const draft = good();
  draft.sources[0].opcua.endpoint = "https://plc.example:4840";
  assert.deepEqual(problemsAt(problemsOf(draft), "sources.0.opcua.endpoint"), [
    "an OPC UA endpoint starts with opc.tcp://",
  ]);
});

test("blank node id rows are dropped, and a source of only blanks is refused", () => {
  assert.deepEqual(liveTags(["", "ns=2;i=5", "  "]), ["ns=2;i=5"]);
  const draft = good();
  draft.sources[0].opcua.tags = ["", "  "];
  assert.deepEqual(problemsAt(problemsOf(draft), "sources.0.opcua.tags"), [
    "a source with no node ids collects nothing",
  ]);
});

test("the secure policy is the default, because None needs the gateway's consent", () => {
  const opcua = (toDocument(good()).sources as Record<string, unknown>[])[0].opcua as Record<
    string,
    unknown
  >;
  assert.equal(opcua.security_policy, "Basic256Sha256");
  assert.equal(opcua.security_mode, "SignAndEncrypt");
});

test("an OPC UA source leaves out the credentials it was not given", () => {
  const opcua = (toDocument(good()).sources as Record<string, unknown>[])[0].opcua as Record<
    string,
    unknown
  >;
  assert.deepEqual(Object.keys(opcua).sort(), [
    "endpoint",
    "security_mode",
    "security_policy",
    "tags",
  ]);
});

// --- Modbus ----------------------------------------------------------------

test("a bit area offers only bool and a register area offers everything but", () => {
  assert.deepEqual(typesFor("coil"), ["bool"]);
  assert.deepEqual(typesFor("discrete_input"), ["bool"]);
  assert.equal(typesFor("holding_register").includes("bool"), false);
  assert.equal(typesFor("input_register").includes("float32"), true);
});

test("changing the area moves the type with it", () => {
  assert.equal(typeForArea("coil", "int16"), "bool");
  assert.equal(typeForArea("holding_register", "bool"), "int16");
  // Already valid, so left alone rather than reset to the first of the list.
  assert.equal(typeForArea("holding_register", "float64"), "float64");
});

test("the register width of each type is the one the gateway reads", () => {
  assert.equal(wordsFor("bool"), undefined);
  assert.equal(wordsFor("int16"), 1);
  assert.equal(wordsFor("uint16"), 1);
  assert.equal(wordsFor("int32"), 2);
  assert.equal(wordsFor("float32"), 2);
  assert.equal(wordsFor("int64"), 4);
  assert.equal(wordsFor("float64"), 4);
});

test("word order is asked for only where it means something", () => {
  assert.equal(usesWordOrder("int16"), false);
  assert.equal(usesWordOrder("bool"), false);
  assert.equal(usesWordOrder("int32"), true);
  assert.equal(usesWordOrder("float64"), true);
});

test("a word order typed for a single-word type is not sent", () => {
  const draft = modbusSource();
  draft.sources[0].modbus_tcp.tags[0].word_order = "little";
  const tags = (
    (toDocument(draft).sources as Record<string, unknown>[])[0].modbus_tcp as Record<
      string,
      unknown
    >
  ).tags as Record<string, unknown>[];
  assert.equal("word_order" in tags[0], false);
});

test("a word order on a multi-word type is sent as chosen", () => {
  const draft = modbusSource();
  draft.sources[0].modbus_tcp.tags[0].type = "float32";
  draft.sources[0].modbus_tcp.tags[0].word_order = "little";
  const tags = (
    (toDocument(draft).sources as Record<string, unknown>[])[0].modbus_tcp as Record<
      string,
      unknown
    >
  ).tags as Record<string, unknown>[];
  assert.equal(tags[0].word_order, "little");
});

test("a multi-word read that runs off the end of the address space is refused", () => {
  const draft = modbusSource();
  draft.sources[0].modbus_tcp.tags[0].type = "int64";
  draft.sources[0].modbus_tcp.tags[0].address = "65533";
  assert.deepEqual(problemsAt(problemsOf(draft), "sources.0.modbus_tcp.tags.0.address"), [
    "a int64 here spans 4 registers, which runs past 65535",
  ]);
});

test("the last address a type fits in is accepted", () => {
  const draft = modbusSource();
  draft.sources[0].modbus_tcp.tags[0].type = "int64";
  draft.sources[0].modbus_tcp.tags[0].address = "65532";
  assert.deepEqual(problemsAt(problemsOf(draft), "sources.0.modbus_tcp.tags.0.address"), []);
});

test("two registers with one name are caught, because names become topics", () => {
  const draft = modbusSource();
  draft.sources[0].modbus_tcp.tags.push({ ...blankModbusTag(), name: "level", address: "41" });
  assert.deepEqual(problemsAt(problemsOf(draft), "sources.0.modbus_tcp.tags.1.name"), [
    "another register is already named level",
  ]);
});

test("a register name with a space is refused", () => {
  const draft = modbusSource();
  draft.sources[0].modbus_tcp.tags[0].name = "tank level";
  assert.deepEqual(problemsAt(problemsOf(draft), "sources.0.modbus_tcp.tags.0.name"), [
    "a name may not hold spaces",
  ]);
});

test("a Modbus source with no host is refused", () => {
  const draft = modbusSource();
  draft.sources[0].modbus_tcp.host = "";
  assert.deepEqual(problemsAt(problemsOf(draft), "sources.0.modbus_tcp.host"), [
    "this is required",
  ]);
});

test("a Modbus source with no registers collects nothing and says so", () => {
  const draft = modbusSource();
  draft.sources[0].modbus_tcp.tags = [];
  assert.deepEqual(problemsAt(problemsOf(draft), "sources.0.modbus_tcp.tags"), [
    "a source with no registers collects nothing",
  ]);
});

// --- MQTT ------------------------------------------------------------------

test("a pointer is required for json_pointer and not sent for the others", () => {
  assert.equal(usesPointer("json_pointer"), true);
  assert.equal(usesPointer("json_value"), false);
  const draft = mqttSource();
  draft.sources[0].mqtt.payload = "json_pointer";
  assert.deepEqual(problemsAt(problemsOf(draft), "sources.0.mqtt.pointer"), [
    "this is required for a JSON pointer",
  ]);
  draft.sources[0].mqtt.pointer = "value";
  assert.deepEqual(problemsAt(problemsOf(draft), "sources.0.mqtt.pointer"), [
    "an RFC 6901 pointer starts with /",
  ]);
  draft.sources[0].mqtt.pointer = "/value";
  assert.deepEqual(problemsOf(draft), []);
});

test("a pointer left behind by a change of payload is not sent", () => {
  const draft = mqttSource();
  draft.sources[0].mqtt.pointer = "/value";
  draft.sources[0].mqtt.payload = "json_value";
  const mqtt = (toDocument(draft).sources as Record<string, unknown>[])[0].mqtt as Record<
    string,
    unknown
  >;
  assert.equal("pointer" in mqtt, false);
  assert.deepEqual(problemsOf(draft), []);
});

test("raw_string takes no type, and the other payloads require one", () => {
  assert.equal(usesType("raw_string"), false);
  assert.equal(usesType("json_value"), true);
  const draft = mqttSource();
  draft.sources[0].mqtt.type = "";
  assert.equal(problemsAt(problemsOf(draft), "sources.0.mqtt.type").length, 1);
  draft.sources[0].mqtt.payload = "raw_string";
  assert.deepEqual(problemsOf(draft), []);
});

test("a type left behind by a change to raw_string is not sent", () => {
  const draft = mqttSource();
  draft.sources[0].mqtt.payload = "raw_string";
  const mqtt = (toDocument(draft).sources as Record<string, unknown>[])[0].mqtt as Record<
    string,
    unknown
  >;
  assert.equal("type" in mqtt, false);
});

test("a broker that is not an mqtt URL is refused", () => {
  const draft = mqttSource();
  draft.sources[0].mqtt.broker = "tcp://foreign.example:1883";
  assert.deepEqual(problemsAt(problemsOf(draft), "sources.0.mqtt.broker"), [
    "a broker URL starts with mqtt:// or mqtts://",
  ]);
  draft.sources[0].mqtt.broker = "mqtt://foreign.example:1883";
  assert.deepEqual(problemsOf(draft), []);
});

test("a blank topic filter is refused here; a reserved one is the API's to refuse", () => {
  const draft = mqttSource();
  draft.sources[0].mqtt.topic_filter = "";
  assert.deepEqual(problemsAt(problemsOf(draft), "sources.0.mqtt.topic_filter"), [
    "this is required",
  ]);
  // `raw/#` is valid as far as this form knows; `contracts::shape` is the
  // authority on the platform's own namespaces and answers with its own
  // sentence.
  draft.sources[0].mqtt.topic_filter = "raw/#";
  assert.deepEqual(problemsOf(draft), []);
});

// --- loading an existing configuration -------------------------------------

test("a stored configuration loads with the next revision, not its own", () => {
  const draft = fromDocument(
    {
      revision: 7,
      gateway_id: "line_one",
      sources: [
        {
          source_id: "plc",
          protocol: "opcua",
          opcua: {
            endpoint: "opc.tcp://plc:4840",
            security_policy: "Basic256Sha256",
            security_mode: "SignAndEncrypt",
            tags: ["ns=2;i=5"],
            queue_size: 50,
          },
        },
      ],
    },
    12,
  );
  assert.equal(draft.revision, "12");
  assert.equal(draft.gateway_id, "line_one");
  assert.equal(draft.sources[0].opcua.queue_size, "50");
  assert.deepEqual(draft.sources[0].opcua.tags, ["ns=2;i=5"]);
  // The blocks it did not carry are blank and ready, not absent.
  assert.equal(draft.sources[0].modbus_tcp.tags.length, 1);
  assert.equal(draft.sources[0].mqtt.payload, "json_value");
});

test("a loaded configuration round-trips to the same sources", () => {
  const document = toDocument(modbusSource());
  const again = toDocument(fromDocument(document, 2));
  assert.deepEqual(again.sources, document.sources);
  assert.equal(again.revision, 2);
});

test("an area and type that disagree in the stored document load in step", () => {
  const draft = fromDocument(
    {
      gateway_id: "line_one",
      sources: [
        {
          source_id: "dev",
          protocol: "modbus_tcp",
          modbus_tcp: {
            host: "h",
            tags: [{ name: "x", area: "coil", address: 1, type: "int16" }],
          },
        },
      ],
    },
    1,
  );
  assert.equal(draft.sources[0].modbus_tcp.tags[0].type, "bool");
});

test("a document with nothing in it loads as an empty form rather than crashing", () => {
  const draft = fromDocument(null, 1);
  assert.equal(draft.gateway_id, "");
  assert.equal(draft.revision, "1");
  assert.equal(draft.sources.length, 1);
  assert.equal(draft.sources[0].protocol, "opcua");
});
