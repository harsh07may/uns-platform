/**
 * A connection as somebody fills it in, and as the API takes it.
 *
 * The form asks for as little as it can. What has a sensible default is not
 * asked for, it is shown under "Advanced"; what follows from something already
 * said is worked out. All of that is decided here, where a test can reach it.
 */
import { rawTopicFor } from "./rawTopic.ts";
import type { Tone } from "./tone";

export type Protocol = "opcua" | "modbus_tcp" | "mqtt";

export interface Kind {
  protocol: Protocol;
  name: string;
  /** Which one somebody has, in words they would use. */
  about: string;
  example: string;
}

export const KINDS: Kind[] = [
  {
    protocol: "opcua",
    name: "OPC UA",
    about: "Most modern PLCs and SCADA systems. It lists what it has, so you pick from a list.",
    example: "192.168.0.10",
  },
  {
    protocol: "modbus_tcp",
    name: "Modbus TCP",
    about: "Meters, drives and older PLCs. You need the register list from its manual.",
    example: "192.168.0.10",
  },
  {
    protocol: "mqtt",
    name: "MQTT",
    about: "Sensors and systems that already send to an MQTT broker. It listens to that broker.",
    example: "broker.plant.local",
  },
];

export const kindOf = (protocol: string): Kind =>
  KINDS.find((k) => k.protocol === protocol) ?? { ...KINDS[0], name: protocol };

export type Area = "holding_register" | "input_register" | "coil" | "discrete_input";

export const AREAS: [Area, string][] = [
  ["holding_register", "Holding register"],
  ["input_register", "Input register"],
  ["coil", "Coil"],
  ["discrete_input", "Discrete input"],
];

export const NUMBERS: [string, string][] = [
  ["int16", "16-bit, signed"],
  ["uint16", "16-bit, unsigned"],
  ["int32", "32-bit, signed"],
  ["uint32", "32-bit, unsigned"],
  ["float32", "32-bit, decimal"],
  ["int64", "64-bit, signed"],
  ["uint64", "64-bit, unsigned"],
  ["float64", "64-bit, decimal"],
];

export interface Register {
  area: Area;
  address: number;
  type: string;
  word_order?: "big" | "little";
}

export interface Signal {
  address: string;
  name: string;
  unit?: string;
  description?: string;
  data_type?: string;
  register?: Register;
}

export type Payload = "json_value" | "json_pointer" | "raw_string";

export interface Draft {
  protocol: Protocol;
  name: string;
  /** As typed. */
  address: string;
  encrypted: boolean;
  signsIn: boolean;
  username: string;
  password: string;
  /** Under "Advanced", as typed. Empty is the default. */
  advanced: Record<string, string>;
  /** MQTT: what to listen to, and how to read it. */
  topics: string;
  payload: Payload;
  pointer: string;
  type: string;
  signals: Signal[];
}

export function blank(protocol: Protocol): Draft {
  return {
    protocol,
    name: "",
    address: "",
    encrypted: true,
    signsIn: false,
    username: "",
    password: "",
    advanced: {},
    topics: "",
    payload: "json_value",
    pointer: "",
    type: "Double",
    signals: [],
  };
}

export interface Setting {
  key: string;
  label: string;
  /** What happens when nobody says. */
  fallback: string;
  min: number;
  max: number;
}

export const ADVANCED: Record<Protocol, Setting[]> = {
  opcua: [
    { key: "sampling_interval_ms", label: "Ask for a new value every (ms)", fallback: "as fast as the device can", min: 0, max: 86_400_000 },
    { key: "queue_size", label: "Readings the device keeps between two messages", fallback: "100", min: 1, max: 10_000 },
  ],
  modbus_tcp: [
    { key: "unit_id", label: "Unit number", fallback: "1", min: 0, max: 255 },
    { key: "poll_interval_ms", label: "Read every (ms)", fallback: "1000", min: 10, max: 86_400_000 },
    { key: "timeout_ms", label: "Wait for an answer (ms)", fallback: "1000", min: 10, max: 60_000 },
    { key: "max_registers_per_read", label: "Registers to ask for at once", fallback: "125", min: 1, max: 125 },
  ],
  mqtt: [],
};

// --- the address -----------------------------------------------------------

const PORT: Record<Protocol, (encrypted: boolean) => string> = {
  opcua: () => "4840",
  modbus_tcp: () => "502",
  mqtt: (encrypted) => (encrypted ? "8883" : "1883"),
};

const SCHEMES: Record<Protocol, RegExp> = {
  opcua: /^opc\.tcp:\/\//i,
  modbus_tcp: /^(modbus|tcp):\/\//i,
  mqtt: /^(mqtts?|tcp|ssl|tls):\/\//i,
};

/**
 * The host, port and path of what was typed, with the usual port if none was.
 * People type `192.168.0.10`, or paste `opc.tcp://plc:4840/server`; both are
 * an address.
 */
export function readAddress(
  protocol: Protocol,
  typed: string,
  encrypted: boolean,
): { host: string; port: string; path: string } | { problem: string } {
  const text = typed.trim().replace(SCHEMES[protocol], "");
  if (text.length === 0) return { problem: "Type the device's address" };
  return readHost(text, PORT[protocol](encrypted), kindOf(protocol).example);
}

export function readHost(
  text: string,
  usualPort: string,
  example: string,
): { host: string; port: string; path: string } | { problem: string } {
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(text)) {
    return { problem: `That is not an address of this kind. Try just the name or number, such as ${example}` };
  }
  const m = /^(\[[0-9a-f:]+\]|[^\s:/[\]]+)(?::(\d+))?(\/\S*)?$/i.exec(text);
  if (m === null) return { problem: "An address is a name or number, such as 192.168.0.10 or plc1:4840" };
  const port = m[2] ?? usualPort;
  if (Number(port) < 1 || Number(port) > 65535) return { problem: `${port} is not a port` };
  return { host: m[1], port, path: m[3] ?? "" };
}

// --- what is still missing -------------------------------------------------

export type Problems = Record<string, string>;

/** What stops the device from being tried. */
export function whereProblems(d: Draft, hasPassword = false): Problems {
  const out: Problems = {};
  const address = readAddress(d.protocol, d.address, d.encrypted);
  if ("problem" in address) out.address = address.problem;
  if (d.signsIn && d.username.trim().length === 0) out.username = "Type the username";
  if (d.signsIn && d.password.length === 0 && !hasPassword) out.password = "Type the password";
  for (const s of ADVANCED[d.protocol]) {
    const typed = (d.advanced[s.key] ?? "").trim();
    if (typed.length === 0) continue;
    const n = Number(typed);
    if (!/^\d+$/.test(typed) || n < s.min || n > s.max) {
      out[s.key] = `A whole number from ${s.min} to ${s.max}`;
    }
  }
  return out;
}

/** What stops the signals from being collected. */
export function signalProblems(d: Draft): Problems {
  const out: Problems = {};
  if (d.protocol === "mqtt") {
    if (d.topics.trim().length === 0) out.topics = "Say which topics to listen to";
    if (d.payload === "json_pointer" && !d.pointer.trim()) out.pointer = "Say which field holds the value";
  } else if (d.signals.length === 0) {
    out.signals = "Choose at least one signal";
  }
  d.signals.forEach((s, i) => {
    if (s.name.trim().length === 0) out[`name.${i}`] = "Give it a name";
  });
  return out;
}

/** Whether to ask a device what it has without being told to. One that is being
 *  read is opened to see how it is doing, and asking takes its time. */
export const browsesAtOnce = (d: Draft, stored: boolean): boolean => !stored || d.signals.length === 0;

// --- to and from the API ---------------------------------------------------

/** What the form shows. Anything else a device came with is kept. */
const SHOWN = new Set([
  "endpoint", "security_policy", "security_mode", "host", "port", "broker", "topic_filter", "payload", "type",
  "pointer", "allow_unencrypted", "username", ...Object.values(ADVANCED).flat().map((s) => s.key),
]);

export function settingsOf(d: Draft, stored: Record<string, unknown> = {}): Record<string, unknown> {
  const address = readAddress(d.protocol, d.address, d.encrypted);
  if ("problem" in address) return {};
  const { host, port, path } = address;
  const out = Object.fromEntries(Object.entries(stored).filter(([k]) => !SHOWN.has(k)));
  if (d.protocol === "opcua") {
    out.endpoint = `opc.tcp://${host}:${port}${path}`;
    // "Encrypted" is the usual kind, unless the device already has another.
    const kept = isSecure(stored) ? stored : { security_policy: "Basic256Sha256", security_mode: "SignAndEncrypt" };
    out.security_policy = d.encrypted ? kept.security_policy : "None";
    out.security_mode = d.encrypted ? kept.security_mode : "None";
  } else if (d.protocol === "modbus_tcp") {
    out.host = host.replace(/^\[|\]$/g, "");
    out.port = Number(port);
  } else {
    out.broker = `${d.encrypted ? "mqtts" : "mqtt"}://${host}:${port}${path}`;
    // Asked for in a later step, and a broker can be tried before it.
    if (d.topics.trim().length > 0) out.topic_filter = d.topics.trim();
    out.payload = d.payload;
    if (d.payload !== "raw_string") out.type = d.type;
    if (d.payload === "json_pointer") out.pointer = pointerOf(d.pointer) || "/value";
  }
  if (d.protocol !== "modbus_tcp") {
    // Choosing "not encrypted" is accepting it, for this device.
    if (!d.encrypted) out.allow_unencrypted = true;
    if (d.signsIn) out.username = d.username.trim();
  }
  for (const s of ADVANCED[d.protocol]) {
    const typed = (d.advanced[s.key] ?? "").trim();
    if (typed.length > 0) out[s.key] = Number(typed);
  }
  return out;
}

/** Everything a test of the connection is a test of. An answer about other
 *  settings than these says nothing about them. */
export function whereKey(d: Draft): string {
  return JSON.stringify([d.protocol, d.address, d.encrypted, d.signsIn, d.username, d.password, d.advanced]);
}

const isSecure = (s: Record<string, unknown>) =>
  text(s.security_mode) !== "" && s.security_mode !== "None" && s.security_policy !== "None";

/** `temp.value` is how people write a field in a field. */
export function pointerOf(field: string): string {
  const f = field.trim();
  if (f.length === 0 || f.startsWith("/")) return f;
  return `/${f.split(".").map((p) => p.replace(/~/g, "~0").replace(/\//g, "~1")).join("/")}`;
}

/** `undefined` leaves the stored password as it is, and `""` takes it away. */
export function passwordOf(d: Draft, had: boolean): string | undefined {
  if (d.protocol === "modbus_tcp") return undefined;
  if (d.signsIn) return d.password.length > 0 ? d.password : undefined;
  return had ? "" : undefined;
}

export interface Status {
  state: string;
  detail: string | null;
  since: string | null;
}

export interface Connection {
  id: number;
  runtime: string;
  key: string;
  name: string;
  protocol: Protocol;
  enabled: boolean;
  version: number;
  settings: Record<string, unknown>;
  has_password: boolean;
  signal_count: number;
  signals?: Signal[];
  status: Status;
  created_by: string;
  updated_at: string;
  updated_by: string;
}

const text = (v: unknown): string => (typeof v === "string" ? v : typeof v === "number" ? String(v) : "");

/** Where it is, short enough for a table. */
export function addressOf(c: Pick<Connection, "protocol" | "settings">): string {
  const s = c.settings;
  if (c.protocol === "modbus_tcp") {
    const host = text(s.host);
    return `${host.includes(":") ? `[${host}]` : host}:${text(s.port) || "502"}`;
  }
  return text(s.endpoint ?? s.broker).replace(/^[a-z.]+:\/\//, "");
}

export function draftOf(c: Connection): Draft {
  const s = c.settings;
  const d = blank(c.protocol);
  d.name = c.name;
  d.address = addressOf(c);
  d.encrypted =
    c.protocol === "opcua"
      ? isSecure(s)
      : text(s.broker).startsWith("mqtts://");
  d.username = text(s.username);
  d.signsIn = d.username.length > 0;
  for (const a of ADVANCED[c.protocol]) d.advanced[a.key] = text(s[a.key]);
  d.topics = text(s.topic_filter);
  d.payload = (text(s.payload) || "json_value") as Payload;
  d.pointer = text(s.pointer);
  d.type = text(s.type) || "Double";
  d.signals = c.signals ?? [];
  return d;
}

// --- how it is doing -------------------------------------------------------

const SAID: Record<string, [Tone, string]> = {
  connected: ["ok", "Connected"],
  not_connected: ["bad", "Not connected"],
  pending: ["info", "Starting"],
  refused: ["bad", "Refused"],
  runtime_offline: ["bad", "Not running"],
  no_signals: ["warn", "Nothing chosen"],
  off: ["neutral", "Off"],
};

export const statusWord = (state: string): [Tone, string] => SAID[state] ?? ["info", state];

/**
 * What a device or the library talking to it said, in words somebody can act
 * on. The first that fits: "no answer" often wraps the reason there was none.
 */
const MEANS: [RegExp, string][] = [
  [/the broker refused to send/i, "The broker does not let this user read those topics."],
  [/could not resolve|no such host|server misbehaving/i, "There is no device by that name on this network. Check the address."],
  [/connection refused/i, "Nothing answers on that port. Check that the device is on, and its port."],
  [/no route to host|network is unreachable/i, "That address cannot be reached from here. Check the address and the network."],
  [/no endpoint offers None/i, "The device only accepts encrypted connections. Choose Encrypted."],
  [/no endpoint offers/i, "The device does not offer encryption. Choose Not encrypted if you accept that."],
  [/IdentityTokenRejected|IdentityTokenInvalid|UserAccessDenied|not authori[sz]ed|bad user ?name or password/i, "The device did not accept the username or password."],
  [/no answer within|i\/o timeout|deadline exceeded/i, "The device did not answer in time. Check the address, and that it is on."],
];

export const plainly = (reason: string): string => MEANS.find(([said]) => said.test(reason))?.[1] ?? reason;

/** All of them in a word, for the top of the page. `null` when there are none. */
export function summary(connections: Connection[]): { tone: Tone; word: string } | null {
  const on = connections.filter((c) => c.enabled);
  if (on.length === 0) return null;
  const devices = (n: number) => `${n} ${n === 1 ? "device" : "devices"}`;
  const bad = on.filter((c) => statusWord(c.status.state)[0] === "bad").length;
  if (bad === on.length) return { tone: "bad", word: `${devices(bad)} not connected` };
  if (bad > 0) return { tone: "bad", word: `${bad} of ${devices(on.length)} not connected` };
  const up = on.filter((c) => c.status.state === "connected").length;
  if (up < on.length) return { tone: "warn", word: `${up} of ${devices(on.length)} connected` };
  return { tone: "ok", word: `${devices(up)} connected` };
}

/** What a running line would lose, as the API lists it. */
export interface Loss {
  root: string;
  raw_topic?: string;
}

/** The same, line by line, in the names people gave the signals. A line that
 *  loses more than can be named one by one loses the whole device. */
export function losses(loses: Loss[], c: Connection): { root: string; signals: string[] }[] {
  const lines = new Map<string, string[]>();
  const names = new Map((c.signals ?? []).map((s) => [rawTopicFor(c.runtime, c.key, s.address), s.name]));
  for (const l of loses) {
    const name = names.get(l.raw_topic ?? "") ?? `everything it takes from ${c.name}`;
    const signals = lines.get(l.root) ?? [];
    if (!signals.includes(name)) lines.set(l.root, [...signals, name]);
  }
  return [...lines].map(([root, signals]) => ({ root, signals }));
}

// --- registers -------------------------------------------------------------

/**
 * A register as a manual gives it, or as it goes on the wire.
 *
 * Manuals print `40101` for what the device calls holding register 100: the
 * first digit is the kind, and they count from 1. Mixing the two up reads the
 * neighbour, which looks like a value, so a number of that form is taken as a
 * manual's and the form says what it understood.
 */
export function readRegister(typed: string, area: Area): { area: Area; address: number } | { problem: string } {
  const t = typed.trim();
  if (!/^\d+$/.test(t)) return { problem: "Type the register's number" };
  const kinds: Record<string, Area> = { "0": "coil", "1": "discrete_input", "3": "input_register", "4": "holding_register" };
  const manual = t.length === 5 || t.length === 6 ? kinds[t[0]] : undefined;
  const n = Number(t.slice(1));
  if (manual !== undefined && n >= 1 && n <= 65536) return { area: manual, address: n - 1 };
  if (Number(t) > 65535) return { problem: "Registers go up to 65535" };
  return { area, address: Number(t) };
}

export const isBit = (area: Area) => area === "coil" || area === "discrete_input";

// --- messages --------------------------------------------------------------

/** How to read a broker's messages, judged by one of them. */
export function guessPayload(sample: string | undefined): Pick<Draft, "payload" | "pointer" | "type"> {
  const typeOf = (v: unknown) =>
    typeof v === "number" ? "Double" : typeof v === "boolean" ? "Boolean" : typeof v === "string" ? "String" : null;
  let value: unknown;
  try {
    value = JSON.parse(sample ?? "");
  } catch {
    return { payload: "raw_string", pointer: "", type: "String" };
  }
  const whole = typeOf(value);
  if (whole !== null) return { payload: "json_value", pointer: "", type: whole };
  const fields = Object.entries(value !== null && typeof value === "object" && !Array.isArray(value) ? value : {});
  const field =
    fields.find(([k]) => /^(value|val|v)$/i.test(k)) ??
    fields.find(([, v]) => typeof v === "number") ??
    fields.find(([, v]) => typeOf(v) !== null);
  if (field === undefined) return { payload: "raw_string", pointer: "", type: "String" };
  return { payload: "json_pointer", pointer: field[0], type: typeOf(field[1]) ?? "String" };
}

/** What to call a connection nobody has named yet. */
export function suggestName(d: Draft): string {
  const address = readAddress(d.protocol, d.address, d.encrypted);
  return "problem" in address ? kindOf(d.protocol).name : `${kindOf(d.protocol).name} ${address.host}`;
}
