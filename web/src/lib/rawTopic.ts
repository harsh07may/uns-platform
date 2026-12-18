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
}

const MODBUS_KIND: Record<string, Kind> = {
  bool: "boolean",
  int16: "integer",
  uint16: "integer",
  int32: "integer",
  uint32: "integer",
  int64: "integer",
  uint64: "integer",
  float32: "real",
  float64: "real",
};

const MQTT_KIND: Record<string, Kind> = {
  Boolean: "boolean",
  Int64: "integer",
  Double: "real",
  String: "text",
};

function asRecord(v: unknown): Record<string, unknown> {
  return v !== null && typeof v === "object" ? (v as Record<string, unknown>) : {};
}

function text(v: unknown): string {
  return typeof v === "string" ? v : "";
}

/** Whether an MQTT filter names one topic rather than a set of them. */
export function isExactFilter(filter: string): boolean {
  return filter.length > 0 && !filter.includes("+") && !filter.includes("#");
}

/**
 * Every point a gateway configuration says it will collect.
 *
 * OPC UA and Modbus are exact: the configuration lists the node ids and the
 * tag names, and the gateway publishes one topic each. MQTT is **not**, and
 * that is a property of the protocol rather than a gap here -- a source
 * subscribed to `plant/line1/#` publishes whatever arrives, which nobody can
 * enumerate from the configuration. A filter naming one topic yields that
 * topic; a wildcard yields nothing, and the editor says why and points at the
 * browse panel, which lists what the broker actually carried.
 */
export function collectedTags(config: unknown): CollectedTag[] {
  const doc = asRecord(config);
  const gateway = text(doc.gateway_id);
  const sources = Array.isArray(doc.sources) ? doc.sources : [];
  const out: CollectedTag[] = [];

  for (const raw of sources) {
    const s = asRecord(raw);
    const source = text(s.source_id);
    const protocol = text(s.protocol);

    if (protocol === "opcua") {
      const tags = asRecord(s.opcua).tags;
      for (const t of Array.isArray(tags) ? tags : []) {
        const address = text(t);
        if (address.length === 0) continue;
        out.push({
          gateway,
          source,
          protocol: "opcua",
          address,
          rawTopic: rawTopicFor(gateway, source, address),
          kind: null,
        });
      }
      continue;
    }

    if (protocol === "modbus_tcp") {
      const tags = asRecord(s.modbus_tcp).tags;
      for (const t of Array.isArray(tags) ? tags : []) {
        const tag = asRecord(t);
        const address = text(tag.name);
        if (address.length === 0) continue;
        out.push({
          gateway,
          source,
          protocol: "modbus_tcp",
          address,
          rawTopic: rawTopicFor(gateway, source, address),
          // The address a Modbus sample carries is the tag's *name*, not its
          // register: the register is how the gateway reads it, the name is
          // what the point is called.
          kind: MODBUS_KIND[text(tag.type)] ?? null,
        });
      }
      continue;
    }

    if (protocol === "mqtt") {
      const mqtt = asRecord(s.mqtt);
      const filter = text(mqtt.topic_filter);
      if (!isExactFilter(filter)) continue;
      out.push({
        gateway,
        source,
        protocol: "mqtt",
        address: filter,
        rawTopic: rawTopicFor(gateway, source, filter),
        kind: MQTT_KIND[text(mqtt.type)] ?? null,
      });
    }
  }
  return out;
}
