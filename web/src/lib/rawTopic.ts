/**
 * Where a tag's values land, as the gateway spells it.
 *
 * The console has to build these to turn a gateway's collected tags into a
 * model's attributes: `raw_topic` on an attribute must be exactly the topic
 * the gateway publishes to, and a near miss is silent -- the model loads, the
 * attribute never fires, and nothing says why.
 *
 * This is the third implementation of one encoding. `gateway/topic` owns it,
 * because it publishes the topics; `engine/crates/topic` and this file are
 * held to `testdata/topic-vectors.json`, which `make gen` regenerates from
 * the Go one. A disagreement between any two languages fails a test.
 */

import type { Connection, Signal } from "./connection";

/** The bytes that cannot travel in a topic level as themselves. */
function mustEscape(code: number): boolean {
  // `%` so the encoding is reversible; `/` because it would add a topic
  // level; `+` and `#` because they are MQTT wildcards.
  if (code === 0x25 || code === 0x2f || code === 0x2b || code === 0x23) return true;
  // MQTT 5 forbids only U+0000, so the rest of the C0 range and DEL are a
  // readability choice: a node id carrying one shows as %7F in a topic a
  // person reads, not as an invisible byte.
  return code < 0x20 || code === 0x7f;
}

/**
 * Makes a node id safe as one MQTT topic level.
 *
 * Byte-wise over UTF-8, not character-wise: the Go encoder walks bytes, so a
 * character-wise port would agree on ASCII and disagree the first time a node
 * id carried an accent. Everything outside the escaped set is left alone,
 * non-ASCII included -- MQTT topics are UTF-8 and a readable topic is worth
 * more than a fully escaped one.
 */
export function encodeNodeID(nodeID: string): string {
  const bytes = new TextEncoder().encode(nodeID);
  let out = "";
  let plain: number[] = [];
  const flush = () => {
    if (plain.length > 0) {
      out += new TextDecoder().decode(new Uint8Array(plain));
      plain = [];
    }
  };
  for (const b of bytes) {
    if (mustEscape(b)) {
      flush();
      out += `%${b.toString(16).toUpperCase().padStart(2, "0")}`;
      continue;
    }
    plain.push(b);
  }
  flush();
  return out;
}

/** The raw topic one point publishes to. */
export function rawTopicFor(gateway: string, source: string, address: string): string {
  return `raw/${gateway}/${source}/${encodeNodeID(address)}`;
}

/** The platform's own type vocabulary, as an attribute's `kind` spells it. */
export type Kind = "boolean" | "integer" | "real" | "text";

/** One point a gateway configuration says it will collect. */
export interface CollectedTag {
  gateway: string;
  source: string;
  protocol: "opcua" | "modbus_tcp" | "mqtt";
  /** The address in the protocol's own spelling, before encoding. */
  address: string;
  /** The raw topic its values land on. */
  rawTopic: string;
  /**
   * What the configuration says the value is, where it says anything.
   *
   * Modbus declares a register type and MQTT a payload type, so both are
   * known from the configuration alone. OPC UA does not: the server reports
   * the type and the gateway passes it through, so this is `null` and the
   * editor has to ask -- or discovery has to have found it.
   */
  kind: Kind | null;
  /** What somebody called it, and its unit, where they said. */
  name?: string;
  unit?: string;
}

const KINDS: Record<string, Kind> = {
  bool: "boolean",
  int16: "integer",
  uint16: "integer",
  int32: "integer",
  uint32: "integer",
  int64: "integer",
  uint64: "integer",
  float32: "real",
  float64: "real",
  Boolean: "boolean",
  SByte: "integer",
  Byte: "integer",
  Int16: "integer",
  UInt16: "integer",
  Int32: "integer",
  UInt32: "integer",
  Int64: "integer",
  UInt64: "integer",
  Float: "real",
  Double: "real",
  String: "text",
  DateTime: "text",
};

/**
 * What a device was set up to collect, as a line can use it.
 *
 * A Modbus register says its type and so does an MQTT connection. An OPC UA
 * device says it for each signal when it is asked what it has; one added by
 * hand has no type, and the editor asks.
 */
export function collectedTags(c: Connection): CollectedTag[] {
  return (c.signals ?? [])
    .filter((s) => s.address.length > 0)
    .map((s) => ({
      gateway: c.runtime,
      source: c.key,
      protocol: c.protocol,
      address: s.address,
      rawTopic: rawTopicFor(c.runtime, c.key, s.address),
      kind: KINDS[typeOf(c, s)] ?? null,
      name: s.name,
      unit: s.unit,
    }));
}

function typeOf(c: Connection, s: Signal): string {
  if (c.protocol === "modbus_tcp") return s.register?.type ?? "";
  if (c.protocol === "opcua") return s.data_type ?? "";
  return c.settings.payload === "raw_string" ? "String" : String(c.settings.type ?? "");
}
