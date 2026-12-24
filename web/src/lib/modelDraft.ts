/**
 * The model editor's own state, and what it sends.
 *
 * Same shape of responsibility as `gatewayDraft`: the rules live here, where
 * a test can reach them, and the `.tsx` draws. Four things are decided here.
 *
 * **Strings in, a document out.** Every field is held as typed -- ids,
 * factors, bit numbers -- and `toDocument` converts, so a half-typed number
 * is a problem shown next to the field rather than a 422 from the API.
 *
 * **What the editor does not edit, it does not destroy.** A stored model may
 * carry `rules`, `kpis`, `shifts` and `sealing_fallback_s`. This editor has
 * no screen for them -- KPIs deliberately so -- and an editor that dropped
 * them on save would silently delete a line's event rules the first time
 * somebody renamed an attribute. They are carried through untouched.
 *
 * **The engine's rules, restated so a field can be pointed at.** The API
 * answers a bad model with sentences like `attribute 3: path ... is not under
 * the root ...`: true, and about an attribute a person would have to count to
 * find. The checks here are `modelling::model::validate`'s own, restated
 * against the field; the API stays the authority and anything only it knows
 * -- topic collisions with another line, reachability against what the
 * gateways collect -- is shown as it wrote it.
 *
 * **A path is suggested, never imposed.** Turning `ns=2;s=Press1.Temperature`
 * into `<root>/press1/state/temperature` is a guess at what a plant calls
 * things, and it is offered in an editable field rather than written into a
 * document behind someone's back.
 */

import type { CollectedTag, Kind } from "./rawTopic";

export type { Kind };

export const KINDS: [Kind, string][] = [
  ["real", "Number"],
  ["integer", "Whole number"],
  ["boolean", "Yes or no"],
  ["text", "Text"],
];

export type TransformKind = "none" | "scale" | "unit" | "enum_to_text" | "bit_to_state";

export const TRANSFORMS: [TransformKind, string][] = [
  ["none", "As it is"],
  ["scale", "Multiplied, then added to"],
  ["unit", "In another unit"],
  ["enum_to_text", "Each number as a word"],
  ["bit_to_state", "One bit as one of two words"],
];

/** One code of an `enum_to_text` map, as two fields. */
export interface CodeDraft {
  code: string;
  text: string;
}

/**
 * Every transform's fields at once.
 *
 * All of them are held, not only the chosen one's, so switching the kind
 * twice does not throw away what was typed; `toDocument` emits only the spec
 * the kind names. The same reason `gatewayDraft` holds all three protocols.
 */
export interface TransformDraft {
  kind: TransformKind;
  factor: string;
  offset: string;
  from: string;
  to: string;
  codes: CodeDraft[];
  bit: string;
  on: string;
  off: string;
}

export interface AttributeDraft {
  /** The model's own id for this attribute. A whole number, as typed. */
  id: string;
  path: string;
  raw_topic: string;
  gateway: string;
  source: string;
  kind: Kind;
  /** `""` sends no unit, which is a value the schema allows. */
  unit: string;
  transform: TransformDraft;
}

export interface Draft {
  revision: string;
  root: string;
  attributes: AttributeDraft[];
  /**
   * The parts of a loaded document this editor does not touch: `rules`,
   * `kpis`, `shifts`, `sealing_fallback_s`. Carried so that saving does not
   * delete them.
   */
  carried: Record<string, unknown>;
}

/** One thing wrong, and the field to show it under. */
export interface Problem {
  /** A path into the draft, e.g. `attributes.2.path`. */
  field: string;
  message: string;
}

export function problemsAt(problems: Problem[], field: string): string[] {
  return problems.filter((p) => p.field === field).map((p) => p.message);
}

// --- the blanks ------------------------------------------------------------

export function blankTransform(): TransformDraft {
  return {
    kind: "none",
    factor: "",
    offset: "",
    from: "",
    to: "",
    codes: [{ code: "", text: "" }],
    bit: "",
    on: "",
    off: "",
  };
}

export function blankAttribute(id: number): AttributeDraft {
  return {
    id: String(id),
    path: "",
    raw_topic: "",
    gateway: "",
    source: "",
    kind: "real",
    unit: "",
    transform: blankTransform(),
  };
}

export function blankDraft(root = "", revision = ""): Draft {
  return { revision, root, attributes: [], carried: {} };
}

/** The lowest whole number not already used as an attribute id. */
export function nextId(attributes: AttributeDraft[]): number {
  const used = new Set(attributes.map((a) => Number(a.id.trim())));
  let n = 1;
  while (used.has(n)) n += 1;
  return n;
}

// --- suggesting a path -----------------------------------------------------

/** One address segment, as a UNS path spells names. */
export function slug(text: string): string {
  return (
    text
      // `HandlingUnit3` and `tankLevel` both carry a word boundary no
      // separator marks, and a path of `handlingunit3` is worse than one of
      // `handling_unit3` for the person reading the tree.
      .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
      .replace(/[^A-Za-z0-9]+/g, "_")
      .toLowerCase()
      .replace(/^_+|_+$/g, "")
  );
}

/**
 * The part of an address that names the point.
 *
 * An OPC UA node id carries its namespace and its identifier kind -- `ns=2;s=`
 * -- which say where the server keeps it and nothing about what it is. A
 * numeric identifier (`ns=2;i=1037`) leaves only the number, which makes a
 * legal path segment and a poor name -- which is the honest outcome: there is
 * nothing to read in that address, and the person has to name it themselves.
 */
export function addressBody(address: string): string {
  // `ns=<n>;<kind>=<identifier>`, or `<kind>=<identifier>` in namespace 0.
  // The identifier may itself contain `=`, so the split is at the first `=`
  // after the namespace, not the last one in the string.
  if (!/^(ns=\d+;)?[sibg]=/.test(address)) return address;
  const from = address.indexOf("=", address.indexOf(";") + 1);
  return from < 0 ? address : address.slice(from + 1);
}

/**
 * A path to offer for one collected tag.
 *
 * `<root>/<asset>/state/<name>`, which is the shape `validate` requires: under
 * the root, with a `/state/` segment followed by a name. An address with
 * structure in it (`Press1.Temperature`, `line1/press1/temp`) gives the asset
 * and the name; an address with none is put under the source it came from,
 * because a source is the one grouping always available.
 */
export function suggestPath(root: string, tag: CollectedTag): string {
  const parts = addressBody(tag.address)
    .split(/[./]/)
    .map(slug)
    .filter((p) => p.length > 0);
  // What somebody called it says more than where the device keeps it.
  const called = slug(tag.name ?? "");
  // Its own name for itself is the address again, and says nothing new.
  if (called.length > 0 && called !== slug(addressBody(tag.address))) parts.splice(-1, 1, called);

  const base = root.replace(/\/+$/, "");
  if (parts.length === 0) return `${base}/${slug(tag.source) || "source"}/state/point`;
  if (parts.length === 1) return `${base}/${slug(tag.source) || "source"}/state/${parts[0]}`;
  const name = parts[parts.length - 1];
  const asset = parts.slice(0, -1).join("/");
  return `${base}/${asset}/state/${name}`;
}

// --- a path as two names ---------------------------------------------------

/** What cannot be in a topic, or would split one: a space, `+`, `#`. */
export const spell = (text: string): string => text.replace(/[\s+#]/g, "_");

/**
 * A path as the machine and the name of what is read on it, which is how
 * somebody thinks of it; `null` for one that is not of that shape, which is
 * then shown whole.
 */
export function splitPath(root: string, path: string): { machine: string; name: string } | null {
  if (path === "") return { machine: "", name: "" };
  const base = `${root.replace(/\/+$/, "")}/`;
  if (!path.startsWith(base)) return null;
  const rest = path.slice(base.length);
  const at = rest.lastIndexOf("/state/");
  if (at < 0) return null;
  const name = rest.slice(at + "/state/".length);
  return name.includes("/") ? null : { machine: rest.slice(0, at), name };
}

export function joinPath(root: string, machine: string, name: string): string {
  return `${root.replace(/\/+$/, "")}/${spell(machine)}/state/${spell(name).replace(/\//g, "_")}`;
}

/** The same line somewhere else in the tree: what was under it moves along. */
export function moveRoot(draft: Draft, root: string): Draft {
  const from = `${draft.root.replace(/\/+$/, "")}/`;
  const to = `${root.replace(/\/+$/, "")}/`;
  return {
    ...draft,
    root,
    attributes: draft.attributes.map((a) =>
      a.path.startsWith(from) ? { ...a, path: to + a.path.slice(from.length) } : a,
    ),
  };
}

/**
 * What to call the next version of a line: `line1-3`.
 *
 * A revision is the primary key for every line, not one, so two lines of the
 * same name in different plants share the counting. Nobody has to think of
 * one, and one that is taken is never offered.
 */
export function nextRevision(root: string, taken: string[]): string {
  const base = slug(root.split("/").filter(Boolean).pop() ?? "") || "line";
  const highest = taken
    .filter((r) => r.startsWith(`${base}-`) && /^\d+$/.test(r.slice(base.length + 1)))
    .reduce((n, r) => Math.max(n, Number(r.slice(base.length + 1))), 0);
  return `${base}-${highest + 1}`;
}

/**
 * Attributes for the tags a gateway is collecting.
 *
 * The step the increment exists for: a person who has configured a gateway,
 * or browsed a device, should not then retype every node id into a second
 * document. Ids continue from what the draft already holds, and a tag whose
 * raw topic is already in the draft is skipped -- two attributes on one raw
 * topic is not refused by the engine, but it is almost never meant, and a
 * second click of "take these tags" should not double the model.
 */
export function attributesFrom(
  draft: Draft,
  tags: CollectedTag[],
  fallbackKind: Kind = "real",
): AttributeDraft[] {
  const held = new Set(draft.attributes.map((a) => a.raw_topic));
  const added: AttributeDraft[] = [];
  for (const tag of tags) {
    if (held.has(tag.rawTopic)) continue;
    held.add(tag.rawTopic);
    added.push({
      ...blankAttribute(nextId([...draft.attributes, ...added])),
      path: suggestPath(draft.root, tag),
      raw_topic: tag.rawTopic,
      gateway: tag.gateway,
      source: tag.source,
      // OPC UA says nothing about the type in a configuration, so this is the
      // caller's fallback and the editor marks it as a thing to check.
      kind: tag.kind ?? fallbackKind,
      unit: tag.unit ?? "",
      transform: blankTransform(),
    });
  }
  return added;
}

// --- reading a stored document --------------------------------------------

const CARRIED = ["rules", "kpis", "shifts", "sealing_fallback_s"] as const;

function asRecord(v: unknown): Record<string, unknown> {
  return v !== null && typeof v === "object" ? (v as Record<string, unknown>) : {};
}

function text(v: unknown): string {
  if (typeof v === "string") return v;
  if (typeof v === "number" && Number.isFinite(v)) return String(v);
  return "";
}

const KIND_NAMES = KINDS.map(([k]) => k as string);

function transformFrom(v: unknown): TransformDraft {
  const t = blankTransform();
  const doc = asRecord(v);
  const kind = text(doc.kind);
  const spec = asRecord(doc.spec);
  if (kind === "scale") {
    t.kind = "scale";
    t.factor = text(spec.factor);
    t.offset = text(spec.offset);
  } else if (kind === "unit") {
    t.kind = "unit";
    t.from = text(spec.from);
    t.to = text(spec.to);
  } else if (kind === "enum_to_text") {
    t.kind = "enum_to_text";
    const codes = Object.entries(spec).map(([code, label]) => ({ code, text: text(label) }));
    t.codes = codes.length > 0 ? codes : [{ code: "", text: "" }];
  } else if (kind === "bit_to_state") {
    t.kind = "bit_to_state";
    t.bit = text(spec.bit);
    t.on = text(spec.on);
    t.off = text(spec.off);
  }
  return t;
}

/** A stored model, as a draft. The inverse of `toDocument` for what it edits. */
export function fromDocument(doc: unknown): Draft {
  const d = asRecord(doc);
  const carried: Record<string, unknown> = {};
  for (const key of CARRIED) {
    if (d[key] !== undefined) carried[key] = d[key];
  }
  const attributes = (Array.isArray(d.attributes) ? d.attributes : []).map((raw) => {
    const a = asRecord(raw);
    const kind = text(a.kind);
    return {
      id: text(a.id),
      path: text(a.path),
      raw_topic: text(a.raw_topic),
      gateway: text(a.gateway),
      source: text(a.source),
      kind: (KIND_NAMES.includes(kind) ? kind : "real") as Kind,
      unit: a.unit === null ? "" : text(a.unit),
      transform: transformFrom(a.transform),
    };
  });
  return { revision: text(d.revision), root: text(d.root), attributes, carried };
}

// --- what gets sent --------------------------------------------------------

/** Reads a number as typed, or `null` when it is not one. */
export function readNumber(raw: string): number | null {
  const t = raw.trim();
  if (t.length === 0) return null;
  if (!/^-?(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?$/.test(t)) return null;
  const n = Number(t);
  return Number.isFinite(n) ? n : null;
}

function readWhole(raw: string): number | null {
  const t = raw.trim();
  if (!/^-?\d+$/.test(t)) return null;
  const n = Number(t);
  return Number.isSafeInteger(n) ? n : null;
}

function transformDocument(t: TransformDraft): Record<string, unknown> | undefined {
  if (t.kind === "none") return undefined;
  if (t.kind === "scale") {
    return {
      kind: "scale",
      spec: { factor: readNumber(t.factor) ?? 0, offset: readNumber(t.offset) ?? 0 },
    };
  }
  if (t.kind === "unit") {
    return { kind: "unit", spec: { from: t.from.trim(), to: t.to.trim() } };
  }
  if (t.kind === "enum_to_text") {
    const spec: Record<string, string> = {};
    for (const c of t.codes) {
      const code = c.code.trim();
      if (code.length > 0) spec[code] = c.text;
    }
    return { kind: "enum_to_text", spec };
  }
  return {
    kind: "bit_to_state",
    spec: { bit: readWhole(t.bit) ?? 0, on: t.on.trim(), off: t.off.trim() },
  };
}

/**
 * The document to post.
 *
 * `unit` is emitted as `null` when blank rather than left out: the schema
 * allows both, and a null is the model saying "no unit" where an absent field
 * only says nothing was written. What the editor does not edit is put back
 * exactly as it was read.
 */
export function toDocument(draft: Draft, revision = draft.revision): Record<string, unknown> {
  const attributes = draft.attributes.map((a) => {
    const out: Record<string, unknown> = {
      id: readWhole(a.id) ?? 0,
      path: a.path.trim(),
      raw_topic: a.raw_topic.trim(),
      gateway: a.gateway.trim(),
      source: a.source.trim(),
      kind: a.kind,
      unit: a.unit.trim().length > 0 ? a.unit.trim() : null,
    };
    const transform = transformDocument(a.transform);
    if (transform !== undefined) out.transform = transform;
    return out;
  });
  return {
    revision,
    root: draft.root.trim(),
    attributes,
    ...draft.carried,
  };
}

// --- what is wrong with it -------------------------------------------------

const ID = /^[a-z0-9_]+$/;

function numeric(kind: Kind): boolean {
  return kind === "integer" || kind === "real";
}

function checkTransform(a: AttributeDraft, at: string, out: Problem[]): void {
  const t = a.transform;
  const field = `${at}.transform`;
  if (t.kind === "scale") {
    if (!numeric(a.kind)) {
      out.push({ field, message: `a scale transform needs a numeric kind, not ${a.kind}` });
    }
    for (const [name, raw] of [
      ["factor", t.factor],
      ["offset", t.offset],
    ] as const) {
      if (readNumber(raw) === null) {
        out.push({ field: `${field}.${name}`, message: `${name} must be a number` });
      }
    }
  } else if (t.kind === "unit") {
    if (!numeric(a.kind)) {
      out.push({ field, message: `a unit transform needs a numeric kind, not ${a.kind}` });
    }
    if (t.from.trim().length === 0 || t.to.trim().length === 0) {
      out.push({ field, message: "a unit transform needs both from and to" });
    }
  } else if (t.kind === "enum_to_text") {
    if (a.kind !== "integer") {
      out.push({ field, message: `codes to text needs an integer kind, not ${a.kind}` });
    }
    const codes = t.codes.filter((c) => c.code.trim().length > 0);
    if (codes.length === 0) {
      out.push({ field, message: "no codes are mapped" });
    }
    for (const [i, c] of t.codes.entries()) {
      const code = c.code.trim();
      if (code.length === 0) continue;
      if (!/^-?\d+$/.test(code)) {
        out.push({ field: `${field}.codes.${i}`, message: `${code} is not a whole number` });
      }
    }
    const seen = new Set<string>();
    for (const [i, c] of t.codes.entries()) {
      const code = c.code.trim();
      if (code.length === 0) continue;
      // A duplicated key silently loses one mapping on the way to JSON, so
      // the second row would vanish with no error anywhere.
      if (seen.has(code)) {
        out.push({ field: `${field}.codes.${i}`, message: `code ${code} is mapped twice` });
      }
      seen.add(code);
    }
  } else if (t.kind === "bit_to_state") {
    if (a.kind !== "integer") {
      out.push({ field, message: `a bit transform needs an integer kind, not ${a.kind}` });
    }
    const bit = readWhole(t.bit);
    if (bit === null || bit < 0 || bit > 63) {
      out.push({ field: `${field}.bit`, message: "the bit must be a whole number from 0 to 63" });
    }
    if (t.on.trim().length === 0 || t.off.trim().length === 0) {
      out.push({ field, message: "a bit transform needs both state names" });
    }
  }
}

/**
 * Everything wrong with the draft, as the engine would see it.
 *
 * These are `modelling::model::validate`'s rules restated against fields. The
 * API remains the authority: it is asked before anything is written, and what
 * it alone knows -- a path another line already publishes to, a raw topic no
 * gateway collects -- comes back from it and is shown as it wrote it.
 */
export function problemsOf(draft: Draft): Problem[] {
  const out: Problem[] = [];
  const root = draft.root.trim();

  if (root.length === 0) {
    out.push({ field: "root", message: "Say where the line belongs" });
  } else if (root.startsWith("/") || root.endsWith("/")) {
    out.push({ field: "root", message: "Finish this with the name of the line, and do not start it with '/'" });
  }
  if (draft.attributes.length === 0) {
    out.push({ field: "attributes", message: "Take the signals of a device first" });
  }

  const ids = new Set<string>();
  const paths = new Set<string>();
  const topics = new Set<string>();

  for (const [i, a] of draft.attributes.entries()) {
    const at = `attributes.${i}`;
    const id = readWhole(a.id);
    if (id === null || id < 0) {
      out.push({ field: `${at}.id`, message: "an id must be a whole number" });
    } else if (ids.has(a.id.trim())) {
      out.push({ field: `${at}.id`, message: `id ${id} is used more than once` });
    } else {
      ids.add(a.id.trim());
    }

    const path = a.path.trim();
    if (path.length === 0 || path.endsWith("/state/")) {
      out.push({ field: `${at}.path`, message: "Give it a name" });
    } else if (path.includes("//") || path.includes("/state/state/")) {
      out.push({ field: `${at}.path`, message: "Say which machine it is on" });
    } else {
      if (root.length > 0 && !path.startsWith(`${root}/`)) {
        out.push({ field: `${at}.path`, message: `this is not under the root ${root}` });
      }
      const at_ = path.lastIndexOf("/state/");
      if (at_ < 0 || at_ + "/state/".length >= path.length) {
        out.push({
          field: `${at}.path`,
          // Not decoration: `/state/` is what separates an asset from the
          // thing being read, and the tree is built by splitting on it.
          message: "a path needs a '/state/' segment followed by a name",
        });
      }
      if (paths.has(path)) {
        out.push({
          field: `${at}.path`,
          message: "Another signal here has the same machine and name",
        });
      }
      paths.add(path);
    }

    for (const [name, value] of [
      ["gateway", a.gateway],
      ["source", a.source],
    ] as const) {
      const v = value.trim();
      if (v.length === 0) {
        out.push({ field: `${at}.${name}`, message: `a ${name} is required` });
      } else if (!ID.test(v)) {
        // Kept in step with gateway-config.schema.json: a gateway cannot be
        // configured under an id that schema refuses, so a model naming one
        // waits for readings for ever.
        out.push({ field: `${at}.${name}`, message: "only a-z, 0-9 and _" });
      }
    }

    const topic = a.raw_topic.trim();
    if (topic.length === 0) {
      out.push({ field: `${at}.raw_topic`, message: "a raw topic is required" });
    } else {
      const expected = `raw/${a.gateway.trim()}/${a.source.trim()}/`;
      if (!topic.startsWith("raw/")) {
        out.push({ field: `${at}.raw_topic`, message: "a raw topic begins 'raw/'" });
      } else if (!topic.startsWith(expected)) {
        out.push({
          field: `${at}.raw_topic`,
          // The gateway and source fields are what health marks stale, so a
          // raw topic naming different ones marks the wrong attributes.
          message: `this must begin ${expected}, which its gateway and source require`,
        });
      }
      if (topics.has(topic)) {
        out.push({
          field: `${at}.raw_topic`,
          message: "another attribute is already derived from this raw topic",
        });
      }
      topics.add(topic);
    }

    checkTransform(a, at, out);
  }
  return out;
}

// --- the draft against what it would replace -------------------------------

export interface Change {
  path: string;
  /** What the stored revision had, where it had this path. */
  before?: AttributeDraft;
  /** What the draft has. */
  after?: AttributeDraft;
  /** The fields that differ, for a path in both. */
  fields: string[];
}

export interface Diff {
  added: Change[];
  removed: Change[];
  changed: Change[];
  /** Nothing differs, so activating this would publish exactly what runs. */
  same: boolean;
}

function describe(a: AttributeDraft): Record<string, string> {
  return {
    "raw topic": a.raw_topic.trim(),
    gateway: a.gateway.trim(),
    source: a.source.trim(),
    kind: a.kind,
    unit: a.unit.trim(),
    transform: a.transform.kind,
  };
}

/**
 * What activating this draft would change, by path.
 *
 * By path and not by id, because the path is the topic: an attribute whose id
 * moved from 3 to 7 publishes to the same place and changes nothing a
 * subscriber can see, while one whose path moved leaves the old topic
 * retained and starts a new one. The second is what somebody about to
 * activate needs to be shown.
 */
export function diff(before: Draft | null, after: Draft): Diff {
  if (before === null) {
    return {
      added: after.attributes.map((a) => ({ path: a.path.trim(), after: a, fields: [] })),
      removed: [],
      changed: [],
      same: false,
    };
  }
  const byPath = new Map(before.attributes.map((a) => [a.path.trim(), a]));
  const added: Change[] = [];
  const changed: Change[] = [];
  const seen = new Set<string>();

  for (const a of after.attributes) {
    const path = a.path.trim();
    seen.add(path);
    const was = byPath.get(path);
    if (was === undefined) {
      added.push({ path, after: a, fields: [] });
      continue;
    }
    const left = describe(was);
    const right = describe(a);
    const fields = Object.keys(right).filter((k) => left[k] !== right[k]);
    if (fields.length > 0) changed.push({ path, before: was, after: a, fields });
  }

  const removed = before.attributes
    .filter((a) => !seen.has(a.path.trim()))
    .map((a) => ({ path: a.path.trim(), before: a, fields: [] }));

  return {
    added,
    removed,
    changed,
    same: added.length === 0 && removed.length === 0 && changed.length === 0,
  };
}
