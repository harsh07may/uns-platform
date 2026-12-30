/**
 * Sending data to another system, as somebody fills it in and as the API takes
 * it. As in `connection.ts`, what is asked for and what is worked out is
 * decided here, where a test can reach it.
 */
import type { Reading } from "../types/api";
import type { Severity } from "./alarms";
import { plainly, readHost, type Problems, type Status } from "./connection.ts";
import type { Tone } from "./tone";

export type DestinationKind = "webhook" | "postgres" | "mqtt" | "email";

/** What a route takes: part of the tree, or alarms. */
export type Carries = "values" | "alarms";

export type Format = "envelope" | "flat" | "slack" | "teams";

export interface KindOfDestination {
  kind: DestinationKind;
  name: string;
  about: string;
  example: string;
  /** For a chat service, which is a web address that wants its own words. */
  chat?: "slack" | "teams";
}

const EMAIL: KindOfDestination = {
  kind: "email",
  name: "Email",
  about: "One or more people, by way of your company's mail server.",
  example: "mail.example.com",
};

/** Where alarms can go, in the order people think of it. */
export const ALARM_KINDS: KindOfDestination[] = [
  EMAIL,
  {
    kind: "webhook", chat: "slack", name: "Slack",
    about: "A channel. In Slack, add an incoming webhook to it and copy its address.",
    example: "https://hooks.slack.com/services/…",
  },
  {
    kind: "webhook", chat: "teams", name: "Microsoft Teams",
    about: "A channel. In Teams, add a workflow that posts when a webhook request arrives, and copy its address.",
    example: "https://….logic.azure.com/workflows/…",
  },
  {
    kind: "webhook", name: "Web address (webhook)",
    about: "Another service, or your own program. Alarms are sent there as JSON.",
    example: "https://example.com/alarms",
  },
  { kind: "mqtt", name: "MQTT broker", about: "Another broker, on the topic _alarm/notice.", example: "broker.example.com" },
];

export const DESTINATION_KINDS: KindOfDestination[] = [
  {
    kind: "webhook",
    name: "Web address (webhook)",
    about: "Most cloud services, and your own programs. Values are sent there as JSON.",
    example: "https://example.com/values",
  },
  {
    kind: "postgres",
    name: "PostgreSQL",
    about: "A database for reports and analysis. Each value becomes a row in one table.",
    example: "db.example.com",
  },
  {
    kind: "mqtt",
    name: "MQTT broker",
    about: "Another broker, such as a company-wide one. It gets the same tree of topics.",
    example: "broker.example.com",
  },
];

export const kindNamed = (kind: DestinationKind) =>
  kind === "email" ? EMAIL : (DESTINATION_KINDS.find((k) => k.kind === kind) ?? DESTINATION_KINDS[0]);

/** Whether this kind of destination takes that. */
export const takes = (kind: DestinationKind, carries: Carries) =>
  carries === "alarms" ? kind !== "postgres" : kind !== "email";

/** The chat service an address belongs to. */
export function chatAt(address: string): "slack" | "teams" | null {
  let host: string;
  try {
    host = new URL(webAddress(address)).hostname.toLowerCase();
  } catch {
    return null;
  }
  if (host === "hooks.slack.com") return "slack";
  return /\.(logic\.azure\.com|powerplatform\.com|webhook\.office\.com)$/.test(host) ? "teams" : null;
}

export interface Destination {
  id: number;
  name: string;
  kind: DestinationKind;
  settings: Record<string, unknown>;
  has_password: boolean;
  version: number;
}

export type SignIn = "none" | "basic" | "bearer";

export interface DestinationDraft {
  kind: DestinationKind;
  name: string;
  /** As typed: a whole web address, or a host with perhaps a port. */
  address: string;
  /** Off is somebody accepting that it is not. */
  encrypted: boolean;
  signIn: SignIn;
  username: string;
  password: string;
  database: string;
  table: string;
  prefix: string;
  certificate: string;
  /** Of an email: who it is from, and to whom, one on a line. */
  from: string;
  to: string;
  /** How a mail server encrypts, when that is not the usual way for its port. */
  security: "" | "starttls" | "tls";
}

export const blankDestination = (kind: DestinationKind): DestinationDraft => ({
  kind,
  name: "",
  address: "",
  encrypted: true,
  signIn: kind === "postgres" || kind === "email" ? "basic" : "none",
  username: "",
  password: "",
  database: "",
  table: "",
  prefix: "",
  certificate: "",
  from: "",
  to: "",
  security: "",
});

const PORT = { postgres: () => "5432", email: () => "587", mqtt: (encrypted: boolean) => (encrypted ? "8883" : "1883") };

/** Mail servers encrypt from the start on 465, and after a first word on others. */
const usualSecurity = (port: string) => (port === "465" ? "tls" : "starttls");

/** The addresses in a field, however somebody put them there. */
export const mailAddresses = (typed: string) => typed.split(/[\n,;]+/).map((a) => a.trim()).filter((a) => a !== "");

const isMailAddress = (typed: string) => !/(^|[<@.])\.|\.($|[@>])/.test(typed.trim()) && /^([^<>]*<[^\s<>,;@]+@[^\s<>,;@]+>|[^\s<>,;@]+@[^\s<>,;@]+)$/.test(typed.trim());

/** A web address in full; somebody who leaves out the beginning means https. */
const webAddress = (typed: string) => (/^[a-z][a-z0-9+.-]*:\/\//i.test(typed.trim()) ? typed.trim() : `https://${typed.trim()}`);

export const isOpenWeb = (d: DestinationDraft) => d.kind === "webhook" && /^http:\/\//i.test(d.address.trim());

function hostOf(d: DestinationDraft) {
  const kind = d.kind === "webhook" ? "mqtt" : d.kind;
  const bare = d.address.trim().replace(/^(postgres(ql)?|mqtts?|smtps?|ssl|tls|tcp):\/\//i, "");
  return readHost(bare, PORT[kind](d.encrypted), kindNamed(kind).example);
}

export function destinationProblems(d: DestinationDraft, hasPassword = false): Problems {
  const out: Problems = {};
  if (d.kind === "webhook") {
    let url: URL | null = null;
    try {
      url = new URL(webAddress(d.address));
    } catch {
      // Said below.
    }
    if (d.address.trim() === "") out.address = "Type or paste the address";
    else if (url === null || !/^https?:$/.test(url.protocol)) out.address = "A web address looks like https://example.com/values";
    else if (url.username || url.password) out.address = "Leave the username and password out of the address, and type them below";
    else if (isOpenWeb(d) && d.encrypted) out.address = "This address is not encrypted. Use https://, or accept that below";
  } else {
    const at = hostOf(d);
    if ("problem" in at) out.address = d.address.trim() === "" ? "Type its address" : at.problem;
    else if (at.path !== "") out.address = "Only the name and port go here";
  }
  if (d.kind === "postgres") {
    if (d.database.trim() === "") out.database = "Type the name of the database";
    if (d.table.trim() !== "" && !/^[a-z_][a-z0-9_]{0,62}(\.[a-z_][a-z0-9_]{0,62})?$/.test(d.table.trim())) {
      out.table = "Small letters, digits and _, such as uns_values or plant.uns_values";
    }
  }
  if (d.kind === "mqtt" && (/[+#]/.test(d.prefix) || d.prefix.trim().endsWith("/"))) {
    out.prefix = "Without + or #, and without a slash at the end";
  }
  if (d.kind === "email") {
    if (!isMailAddress(d.from)) out.from = d.from.trim() === "" ? "Type the address it comes from" : "That is not an email address";
    const to = mailAddresses(d.to);
    const odd = to.find((a) => !isMailAddress(a));
    if (to.length === 0) out.to = "Type at least one address";
    else if (odd !== undefined) out.to = `${odd} is not an email address`;
    else if (to.length > 50) out.to = "At most 50 addresses";
    if (!d.encrypted && d.signIn !== "none") out.signIn = "A password is not sent without encryption";
  }
  if (d.signIn === "basic" && d.username.trim() === "") out.username = "Type the username";
  if (d.signIn !== "none" && d.kind !== "postgres" && d.password === "" && !hasPassword) {
    out.password = d.signIn === "bearer" ? "Paste the token" : "Type the password";
  }
  return out;
}

export function destinationSettings(d: DestinationDraft): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  if (d.kind === "webhook") {
    out.url = webAddress(d.address);
    out.sign_in = d.signIn;
    if (isOpenWeb(d) && !d.encrypted) out.allow_unencrypted = true;
  } else {
    const at = hostOf(d);
    if ("problem" in at) return {};
    if (d.kind === "postgres") {
      out.host = at.host.replace(/^\[|\]$/g, "");
      out.port = Number(at.port);
      out.database = d.database.trim();
      if (d.table.trim() !== "") out.table = d.table.trim();
    } else if (d.kind === "email") {
      out.host = at.host.replace(/^\[|\]$/g, "");
      out.port = Number(at.port);
      out.security = d.security || usualSecurity(at.port);
      out.from = d.from.trim();
      out.to = mailAddresses(d.to);
    } else {
      out.broker = `${d.encrypted ? "mqtts" : "mqtt"}://${at.host}:${at.port}`;
      if (d.prefix.trim() !== "") out.topic_prefix = d.prefix.trim();
    }
    if (!d.encrypted) out.allow_unencrypted = true;
  }
  if (d.signIn === "basic") out.username = d.username.trim();
  if (d.certificate.trim() !== "") out.ca_certificate = d.certificate.trim();
  return out;
}

/** `undefined` leaves the stored password as it is, and `""` takes it away. */
export function destinationPassword(d: DestinationDraft, had: boolean): string | undefined {
  if (d.signIn === "none") return had ? "" : undefined;
  return d.password === "" ? undefined : d.password;
}

const text = (v: unknown): string => (typeof v === "string" ? v : typeof v === "number" ? String(v) : "");

/** Where it is, short enough for a table. */
export function destinationAddress(d: Pick<Destination, "kind" | "settings">): string {
  const s = d.settings;
  if (d.kind === "webhook") return text(s.url).replace(/^https?:\/\//, "").replace(/[/?#].*$/, "");
  if (d.kind === "mqtt") return text(s.broker).replace(/^mqtts?:\/\//, "");
  const host = text(s.host);
  return `${host.includes(":") ? `[${host}]` : host}:${text(s.port) || (d.kind === "email" ? "587" : "5432")}`;
}

export function destinationDraft(d: Destination): DestinationDraft {
  const s = d.settings;
  const username = text(s.username);
  return {
    ...blankDestination(d.kind),
    name: d.name,
    address: d.kind === "webhook" ? text(s.url) : destinationAddress(d),
    encrypted: s.allow_unencrypted !== true,
    signIn: d.kind === "webhook" ? ((text(s.sign_in) || "none") as SignIn) : username === "" ? "none" : "basic",
    username,
    database: text(s.database),
    table: text(s.table),
    prefix: text(s.topic_prefix),
    certificate: text(s.ca_certificate),
    from: text(s.from),
    to: Array.isArray(s.to) ? s.to.map(text).join("\n") : "",
    security: text(s.security) === usualSecurity(text(s.port) || "587") ? "" : (text(s.security) as DestinationDraft["security"]),
  };
}

/** Everything a test of it is a test of. */
export const triedKey = (d: DestinationDraft) => JSON.stringify({ ...d, name: "" });

export function suggestDestination(d: DestinationDraft): string {
  const chat = d.kind === "webhook" ? chatAt(d.address) : null;
  if (chat !== null) return chat === "slack" ? "Slack" : "Teams";
  if (d.kind === "email") {
    const to = mailAddresses(d.to);
    return to.length === 0 ? "Email" : `Email to ${to[0].replace(/^.*<|>$/g, "")}${to.length > 1 ? ` and ${to.length - 1} more` : ""}`;
  }
  const what = { webhook: "Webhook", postgres: "PostgreSQL", mqtt: "MQTT" }[d.kind];
  const at = destinationAddress({ kind: d.kind, settings: destinationSettings(d) }).replace(/:\d+$/, "");
  return `${what} ${at}`.trim();
}

// --- what is sent ------------------------------------------------------------

export interface Route {
  id: number;
  name: string;
  destination_id: number;
  filter: string;
  format: Format;
  batch_size: number;
  interval_ms: number;
  enabled: boolean;
  carries: Carries;
  least_severity: Severity;
  began_only: boolean;
  version: number;
  status: Status;
  waiting: number;
  delay_s: number;
  delivered_at: string | null;
  set_aside: number;
  dropped: number;
}

/** A folder is everything below it, also what is added later; a tag is itself. */
export const filterOf = (path: string, isTag: boolean) => (isTag ? path : `${path}/#`);

/** The folder or tag a filter was made from. `null` for one with a + in it,
 *  which somebody wrote through the API. */
export function chosenPath(filter: string): string | null {
  const path = filter.replace(/\/#$/, "");
  return /[+#]/.test(path) ? null : path;
}

export function matches(filter: string, topic: string): boolean {
  const want = filter.split("/");
  const have = topic.split("/");
  for (let i = 0; i < want.length; i++) {
    if (want[i] === "#") return true;
    if (i >= have.length || (want[i] !== "+" && want[i] !== have[i])) return false;
  }
  return want.length === have.length;
}

/** What a route sends, in words. */
export function sends(filter: string, readings: Pick<Reading, "path">[]): string {
  const tags = readings.filter((r) => matches(filter, r.path)).length;
  if (!filter.endsWith("#") && !filter.includes("+")) return tags === 0 ? "One tag, which has no value yet" : "One tag";
  return tags === 0 ? "No tags yet" : tags === 1 ? "1 tag now" : `${tags} tags now`;
}

/** What a route for alarms sends, in words. */
export function tells(least: Severity, over: boolean): string {
  const what = { info: "Every alarm", warning: "Critical alarms and warnings", critical: "Critical alarms only" }[least];
  return `${what}, ${over ? "and when they are over" : "not when they are over"}`;
}

export function suggestRoute(filter: string, to: string): string {
  return `${chosenPath(filter)?.split("/").at(-1) ?? filter} to ${to}`;
}

export interface RouteDraft {
  name: string;
  destination: number | null;
  filter: string;
  format: Format;
  /** As typed. */
  batch: string;
  seconds: string;
  carries: Carries;
  /** Of alarms: at least this serious, and whether also when they are over. */
  least: Severity;
  over: boolean;
}

export const blankRoute = (filter: string): RouteDraft => ({
  name: "",
  destination: null,
  filter,
  format: "flat",
  batch: "100",
  seconds: "1",
  carries: "values",
  least: "warning",
  over: true,
});

/** The draft for a destination of this kind: alarms go in its own words, and a
 *  mail waits a little longer for others to put with it. */
export function suited(d: RouteDraft, kind: DestinationKind, address: string, chat: "slack" | "teams" | null = null): RouteDraft {
  if (d.carries === "values") return { ...d, format: d.format === "envelope" ? "envelope" : "flat" };
  const format = kind === "webhook" ? (chatAt(address) ?? chat ?? "envelope") : "envelope";
  return { ...d, format, seconds: kind === "email" ? "10" : "2" };
}

export const routeDraft = (r: Route): RouteDraft => ({
  name: r.name,
  destination: r.destination_id,
  filter: r.filter,
  format: r.format,
  batch: String(r.batch_size),
  seconds: String(r.interval_ms / 1000),
  carries: r.carries,
  least: r.least_severity,
  over: !r.began_only,
});

export function routeProblems(d: RouteDraft): Problems {
  const out: Problems = {};
  const batch = Number(d.batch);
  if (!/^\d+$/.test(d.batch.trim()) || batch < 1 || batch > 1000) out.batch = "A whole number from 1 to 1000";
  const seconds = Number(d.seconds);
  if (!/^\d+(\.\d+)?$/.test(d.seconds.trim()) || seconds > 3600) out.seconds = "A number from 0 to 3600";
  return out;
}

export const routeBody = (d: RouteDraft) => ({
  name: d.name.trim(),
  destination_id: d.destination,
  filter: d.filter,
  format: d.format,
  batch_size: Number(d.batch),
  interval_ms: Math.round(Number(d.seconds) * 1000),
  carries: d.carries,
  least_severity: d.least,
  began_only: !d.over,
});

// --- how it is doing -----------------------------------------------------------

const SAID: Record<string, [Tone, string]> = {
  sending: ["ok", "Sending"],
  catching_up: ["warn", "Catching up"],
  failing: ["bad", "Not getting through"],
  not_running: ["bad", "Not running"],
  refused: ["bad", "Refused"],
  pending: ["info", "Starting"],
  off: ["neutral", "Off"],
};

export const routeWord = (state: string): [Tone, string] => SAID[state] ?? ["info", state];

/** How many routes somebody has to look at. */
export const troubled = (routes: Route[]) => routes.filter((r) => routeWord(r.status.state)[0] === "bad").length;

export function span(seconds: number): string {
  if (seconds < 90) return `${Math.round(seconds)} s`;
  if (seconds < 90 * 60) return `${Math.round(seconds / 60)} min`;
  if (seconds < 36 * 3600) return `${Math.round(seconds / 3600)} h`;
  return `${Math.round(seconds / 86400)} days`;
}

/** What has not been sent yet. A route that keeps up always has a few on their
 *  way, and the API knows when it does not. */
export function waits(r: Pick<Route, "waiting" | "delay_s" | "status">): string {
  if (r.waiting === 0 || r.status.state === "sending") return "Up to date";
  return `${r.waiting.toLocaleString("en")} waiting, the oldest for ${span(r.delay_s)}`;
}

const MEANS: [RegExp, string][] = [
  [/does not support STARTTLS/i, "This mail server does not offer encryption on that port. Try 465, or choose Not encrypted if you accept that."],
  [/\b53[45]\b|does not support SMTP AUTH/i, "It did not accept the username and password. Some mail services want a password made for programs."],
  [/password authentication failed|\b28P01\b|\b401\b|not authori[sz]ed|bad user ?name or password/i, "It did not accept the username, password or token."],
  [/\b403\b|permission denied/i, "It does not let this user write there."],
  [/\b404\b/, "There is nothing at that address. Check all of it, also what comes after the name."],
  [/\b3D000\b|database .* does not exist/i, "There is no database by that name."],
  [/not a certificate in PEM form/i, "The certificate under Advanced is not one. Paste all of it, from BEGIN CERTIFICATE to END CERTIFICATE."],
  [/x509|certificate/i, "Its certificate is not trusted here. If your company signs its own, add that certificate under Advanced."],
  [/refused TLS|does not support SSL|not support TLS|first record does not look like a TLS/i, "It does not offer encryption. Choose Not encrypted if you accept that."],
];

/** Why it is not getting through, in words somebody can act on. */
export function plainlySent(reason: string): string {
  const ours = MEANS.find(([said]) => said.test(reason))?.[1];
  if (ours !== undefined) return ours;
  const plain = plainly(reason);
  return plain === reason ? reason : plain.replace(/\bdevice\b/g, "system");
}
