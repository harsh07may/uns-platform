import { test } from "node:test";
import assert from "node:assert/strict";
import {
  blankDestination, blankRoute, chosenPath, destinationDraft, destinationPassword, destinationProblems, destinationSettings, filterOf,
  matches, plainlySent, routeWord, sends, suggestDestination, suited, takes, waits, type Destination, type DestinationDraft,
} from "./integration.ts";

const filled = (kind: DestinationDraft["kind"], over: Partial<DestinationDraft>) => ({ ...blankDestination(kind), ...over });

test("what is typed becomes what the API takes, and is shown the same again", () => {
  const cases: [DestinationDraft, Record<string, unknown>][] = [
    [filled("webhook", { address: "example.com/values?k=1" }), { url: "https://example.com/values?k=1", sign_in: "none" }],
    [
      filled("webhook", { address: "http://10.0.0.5/in", encrypted: false, signIn: "bearer", password: "t" }),
      { url: "http://10.0.0.5/in", sign_in: "bearer", allow_unencrypted: true },
    ],
    [
      filled("postgres", { address: "db", username: "uns", database: "reports", password: "p" }),
      { host: "db", port: 5432, database: "reports", username: "uns" },
    ],
    [filled("mqtt", { address: "hq:1884", encrypted: false, prefix: "eu" }), { broker: "mqtt://hq:1884", topic_prefix: "eu", allow_unencrypted: true }],
    [filled("mqtt", { address: "mqtts://hq" }), { broker: "mqtts://hq:8883" }],
  ];
  for (const [draft, settings] of cases) {
    assert.deepEqual(destinationProblems(draft), {}, draft.address);
    assert.deepEqual(destinationSettings(draft), settings);
    const stored: Destination = { id: 1, name: "", kind: draft.kind, settings, has_password: true, version: 1 };
    assert.deepEqual(destinationSettings(destinationDraft(stored)), settings);
  }
  assert.equal(suggestDestination(cases[2][0]), "PostgreSQL db");
});

test("a problem is beside the field it is about", () => {
  const fields = (d: DestinationDraft) => Object.keys(destinationProblems(d)).sort();
  assert.deepEqual(fields(blankDestination("postgres")), ["address", "database", "username"]);
  assert.deepEqual(fields(filled("webhook", { address: "http://10.0.0.5/in" })), ["address"]); // nobody accepted it yet
  assert.deepEqual(fields(filled("webhook", { address: "https://u:p@h/" })), ["address"]);
  assert.deepEqual(fields(filled("webhook", { address: "ftp://h/" })), ["address"]);
  assert.deepEqual(fields(filled("webhook", { address: "h", signIn: "bearer" })), ["password"]);
  assert.deepEqual(fields(filled("mqtt", { address: "h", prefix: "a/#" })), ["prefix"]);
});

test("a stored password stays until another is typed or none is needed", () => {
  const d = filled("webhook", { signIn: "bearer" });
  assert.equal(destinationPassword(d, true), undefined);
  assert.equal(destinationPassword({ ...d, password: "new" }, true), "new");
  assert.equal(destinationPassword({ ...d, signIn: "none" }, true), "");
});

test("a folder is everything below it and a tag is itself", () => {
  const readings = ["p/hall/a", "p/hall/b/c", "p/yard/a"].map((path) => ({ path }));
  assert.equal(sends(filterOf("p/hall", false), readings), "2 tags now");
  assert.equal(sends(filterOf("p/hall/a", true), readings), "One tag");
  assert.equal(chosenPath("p/hall/#"), "p/hall");
  assert.equal(chosenPath("p/+/a"), null);
  assert.ok(matches("p/+/a", "p/yard/a") && !matches("p/+/a", "p/hall/b/c") && !matches("p/hall", "p/hall/a"));
});

test("how a route is doing", () => {
  assert.deepEqual(routeWord("failing"), ["bad", "Not getting through"]);
  const status = (state: string) => ({ state, detail: null, since: null });
  assert.equal(waits({ waiting: 3, delay_s: 7, status: status("sending") }), "Up to date");
  assert.equal(waits({ waiting: 1200, delay_s: 600, status: status("failing") }), "1,200 waiting, the oldest for 10 min");
  assert.match(plainlySent("the certificate of its authority is not a certificate in PEM form"), /BEGIN CERTIFICATE/);
  assert.match(plainlySent("401 Unauthorized"), /did not accept/);
  assert.match(plainlySent("dial tcp: lookup hq: no such host"), /no system by that name/);
  assert.equal(plainlySent("the device is on fire"), "the device is on fire");
});

test("a mail server, as somebody types it and back", () => {
  const typed = {
    ...blankDestination("email"), address: "mail.example.com:465", from: "Plant 1 <uns@example.com>",
    to: "ann@example.com, bob@example.com\n", username: "uns", password: "x",
  };
  assert.deepEqual(destinationProblems(typed), {});
  const settings = destinationSettings(typed);
  assert.deepEqual(settings, {
    host: "mail.example.com", port: 465, security: "tls", from: "Plant 1 <uns@example.com>",
    to: ["ann@example.com", "bob@example.com"], username: "uns",
  });
  const again = destinationDraft({ id: 1, name: "Shift", kind: "email", settings, has_password: true, version: 1 });
  assert.deepEqual(destinationSettings(again), settings);
  assert.equal(destinationSettings({ ...typed, address: "mail.example.com" }).security, "starttls");
  assert.match(destinationProblems({ ...typed, to: "ann@example.com, bob" }).to, /^bob is not/);
  assert.ok(destinationProblems({ ...typed, encrypted: false }).signIn);
});

test("alarms go in the words of where they go", () => {
  const alarms = { ...blankRoute("plant-1/#"), carries: "alarms" as const };
  const as = (kind: "webhook" | "mqtt" | "email", address = "") => suited(alarms, kind, address).format;
  assert.equal(as("webhook", "https://hooks.slack.com/services/T0/B0/x"), "slack");
  assert.equal(as("webhook", "prod-1.westeurope.logic.azure.com/workflows/x"), "teams");
  assert.equal(as("webhook", "https://hooks.slack.com.evil.example/x"), "envelope");
  assert.equal(as("mqtt"), "envelope");
  assert.equal(suited(alarms, "webhook", "https://proxy.example.com", "teams").format, "teams");
  assert.equal(suited(blankRoute("plant-1/#"), "webhook", "https://hooks.slack.com/x").format, "flat");
  assert.deepEqual([takes("email", "values"), takes("postgres", "alarms"), takes("mqtt", "alarms")], [false, false, true]);
});

test("an address no mail can be sent to is not one", () => {
  const to = (to: string) => destinationProblems({ ...blankDestination("email"), address: "mail.example.com", from: "Plant <uns@example.com>", to }).to;
  assert.equal(to("ann.smith@example.com\nBob <bob@example.com>"), undefined);
  for (const odd of ["bob@example.com.", "ann..smith@example.com", ".ann@example.com", "ann.@example.com"]) assert.ok(to(odd), odd);
});
