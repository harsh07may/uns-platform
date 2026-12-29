/**
 * Sending data to another system, as somebody fills it in and as the API takes
 * it. As in `connection.ts`, what is asked for and what is worked out is
 * decided here, where a test can reach it.
 */
import type { Reading } from "../types/api";
import { plainly, readHost, type Problems, type Status } from "./connection.ts";
import type { Tone } from "./tone";

export type DestinationKind = "webhook" | "postgres" | "mqtt";

export const DESTINATION_KINDS: { kind: DestinationKind; name: string; about: string; example: string }[] = [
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
  DESTINATION_KINDS.find((k) => k.kind === kind) ?? DESTINATION_KINDS[0];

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
}

export const blankDestination = (kind: DestinationKind): DestinationDraft => ({
  kind,
  name: "",
  address: "",
  encrypted: true,
  signIn: kind === "postgres" ? "basic" : "none",
  username: "",
  password: "",
  database: "",
  table: "",
  prefix: "",
  certificate: "",
});

const PORT = { postgres: () => "5432", mqtt: (encrypted: boolean) => (encrypted ? "8883" : "1883") };

/** A web address in full; somebody who leaves out the beginning means https. */
const webAddress = (typed: string) => (/^[a-z][a-z0-9+.-]*:\/\//i.test(typed.trim()) ? typed.trim() : `https://${typed.trim()}`);

export const isOpenWeb = (d: DestinationDraft) => d.kind === "webhook" && /^http:\/\//i.test(d.address.trim());

function hostOf(d: DestinationDraft) {
  const kind = d.kind === "postgres" ? "postgres" : "mqtt";
  const bare = d.address.trim().replace(/^(postgres(ql)?|mqtts?|ssl|tls|tcp):\/\//i, "");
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
  return `${host.includes(":") ? `[${host}]` : host}:${text(s.port) || "5432"}`;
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
  };
}

/** Everything a test of it is a test of. */
export const triedKey = (d: DestinationDraft) => JSON.stringify({ ...d, name: "" });

export function suggestDestination(d: DestinationDraft): string {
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
  format: "envelope" | "flat";
  batch_size: number;
  interval_ms: number;
  enabled: boolean;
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

export function suggestRoute(filter: string, to: string): string {
  return `${chosenPath(filter)?.split("/").at(-1) ?? filter} to ${to}`;
}

export interface RouteDraft {
  name: string;
  destination: number | null;
  filter: string;
  format: Route["format"];
  /** As typed. */
  batch: string;
  seconds: string;
}

export const blankRoute = (filter: string): RouteDraft => ({
  name: "",
  destination: null,
  filter,
  format: "flat",
  batch: "100",
  seconds: "1",
});

export const routeDraft = (r: Route): RouteDraft => ({
  name: r.name,
  destination: r.destination_id,
  filter: r.filter,
  format: r.format,
  batch: String(r.batch_size),
  seconds: String(r.interval_ms / 1000),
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
