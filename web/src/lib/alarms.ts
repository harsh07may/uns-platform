/**
 * Alarms: what is wrong, the rules that say so, and what the codes of a
 * machine mean. What the screens show and what they send is decided here,
 * where a test can reach it.
 */
import type { Reading } from "../types/api";
import type { Problems } from "./connection.ts";
import type { Tone } from "./tone";

export type Severity = "critical" | "warning" | "info";

export const SEVERITIES: { severity: Severity; name: string; about: string }[] = [
  { severity: "critical", name: "Critical", about: "Somebody has to act now." },
  { severity: "warning", name: "Warning", about: "Somebody has to look at it." },
  { severity: "info", name: "Info", about: "Good to know. Nobody has to acknowledge it." },
];

const RANK: Record<Severity, number> = { critical: 0, warning: 1, info: 2 };

export const severityWord = (s: Severity): [Tone, string] =>
  s === "critical" ? ["bad", "Critical"] : s === "warning" ? ["warn", "Warning"] : ["info", "Info"];

export interface Alarm {
  id: number;
  about: "tag" | "device" | "service";
  subject: string;
  device_id: number | null;
  severity: Severity;
  message: string;
  value: Reading["value"];
  unit: string | null;
  began_at: string;
  ended_at: string | null;
  end_reason: string | null;
  late: boolean;
  acked_at: string | null;
  acked_by: string | null;
  comment: string | null;
}

/** Whether anybody would notice something new, and if not, since when. */
export interface Watching {
  ok: boolean;
  since: string | null;
}

export const needsSomebody = (a: Alarm) => a.acked_at === null && a.severity !== "info";

/** What nobody has seen first, then the most serious, then the newest. */
export const inOrder = (alarms: Alarm[]): Alarm[] =>
  [...alarms].sort(
    (a, b) =>
      Number(needsSomebody(b)) - Number(needsSomebody(a)) ||
      RANK[a.severity] - RANK[b.severity] ||
      Date.parse(b.began_at) - Date.parse(a.began_at) ||
      b.id - a.id,
  );

/** The number beside Alarms on the way in. Nobody watching is one too. */
export const attention = (alarms: Alarm[], watching: Watching) => alarms.filter(needsSomebody).length + (watching.ok ? 0 : 1);

/** Why there is nothing to show. The three mean very different things. */
export function nothing(alarms: Alarm[], watching: Watching, rules: number): "away" | "no rules" | "all is well" | null {
  if (alarms.length > 0) return null;
  if (!watching.ok) return "away";
  return rules === 0 ? "no rules" : "all is well";
}

export function lasted(from: string, to: string | number): string {
  const s = Math.max(0, Math.round(((typeof to === "number" ? to : Date.parse(to)) - Date.parse(from)) / 1000));
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`;
  const days = Math.floor(s / 86400);
  return `${days} ${days === 1 ? "day" : "days"} ${Math.floor((s % 86400) / 3600)} h`;
}

const shown = (value: Reading["value"], unit: string | null) =>
  value === null || value === undefined ? "" : `${String(value)}${unit ? ` ${unit}` : ""}`;

export const valueOf = (a: Alarm) => shown(a.value, a.unit);

/** The machine and the tag: `oven2 temperature`. As the service says it. */
export function tagName(path: string): string {
  const levels = path.split("/");
  const name = levels.at(-1) ?? "";
  return levels.length > 2 && levels.at(-2) === "state" ? `${levels.at(-3)} ${name}` : name;
}

// --- rules -------------------------------------------------------------------

export type Kind = "above" | "below" | "on" | "off" | "bit" | "codes" | "no_data";

export interface Rule {
  id: number;
  kind: Kind;
  tag: string | null;
  connection_id: number | null;
  limit_value: number | null;
  deadband: number;
  delay_s: number;
  bit: number | null;
  code_table_id: number | null;
  severity: Severity;
  message: string | null;
  enabled: boolean;
  version: number;
  /** The name of the device it is about. */
  device: string | null;
  tag_exists: boolean;
}

const KIND_WORDS: Record<Exclude<Kind, "no_data">, string> = {
  above: "is above",
  below: "is below",
  on: "is on",
  off: "is off",
  bit: "has a bit on",
  codes: "shows a code from a list",
};

/** The kinds of alarm that make sense for what the tag reads now. Before it
 *  has a value it can be anything, and the API knows its type. */
export function kindsFor(value: Reading["value"] | undefined): [Kind, string][] {
  const kinds: Exclude<Kind, "no_data">[] =
    typeof value === "string" ? []
    : typeof value === "boolean" ? ["on", "off"]
    : typeof value === "number" && !Number.isInteger(value) ? ["above", "below"]
    : ["above", "below", "on", "off", "bit", "codes"];
  return kinds.map((k) => [k, KIND_WORDS[k]]);
}

export interface RuleDraft {
  kind: Kind;
  tag: string | null;
  /** As typed, all of these. */
  limit: string;
  deadband: string;
  delay: string;
  bit: string;
  codes: number | null;
  severity: Severity;
  message: string;
}

export const blankRule = (tag: string | null, value?: Reading["value"]): RuleDraft => ({
  kind: kindsFor(value)[0]?.[0] ?? "above",
  tag,
  limit: "",
  deadband: "",
  delay: "",
  bit: "",
  codes: null,
  severity: "warning",
  message: "",
});

export const ruleDraft = (r: Rule): RuleDraft => ({
  kind: r.kind,
  tag: r.tag,
  limit: r.limit_value === null ? "" : String(r.limit_value),
  deadband: r.deadband === 0 ? "" : String(r.deadband),
  delay: r.delay_s === 0 ? "" : String(r.delay_s),
  bit: r.bit === null ? "" : String(r.bit),
  codes: r.code_table_id,
  severity: r.severity,
  message: r.message ?? "",
});

/** A number as people type it, also with a decimal comma. */
export function readNumber(typed: string): number | null {
  const text = typed.trim().replace(",", ".");
  return /^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i.test(text) ? Number(text) : null;
}

const isLimit = (kind: Kind) => kind === "above" || kind === "below";

export function ruleProblems(d: RuleDraft): Problems {
  const out: Problems = {};
  if (d.tag === null) out.tag = "Choose a tag";
  if (isLimit(d.kind) && readNumber(d.limit) === null) out.limit = "Type a number";
  if (isLimit(d.kind) && d.deadband.trim() !== "" && !((readNumber(d.deadband) ?? -1) >= 0)) out.deadband = "A number from 0 up";
  if (d.kind === "bit" && !(/^\d+$/.test(d.bit.trim()) && Number(d.bit) < 64)) out.bit = "A number from 0 to 63";
  if (d.kind === "codes" && d.codes === null) out.codes = "Choose a list";
  if (d.delay.trim() !== "" && !(/^\d+$/.test(d.delay.trim()) && Number(d.delay) <= 86400)) out.delay = "Whole seconds, at most 86400";
  if (d.message.trim().length > 200) out.message = "At most 200 characters";
  return out;
}

export const ruleBody = (d: RuleDraft) => ({
  kind: d.kind,
  tag: d.tag,
  limit_value: isLimit(d.kind) ? readNumber(d.limit) : null,
  deadband: isLimit(d.kind) ? (readNumber(d.deadband) ?? 0) : 0,
  delay_s: Number(d.delay.trim() || "0"),
  bit: d.kind === "bit" ? Number(d.bit) : null,
  code_table_id: d.kind === "codes" ? d.codes : null,
  severity: d.severity,
  message: d.message.trim() || null,
});

/** What a rule says, as one sentence. */
export function sentence(d: RuleDraft, list: string | undefined, unit: string | null | undefined): string {
  const name = d.tag === null ? "the tag" : tagName(d.tag);
  const limit = `${d.limit.trim() || "…"}${unit ? ` ${unit}` : ""}`;
  const what: Record<Kind, string> = {
    above: `is above ${limit}`,
    below: `is below ${limit}`,
    on: "is on",
    off: "is off",
    bit: `has bit ${d.bit.trim() || "…"} on`,
    codes: `shows a code from ${list ?? "…"}`,
    no_data: "sends nothing new",
  };
  const delay = Number(d.delay.trim() || "0");
  return `${severityWord(d.severity)[1]} when ${name} ${what[d.kind]}${delay > 0 ? ` for ${span(delay)}` : ""}`;
}

export function ruleSentence(r: Rule, list: string | undefined, unit?: string | null): string {
  if (r.kind === "no_data") return `${severityWord(r.severity)[1]} when ${r.device ?? "a device"} sends nothing new for ${span(r.delay_s)}`;
  return sentence(ruleDraft(r), list, unit);
}

export function span(seconds: number): string {
  if (seconds % 86400 === 0 && seconds > 0) return seconds === 86400 ? "a day" : `${seconds / 86400} days`;
  if (seconds % 3600 === 0 && seconds > 0) return seconds === 3600 ? "an hour" : `${seconds / 3600} hours`;
  if (seconds % 60 === 0 && seconds > 0) return seconds === 60 ? "a minute" : `${seconds / 60} minutes`;
  return `${seconds} seconds`;
}

/** Whether the value there is now would be an alarm. `null` when that cannot
 *  be said, because the rule is not finished or there is no good value. */
export function wouldBe(d: RuleDraft, reading: Pick<Reading, "value" | "quality"> | undefined, list?: CodeTable): boolean | null {
  if (reading === undefined || reading.quality !== "good" || reading.value === null) return null;
  const v = reading.value;
  const limit = readNumber(d.limit);
  const bit = (word: number, n: number) => (BigInt(Math.trunc(word)) >> BigInt(n)) & 1n;
  switch (d.kind) {
    case "above": return typeof v === "number" && limit !== null ? v > limit : null;
    case "below": return typeof v === "number" && limit !== null ? v < limit : null;
    case "on": return typeof v === "string" ? null : Boolean(v);
    case "off": return typeof v === "string" ? null : !v;
    case "bit": return typeof v === "number" && ruleProblems(d).bit === undefined ? bit(v, Number(d.bit)) === 1n : null;
    case "codes": {
      if (typeof v !== "number" || list === undefined) return null;
      const quiet = new Set(list.entries.filter((e) => e.severity === "none").map((e) => e.code));
      if (list.reads === "number") return v !== 0 && !quiet.has(v);
      return Array.from({ length: 64 }, (_, n) => n).some((n) => bit(v, n) === 1n && !quiet.has(n));
    }
    case "no_data": return null;
  }
}

/** Minutes as somebody types them for "nothing arrives". */
export function readMinutes(typed: string): number | null {
  const n = readNumber(typed);
  return n !== null && n >= 1 && n <= 7 * 24 * 60 ? Math.round(n * 60) : null;
}

// --- codes -------------------------------------------------------------------

export interface Entry {
  code: number;
  text: string;
  /** Absent: as serious as the rule says. */
  severity?: Severity | "none";
}

export interface CodeTable {
  id: number;
  name: string;
  reads: "number" | "bits";
  entries: Entry[];
  version: number;
  /** How many rules use it. */
  rules: number;
}

const SEVERITY_WORDS: Record<string, Entry["severity"]> = {
  critical: "critical", warning: "warning", info: "info", none: "none",
};

/** Codes as they come out of a manual, a spreadsheet or a CSV file: a number,
 *  what it means and perhaps how serious, with a tab, `;` or `,` between. */
export function readCodes(typed: string): { entries: Entry[]; wrong: { line: number; text: string; why: string }[] } {
  const entries: Entry[] = [];
  const wrong: { line: number; text: string; why: string }[] = [];
  const seen = new Set<number>();
  const plain = (cell: string) => {
    const text = cell.trim();
    return /^".*"$/s.test(text) ? text.slice(1, -1).replace(/""/g, '"').trim() : text;
  };
  let first = true;
  typed.split(/\r?\n/).forEach((text, i) => {
    if (text.trim() === "") return;
    const heading = first;
    first = false;
    const bad = (why: string) => wrong.push({ line: i + 1, text: text.trim(), why });
    const m = /^\s*"?(-?\d+|0x[0-9a-f]+)"?\s*([\t;,])(.*)$/i.exec(text);
    if (m === null) {
      // A spreadsheet has names above its columns.
      if (!heading || /^\s*"?-?\d/.test(text)) bad("a line is a number, then what it means");
      return;
    }
    const code = Number(m[1]);
    let what = m[3];
    let severity: Entry["severity"];
    const last = what.lastIndexOf(m[2]);
    if (last >= 0) {
      const word = plain(what.slice(last + 1)).toLowerCase();
      if (word === "" || word in SEVERITY_WORDS) {
        severity = SEVERITY_WORDS[word];
        what = what.slice(0, last);
      }
    }
    const says = plain(what);
    if (says === "") bad("it does not say what the code means");
    else if (!Number.isSafeInteger(code)) bad("the number is too large");
    else if (seen.has(code)) bad(`${code} is there already`);
    else {
      seen.add(code);
      entries.push(severity === undefined ? { code, text: says } : { code, text: says, severity });
    }
  });
  return { entries, wrong };
}

/** The other way round, to be changed and read again. */
export const writeCodes = (entries: Entry[]): string =>
  entries
    .map((e) => {
      // A last part that reads as a severity has to be followed by one.
      const text = e.severity === undefined && /;\s*(critical|warning|info|none)?\s*$/i.test(e.text) ? `${e.text};` : e.text;
      return e.severity === undefined ? `${e.code}; ${text}` : `${e.code}; ${text}; ${e.severity}`;
    })
    .join("\n");

/** Who saw an alarm. The API says it the way the audit trail does: what kind
 *  of caller, its number, and its name. */
export function whoSaw(by: string): string {
  const [, kind, name] = /^(user|token):\d+:(.*)$/.exec(by) ?? [];
  return kind === undefined ? by : kind === "token" ? `${name} (API token)` : name;
}
