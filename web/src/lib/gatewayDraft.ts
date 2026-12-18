/**
 * The gateway configuration form's own model, and what it sends.
 *
 * Three things are decided here rather than in the component, because the web
 * test runner has no DOM and a decision inside a `.tsx` file cannot be reached
 * by a test at all.
 *
 * **Exactly one protocol, matching the discriminator.** The draft carries all
 * three settings blocks so switching the protocol twice does not throw away
 * what was typed, and `toDocument` emits only the one `protocol` names. That
 * rule is the reason `gateway-config.schema.json` does not use `oneOf` (see
 * the working agreement in `CLAUDE.md`) and the reason `contracts::shape`
 * checks it by hand in Rust; here it holds by construction, which is cheaper
 * than checking it.
 *
 * **Strings in, numbers out.** An `<input>` yields a string, and `address: ""`
 * or `address: "abc"` is not a document the API can read. The draft keeps
 * everything as typed and `toDocument` converts, so a half-typed number is a
 * problem shown next to the field rather than a 422.
 *
 * **Where a refusal belongs.** The API answers a bad document with a list of
 * sentences and no paths -- `"endpoint" is a required property` does not say
 * which source is missing one -- so a console that only forwarded them would
 * leave a person counting sources. The checks here are the schema's own
 * constraints, restated so the form can point at the field; the API stays the
 * authority and everything it alone knows (reserved topic filters, duplicate
 * ids across sources, reachability) is still shown as it wrote it.
 */

export type Protocol = "opcua" | "modbus_tcp" | "mqtt";

export const PROTOCOLS: [Protocol, string][] = [
  ["opcua", "OPC UA"],
  ["modbus_tcp", "Modbus TCP"],
  ["mqtt", "MQTT (foreign broker)"],
];

export type Area = "coil" | "discrete_input" | "holding_register" | "input_register";

export const AREAS: [Area, string][] = [
  ["coil", "Coil"],
  ["discrete_input", "Discrete input"],
  ["holding_register", "Holding register"],
  ["input_register", "Input register"],
];

export type ModbusType =
  | "bool"
  | "int16"
  | "uint16"
  | "int32"
  | "uint32"
  | "int64"
  | "uint64"
  | "float32"
  | "float64";

export type Payload = "json_value" | "json_pointer" | "raw_string";

export const PAYLOADS: [Payload, string][] = [
  ["json_value", "Whole body as the value"],
  ["json_pointer", "One field, by JSON pointer"],
  ["raw_string", "Raw bytes as a string"],
];

export type ValueType = "Boolean" | "Int64" | "Double" | "String";

export interface OpcuaDraft {
  endpoint: string;
  security_policy: "Basic256Sha256" | "None";
  security_mode: "SignAndEncrypt" | "None";
  /** Node ids, one per row. Blank rows are dropped, not sent. */
  tags: string[];
  username: string;
  password_env: string;
  sampling_interval_ms: string;
  queue_size: string;
}

export interface ModbusTagDraft {
  name: string;
  area: Area;
  address: string;
  type: ModbusType;
  /** `""` leaves it out, so the gateway's own default applies. */
  word_order: "" | "big" | "little";
}

export interface ModbusDraft {
  host: string;
  port: string;
  unit_id: string;
  poll_interval_ms: string;
  timeout_ms: string;
  max_registers_per_read: string;
  tags: ModbusTagDraft[];
}

export interface MqttDraft {
  broker: string;
  topic_filter: string;
  payload: Payload;
  pointer: string;
  /** `""` leaves it out, which is only valid for `raw_string`. */
  type: "" | ValueType;
  username: string;
  password_env: string;
}

export interface SourceDraft {
  source_id: string;
  protocol: Protocol;
  opcua: OpcuaDraft;
  modbus_tcp: ModbusDraft;
  mqtt: MqttDraft;
}

export interface Draft {
  gateway_id: string;
  revision: string;
  sources: SourceDraft[];
}

/** One thing wrong, and the field to show it under. */
export interface Problem {
  /** A path into the draft, e.g. `sources.1.modbus_tcp.tags.0.address`. */
  field: string;
  message: string;
}

// --- construction rules ----------------------------------------------------

/**
 * The types valid for an area.
 *
 * `coil` and `discrete_input` are single bits and carry only `bool`; the
 * register areas carry everything but `bool`. Offering the right ones is
 * better than refusing the wrong ones: this is one of the problems
 * `contracts::shape` reports, and a form that cannot express it never earns
 * the round trip.
 */
export function typesFor(area: Area): ModbusType[] {
  if (area === "coil" || area === "discrete_input") return ["bool"];
  return ["int16", "uint16", "int32", "uint32", "int64", "uint64", "float32", "float64"];
}

/** How many registers a type spans; `undefined` for `bool`, which spans none. */
export function wordsFor(type: ModbusType): number | undefined {
  if (type === "bool") return undefined;
  if (type === "int16" || type === "uint16") return 1;
  if (type === "int64" || type === "uint64" || type === "float64") return 4;
  return 2;
}

/** Whether the word order is asked for at all: single-word types ignore it. */
export function usesWordOrder(type: ModbusType): boolean {
  return (wordsFor(type) ?? 1) > 1;
}

export function usesPointer(payload: Payload): boolean {
  return payload === "json_pointer";
}

/**
 * Whether a declared type applies.
 *
 * `raw_string` has no JSON type to convert from, so the API refuses anything
 * but `String` there; the other two require one and have deliberately no
 * default, because a defaulted `Double` would decide what a foreign broker's
 * messages are on its owner's behalf.
 */
export function usesType(payload: Payload): boolean {
  return payload !== "raw_string";
}

/** Keeps an area and a type in step when the area changes. */
export function typeForArea(area: Area, current: ModbusType): ModbusType {
  const allowed = typesFor(area);
  return allowed.includes(current) ? current : allowed[0];
}

// --- the blanks ------------------------------------------------------------

export function blankOpcua(): OpcuaDraft {
  return {
    endpoint: "",
    // The secure pair, because the gateway accepts `None` only when it was
    // started with GW_ALLOW_INSECURE=1 and a form defaulting to the insecure
    // one would make that the normal case.
    security_policy: "Basic256Sha256",
    security_mode: "SignAndEncrypt",
    tags: [""],
    username: "",
    password_env: "",
    sampling_interval_ms: "",
    queue_size: "",
  };
}

export function blankModbusTag(): ModbusTagDraft {
  return { name: "", area: "holding_register", address: "", type: "int16", word_order: "" };
}

export function blankModbus(): ModbusDraft {
  return {
    host: "",
    port: "",
    unit_id: "",
    poll_interval_ms: "",
    timeout_ms: "",
    max_registers_per_read: "",
    tags: [blankModbusTag()],
  };
}

export function blankMqtt(): MqttDraft {
  return {
    broker: "",
    topic_filter: "",
    payload: "json_value",
    pointer: "",
    type: "",
    username: "",
    password_env: "",
  };
}

export function blankSource(id = ""): SourceDraft {
  return {
    source_id: id,
    protocol: "opcua",
    opcua: blankOpcua(),
    modbus_tcp: blankModbus(),
    mqtt: blankMqtt(),
  };
}

export function blankDraft(gateway = "", revision = 1): Draft {
  return { gateway_id: gateway, revision: String(revision), sources: [blankSource("source_1")] };
}

// --- the numeric fields ----------------------------------------------------

interface Bounds {
  min: number;
  max?: number;
  /** Blank is a problem rather than an omission. */
  required?: boolean;
  /** What the gateway does when it is left out. Shown as the placeholder. */
  fallback?: string;
}

/**
 * Every numeric field's bounds, once.
 *
 * The form reads these for the input's `min` and `max` and the check reads
 * them for the message, so a bound cannot be enforced in one place and
 * advertised differently in the other. They are the schema's own numbers.
 */
export const BOUNDS = {
  revision: { min: 1, required: true },
  sampling_interval_ms: { min: 0, fallback: "0 — the server's fastest" },
  queue_size: { min: 1, max: 10000, fallback: "100" },
  port: { min: 1, max: 65535, fallback: "502" },
  unit_id: { min: 0, max: 255, fallback: "1" },
  poll_interval_ms: { min: 10, fallback: "1000" },
  timeout_ms: { min: 10, fallback: "1000" },
  max_registers_per_read: { min: 1, max: 125, fallback: "125" },
  address: { min: 0, max: 65535, required: true },
} satisfies Record<string, Bounds>;

export type NumericField = keyof typeof BOUNDS;

/**
 * Reads one numeric field.
 *
 * `undefined` means leave it out, which is only reached when the field is
 * optional and blank. `Number()` is not used on its own because it reads `""`
 * as 0 and `" 1 "` as 1, so a blank required field would be sent as zero.
 */
export function readNumber(
  field: NumericField,
  raw: string,
): { value?: number } | { message: string } {
  const bounds: Bounds = BOUNDS[field];
  const text = raw.trim();
  if (text.length === 0) {
    if (bounds.required) return { message: "this is required" };
    return {};
  }
  if (!/^-?\d+$/.test(text)) return { message: `${text} is not a whole number` };
  const value = Number(text);
  if (value < bounds.min) return { message: `the smallest allowed is ${bounds.min}` };
  if (bounds.max !== undefined && value > bounds.max) {
    return { message: `the largest allowed is ${bounds.max}` };
  }
  return { value };
}

const ID = /^[a-z0-9_]+$/;
const TAG_NAME = /^[A-Za-z0-9_.:/-]+$/;

const idProblem = (what: string, value: string): string | null => {
  if (value.length === 0) return "this is required";
  if (!ID.test(value)) return `${what} may hold only a-z, 0-9 and _`;
  return null;
};

// --- the checks ------------------------------------------------------------

/** The node ids actually being asked for: blank rows are not sent. */
export const liveTags = (tags: string[]): string[] => tags.filter((t) => t.trim().length > 0);

function opcuaProblems(o: OpcuaDraft, at: string, out: Problem[]): void {
  if (o.endpoint.trim().length === 0) {
    out.push({ field: `${at}.endpoint`, message: "this is required" });
  } else if (!o.endpoint.startsWith("opc.tcp://")) {
    out.push({ field: `${at}.endpoint`, message: "an OPC UA endpoint starts with opc.tcp://" });
  }
  if (liveTags(o.tags).length === 0) {
    out.push({ field: `${at}.tags`, message: "a source with no node ids collects nothing" });
  }
  for (const field of ["sampling_interval_ms", "queue_size"] as const) {
    const read = readNumber(field, o[field]);
    if ("message" in read) out.push({ field: `${at}.${field}`, message: read.message });
  }
}

function modbusProblems(m: ModbusDraft, at: string, out: Problem[]): void {
  if (m.host.trim().length === 0) {
    out.push({ field: `${at}.host`, message: "this is required" });
  }
  for (const field of [
    "port",
    "unit_id",
    "poll_interval_ms",
    "timeout_ms",
    "max_registers_per_read",
  ] as const) {
    const read = readNumber(field, m[field]);
    if ("message" in read) out.push({ field: `${at}.${field}`, message: read.message });
  }
  if (m.tags.length === 0) {
    out.push({ field: `${at}.tags`, message: "a source with no registers collects nothing" });
  }
  const seen = new Set<string>();
  m.tags.forEach((t, i) => {
    const name = t.name.trim();
    const field = `${at}.tags.${i}`;
    if (name.length === 0) {
      out.push({ field: `${field}.name`, message: "this is required" });
    } else if (!TAG_NAME.test(name)) {
      out.push({ field: `${field}.name`, message: "a name may not hold spaces" });
    } else if (seen.has(name)) {
      // Names become raw topics, so two tags sharing one publish to the same
      // topic and the second reads as a correction of the first.
      out.push({ field: `${field}.name`, message: `another register is already named ${name}` });
    }
    seen.add(name);
    const read = readNumber("address", t.address);
    if ("message" in read) {
      out.push({ field: `${field}.address`, message: read.message });
    } else if (read.value !== undefined) {
      const words = wordsFor(t.type);
      if (words !== undefined && read.value + words - 1 > 65535) {
        out.push({
          field: `${field}.address`,
          message: `a ${t.type} here spans ${words} registers, which runs past 65535`,
        });
      }
    }
  });
}

function mqttProblems(m: MqttDraft, at: string, out: Problem[]): void {
  if (m.broker.trim().length === 0) {
    out.push({ field: `${at}.broker`, message: "this is required" });
  } else if (!/^mqtts?:\/\//.test(m.broker)) {
    out.push({ field: `${at}.broker`, message: "a broker URL starts with mqtt:// or mqtts://" });
  }
  if (m.topic_filter.trim().length === 0) {
    out.push({ field: `${at}.topic_filter`, message: "this is required" });
  }
  if (usesPointer(m.payload)) {
    if (m.pointer.trim().length === 0) {
      out.push({ field: `${at}.pointer`, message: "this is required for a JSON pointer" });
    } else if (!m.pointer.startsWith("/")) {
      out.push({ field: `${at}.pointer`, message: "an RFC 6901 pointer starts with /" });
    }
  }
  if (usesType(m.payload) && m.type === "") {
    out.push({
      field: `${at}.type`,
      message:
        "the declared type is what a message is checked against, so there is nothing to check without it",
    });
  }
}

/**
 * Everything wrong with this draft, as fields.
 *
 * Every problem rather than the first, for the same reason the API answers
 * with a list: a person fixing a configuration one refusal per round trip is
 * what a write path exists to stop.
 */
export function problemsOf(draft: Draft): Problem[] {
  const out: Problem[] = [];
  const gateway = idProblem("a gateway id", draft.gateway_id.trim());
  if (gateway !== null) out.push({ field: "gateway_id", message: gateway });
  const revision = readNumber("revision", draft.revision);
  if ("message" in revision) out.push({ field: "revision", message: revision.message });

  if (draft.sources.length === 0) {
    out.push({ field: "sources", message: "a configuration needs at least one source" });
  }
  const seen = new Set<string>();
  draft.sources.forEach((s, i) => {
    const at = `sources.${i}`;
    const id = s.source_id.trim();
    const problem = idProblem("a source id", id);
    if (problem !== null) {
      out.push({ field: `${at}.source_id`, message: problem });
    } else if (seen.has(id)) {
      out.push({ field: `${at}.source_id`, message: `another source is already named ${id}` });
    }
    seen.add(id);
    if (s.protocol === "opcua") opcuaProblems(s.opcua, `${at}.opcua`, out);
    if (s.protocol === "modbus_tcp") modbusProblems(s.modbus_tcp, `${at}.modbus_tcp`, out);
    if (s.protocol === "mqtt") mqttProblems(s.mqtt, `${at}.mqtt`, out);
  });
  return out;
}

/** The problems filed under one field, for showing beneath it. */
export function problemsAt(problems: Problem[], field: string): string[] {
  return problems.filter((p) => p.field === field).map((p) => p.message);
}

// --- the document ----------------------------------------------------------

/** Drops the keys whose value is `undefined`, so they are absent, not null. */
function compact(o: Record<string, unknown>): Record<string, unknown> {
  return Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));
}

const text = (s: string): string | undefined => {
  const t = s.trim();
  return t.length > 0 ? t : undefined;
};

const num = (field: NumericField, raw: string): number | undefined => {
  const read = readNumber(field, raw);
  return "value" in read ? read.value : undefined;
};

function opcuaDocument(o: OpcuaDraft): Record<string, unknown> {
  return compact({
    endpoint: o.endpoint.trim(),
    security_policy: o.security_policy,
    security_mode: o.security_mode,
    tags: liveTags(o.tags).map((t) => t.trim()),
    username: text(o.username),
    password_env: text(o.password_env),
    sampling_interval_ms: num("sampling_interval_ms", o.sampling_interval_ms),
    queue_size: num("queue_size", o.queue_size),
  });
}

function modbusDocument(m: ModbusDraft): Record<string, unknown> {
  return compact({
    host: m.host.trim(),
    port: num("port", m.port),
    unit_id: num("unit_id", m.unit_id),
    poll_interval_ms: num("poll_interval_ms", m.poll_interval_ms),
    timeout_ms: num("timeout_ms", m.timeout_ms),
    max_registers_per_read: num("max_registers_per_read", m.max_registers_per_read),
    tags: m.tags.map((t) =>
      compact({
        name: t.name.trim(),
        area: t.area,
        address: num("address", t.address),
        type: t.type,
        // Only where it means something: a `word_order` on a single-word type
        // is noise in the audit row and reads as a setting that had an effect.
        word_order: usesWordOrder(t.type) && t.word_order !== "" ? t.word_order : undefined,
      }),
    ),
  });
}

function mqttDocument(m: MqttDraft): Record<string, unknown> {
  return compact({
    broker: m.broker.trim(),
    topic_filter: m.topic_filter.trim(),
    payload: m.payload,
    pointer: usesPointer(m.payload) ? text(m.pointer) : undefined,
    type: usesType(m.payload) && m.type !== "" ? m.type : undefined,
    username: text(m.username),
    password_env: text(m.password_env),
  });
}

/**
 * The document to `PUT`.
 *
 * Only the settings block the protocol names is emitted, which is the whole
 * reason the draft holds three: the alternative is clearing the other two on
 * every change of the select, and a person who switches to Modbus to look and
 * switches back has then lost their endpoint.
 */
export function toDocument(draft: Draft): Record<string, unknown> {
  return {
    revision: num("revision", draft.revision) ?? 0,
    gateway_id: draft.gateway_id.trim(),
    sources: draft.sources.map((s) =>
      compact({
        source_id: s.source_id.trim(),
        protocol: s.protocol,
        opcua: s.protocol === "opcua" ? opcuaDocument(s.opcua) : undefined,
        modbus_tcp: s.protocol === "modbus_tcp" ? modbusDocument(s.modbus_tcp) : undefined,
        mqtt: s.protocol === "mqtt" ? mqttDocument(s.mqtt) : undefined,
      }),
    ),
  };
}

// --- loading one back ------------------------------------------------------

const asRecord = (v: unknown): Record<string, unknown> =>
  v !== null && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {};

const asString = (v: unknown): string => (typeof v === "string" ? v : "");
const asText = (v: unknown): string =>
  typeof v === "string" ? v : typeof v === "number" ? String(v) : "";

function oneOf<T extends string>(v: unknown, allowed: readonly T[], fallback: T): T {
  return allowed.includes(v as T) ? (v as T) : fallback;
}

function opcuaFrom(v: unknown): OpcuaDraft {
  const o = asRecord(v);
  const tags = Array.isArray(o.tags) ? o.tags.map(asString) : [];
  return {
    endpoint: asString(o.endpoint),
    security_policy: oneOf(o.security_policy, ["Basic256Sha256", "None"] as const, "Basic256Sha256"),
    security_mode: oneOf(o.security_mode, ["SignAndEncrypt", "None"] as const, "SignAndEncrypt"),
    tags: tags.length > 0 ? tags : [""],
    username: asString(o.username),
    password_env: asString(o.password_env),
    sampling_interval_ms: asText(o.sampling_interval_ms),
    queue_size: asText(o.queue_size),
  };
}

const AREA_NAMES = ["coil", "discrete_input", "holding_register", "input_register"] as const;
const TYPE_NAMES = [
  "bool",
  "int16",
  "uint16",
  "int32",
  "uint32",
  "int64",
  "uint64",
  "float32",
  "float64",
] as const;

function modbusFrom(v: unknown): ModbusDraft {
  const m = asRecord(v);
  const raw = Array.isArray(m.tags) ? m.tags : [];
  const tags = raw.map((t): ModbusTagDraft => {
    const tag = asRecord(t);
    const area = oneOf(tag.area, AREA_NAMES, "holding_register");
    return {
      name: asString(tag.name),
      area,
      address: asText(tag.address),
      type: typeForArea(area, oneOf(tag.type, TYPE_NAMES, "int16")),
      word_order: oneOf(tag.word_order, ["", "big", "little"] as const, ""),
    };
  });
  return {
    host: asString(m.host),
    port: asText(m.port),
    unit_id: asText(m.unit_id),
    poll_interval_ms: asText(m.poll_interval_ms),
    timeout_ms: asText(m.timeout_ms),
    max_registers_per_read: asText(m.max_registers_per_read),
    tags: tags.length > 0 ? tags : [blankModbusTag()],
  };
}

function mqttFrom(v: unknown): MqttDraft {
  const m = asRecord(v);
  return {
    broker: asString(m.broker),
    topic_filter: asString(m.topic_filter),
    payload: oneOf(m.payload, ["json_value", "json_pointer", "raw_string"] as const, "json_value"),
    pointer: asString(m.pointer),
    type: oneOf(m.type, ["", "Boolean", "Int64", "Double", "String"] as const, ""),
    username: asString(m.username),
    password_env: asString(m.password_env),
  };
}

/**
 * The configuration the gateway is running, as a draft to edit.
 *
 * The revision is *not* taken from the document: the next one the API will
 * accept comes from `next_revision`, which accounts for a gateway running
 * something higher than what is retained. Typing it is how a person writes a
 * revision the gateway then ignores in silence.
 *
 * Anything the document holds that this form does not understand is dropped,
 * which is why the form is offered as an edit of a known shape and the raw
 * document stays on the page beside it.
 */
export function fromDocument(document: unknown, nextRevision: number): Draft {
  const doc = asRecord(document);
  const sources = Array.isArray(doc.sources) ? doc.sources : [];
  const drafts = sources.map((s): SourceDraft => {
    const source = asRecord(s);
    const protocol = oneOf(source.protocol, ["opcua", "modbus_tcp", "mqtt"] as const, "opcua");
    return {
      source_id: asString(source.source_id),
      protocol,
      // The blocks the document does not carry start blank rather than absent,
      // so switching the protocol in the form always has fields to fill.
      opcua: source.opcua === undefined ? blankOpcua() : opcuaFrom(source.opcua),
      modbus_tcp: source.modbus_tcp === undefined ? blankModbus() : modbusFrom(source.modbus_tcp),
      mqtt: source.mqtt === undefined ? blankMqtt() : mqttFrom(source.mqtt),
    };
  });
  return {
    gateway_id: asString(doc.gateway_id),
    revision: String(nextRevision),
    sources: drafts.length > 0 ? drafts : [blankSource("source_1")],
  };
}
