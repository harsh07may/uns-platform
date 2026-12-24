/**
 * What a device answered when it was asked what it has.
 *
 * `status` carries `refused` and `failed` as well as `ok`, and a refusal is an
 * answer: the runtime dialled nothing, and said why.
 */

/** One node or topic a gateway found. */
export interface Found {
  /** The node id, or the topic. What goes into the configuration. */
  address: string;
  name: string;
  hasChildren: boolean;
  readable: boolean;
  /** The platform type, when the gateway could name one. */
  dataType?: string;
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

/** The platform's own names for types, as `discovery-response` has them. */
const TYPES = new Set([
  "Boolean", "SByte", "Byte", "Int16", "UInt16", "Int32", "UInt32", "Int64", "UInt64", "Float",
  "Double", "String", "DateTime",
]);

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
    dataType: dataType !== undefined && TYPES.has(dataType) ? dataType : undefined,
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
