/**
 * What the browse panel decides, kept out of the component.
 *
 * The same reason as `gatewayDraft`: the web test runner has no DOM, so a
 * decision written inside a `.tsx` file cannot be reached by a test. Four
 * things are decided here.
 *
 * **What a browse asks for.** The control API wants a *connection*, not a
 * source -- a source requires at least one tag, and a device nobody has
 * chosen tags on yet is exactly the device worth browsing. So the request is
 * built from the connection fields of the draft the person is already filling
 * in, and the collection-only fields (tags, sampling interval, queue size)
 * are left out rather than sent and ignored.
 *
 * **That Modbus has nothing to browse.** A Modbus server answers reads at
 * addresses; it does not describe them. Saying so is better than offering a
 * button that always fails, and better than hiding the button, which leaves a
 * person wondering whether they missed something.
 *
 * **What an answer means.** `status` carries `refused` and `failed` as well as
 * `ok`, and a refusal is an answer -- the gateway dialled nothing and said
 * why. Treating it as an error would show a person "the browse failed" when
 * what happened is "this protocol does not do that".
 *
 * **What choosing a node does.** OPC UA node ids append to the tag list; an
 * observed MQTT topic becomes the source's one `topic_filter`, and several
 * become the filter their topic levels share. The inferred type comes with it,
 * but only when the chosen topics agree -- the gateway judged each sample on
 * its own, and a disagreement is a thing for a person to look at, not for this
 * to average away.
 */

import type { MqttDraft, SourceDraft, ValueType } from "./gatewayDraft";

/** One node or topic a gateway found. */
export interface Found {
  /** The node id, or the topic. What goes into the configuration. */
  address: string;
  name: string;
  hasChildren: boolean;
  readable: boolean;
  /** The platform type, when the gateway could name one. */
  dataType?: ValueType;
  /** The first payload observed, for an MQTT topic. */
  sample?: string;
  /** How many messages arrived during the window. */
  seen?: number;
}

export type Status = "ok" | "refused" | "failed";

export interface Answer {
  status: Status;
  sourceId: string;
  protocol: string;
  /** Where in the address space this is, when the gateway echoed a path. */
  path?: string;
  nodes: Found[];
  /** Why, for `refused` and `failed`. */
  error?: string;
  /** The gateway stopped at its node limit, so this is not the whole folder. */
  truncated: boolean;
}

/** Why a protocol cannot be browsed, or `null` when it can. */
export function cannotBrowse(source: SourceDraft): string | null {
  if (source.protocol === "modbus_tcp") {
    return (
      "Modbus has no discovery. A Modbus server answers reads at numbered " +
      "addresses and does not describe them, so the register map has to come " +
      "from the device's documentation. Enter the addresses below."
    );
  }
  return null;
}

/** What the browse button offers to do, for the protocol in hand. */
export function browseLabel(source: SourceDraft): string {
  if (source.protocol === "mqtt") return "Listen for topics";
  return "Browse";
}

/**
 * The request body for `POST /v1/gateways/{id}/discover`.
 *
 * `gateway_id` and `correlation_id` are left out deliberately: the API refuses
 * a body that sets either, because the gateway comes from the path and the
 * correlation id has to be unique across everyone browsing at once.
 */
export function requestFor(
  source: SourceDraft,
  path?: string,
): { body: Record<string, unknown> } | { reason: string } {
  const reason = cannotBrowse(source);
  if (reason !== null) return { reason };

  if (source.protocol === "opcua") {
    const o = source.opcua;
    const opcua: Record<string, unknown> = {
      endpoint: o.endpoint.trim(),
      security_policy: o.security_policy,
      security_mode: o.security_mode,
    };
    if (o.username.trim().length > 0) opcua.username = o.username.trim();
    if (o.password_env.trim().length > 0) opcua.password_env = o.password_env.trim();
    const body: Record<string, unknown> = {
      source_id: source.source_id.trim(),
      protocol: "opcua",
      opcua,
    };
    if (path !== undefined && path.trim().length > 0) body.path = path.trim();
    return { body };
  }

  const m = source.mqtt;
  const mqtt: Record<string, unknown> = {
    broker_url: m.broker.trim(),
    // A browse of a broker nobody has narrowed yet listens to everything.
    // `topic_filter` on the *source* is what to collect; here it is where to
    // listen, and the panel offers the source's filter as the starting point.
    topic_filter: m.topic_filter.trim().length > 0 ? m.topic_filter.trim() : "#",
  };
  if (m.username.trim().length > 0) mqtt.username = m.username.trim();
  if (m.password_env.trim().length > 0) mqtt.password_env = m.password_env.trim();
  return {
    body: {
      source_id: source.source_id.trim(),
      protocol: "mqtt",
      mqtt,
    },
  };
}

const TYPES: ValueType[] = ["Boolean", "Int64", "Double", "String"];

function text(v: unknown): string | undefined {
  return typeof v === "string" && v.length > 0 ? v : undefined;
}

function asRecord(v: unknown): Record<string, unknown> {
  return v !== null && typeof v === "object" ? (v as Record<string, unknown>) : {};
}

function foundFrom(raw: unknown): Found | null {
  const r = asRecord(raw);
  const address = text(r.address);
  if (address === undefined) return null;
  const dataType = text(r.data_type);
  const seen = typeof r.seen === "number" && Number.isFinite(r.seen) ? r.seen : undefined;
  return {
    address,
    name: text(r.name) ?? address,
    hasChildren: r.has_children === true,
    readable: r.readable === true,
    dataType:
      dataType !== undefined && (TYPES as string[]).includes(dataType)
        ? (dataType as ValueType)
        : undefined,
    sample: text(r.sample),
    seen,
  };
}

/**
 * Reads the gateway's answer.
 *
 * Tolerant on purpose. The API has already validated this against the
 * contract, so anything dropped here is a field this console does not know
 * about rather than a document nobody checked -- and a console that threw on
 * an unfamiliar field would stop working the day the schema grows one.
 */
export function readAnswer(body: unknown): Answer {
  const r = asRecord(body);
  const raw = text(r.status);
  const status: Status = raw === "ok" || raw === "refused" || raw === "failed" ? raw : "failed";
  const nodes = Array.isArray(r.nodes)
    ? r.nodes.flatMap((n) => {
        const found = foundFrom(n);
        return found === null ? [] : [found];
      })
    : [];
  return {
    status,
    sourceId: text(r.source_id) ?? "",
    protocol: text(r.protocol) ?? "",
    path: text(r.path),
    nodes,
    error: text(r.error),
    truncated: r.truncated === true,
  };
}

/**
 * Whether a node can be collected.
 *
 * A folder is not a tag. `readable` is the gateway's report of the node's own
 * AccessLevel, so an unreadable variable is one the server will not hand over
 * however the configuration is written.
 */
export function isCollectable(node: Found): boolean {
  return node.readable;
}

/** Whether a node can be browsed into. */
export function isFolder(node: Found): boolean {
  return node.hasChildren;
}

/**
 * Adds chosen node ids to an OPC UA source.
 *
 * Appends rather than replaces: browsing one folder, choosing two tags, then
 * browsing another must not discard the first two. Blank rows go, because the
 * form starts with one and a person who browsed instead of typing should not
 * have to delete it; duplicates go, because the gateway refuses a source with
 * the same node id twice and the person cannot see from a list of 40 which one
 * they already took.
 */
export function withNodes(source: SourceDraft, addresses: string[]): SourceDraft {
  const existing = source.opcua.tags.map((t) => t.trim()).filter((t) => t.length > 0);
  const tags = [...existing];
  for (const address of addresses) {
    const clean = address.trim();
    if (clean.length > 0 && !tags.includes(clean)) tags.push(clean);
  }
  return {
    ...source,
    opcua: { ...source.opcua, tags: tags.length > 0 ? tags : [""] },
  };
}

/**
 * The narrowest filter that matches every chosen topic.
 *
 * One topic is its own filter. Several share their leading topic levels and
 * get a `#` after them -- which also matches topics nobody chose, and that is
 * said on screen rather than hidden, because the alternative is one source per
 * topic and a configuration nobody can read.
 *
 * `""` when the topics share no leading level: `#` would be returned
 * otherwise, and subscribing a source to an entire foreign broker is not
 * something to arrive at by inference.
 */
export function sharedFilter(topics: string[]): string {
  const chosen = topics.map((t) => t.trim()).filter((t) => t.length > 0);
  if (chosen.length === 0) return "";
  if (chosen.length === 1) return chosen[0];

  const levels = chosen.map((t) => t.split("/"));
  const shared: string[] = [];
  for (let i = 0; i < levels[0].length; i += 1) {
    const level = levels[0][i];
    if (!levels.every((l) => l.length > i && l[i] === level)) break;
    shared.push(level);
  }
  if (shared.length === 0) return "";
  return `${shared.join("/")}/#`;
}

/** The type every chosen topic was judged to be, or `undefined` if they differ. */
export function agreedType(nodes: Found[]): ValueType | undefined {
  const types = nodes.map((n) => n.dataType);
  const first = types[0];
  if (first === undefined) return undefined;
  return types.every((t) => t === first) ? first : undefined;
}

/**
 * Points an MQTT source at chosen topics.
 *
 * The declared type is filled in only when the chosen topics agree on one and
 * the payload reading is one that needs a type: `raw_string` takes the bytes
 * as they are, and setting a type there is a document the API refuses.
 */
export function withTopics(source: SourceDraft, nodes: Found[]): SourceDraft {
  const filter = sharedFilter(nodes.map((n) => n.address));
  if (filter.length === 0) return source;
  const over: Partial<MqttDraft> = { topic_filter: filter };
  const agreed = agreedType(nodes);
  if (agreed !== undefined && source.mqtt.payload !== "raw_string") over.type = agreed;
  return { ...source, mqtt: { ...source.mqtt, ...over } };
}
