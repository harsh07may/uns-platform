import { test } from "node:test";
import assert from "node:assert/strict";
import {
  ADVANCED, KINDS, addressOf, blank, browsesAtOnce, draftOf, guessPayload, losses, passwordOf, plainly, pointerOf, readAddress,
  readRegister, settingsOf, signalProblems, statusWord, suggestName, summary, whereKey, whereProblems,
  type Connection, type Draft, type Protocol,
} from "./connection.ts";

const opcua = (over: Partial<Draft> = {}): Draft => ({ ...blank("opcua"), address: "192.168.0.10", ...over });
const stored = (d: Draft, over: Partial<Connection> = {}): Connection => ({
  id: 1, runtime: "edge", key: "press", name: d.name, protocol: d.protocol, enabled: true, version: 1,
  settings: settingsOf(d), has_password: false, signal_count: d.signals.length, signals: d.signals,
  status: { state: "connected", detail: null, since: null }, created_by: "", updated_at: "", updated_by: "", ...over,
});

test("an address is enough to try a device of any kind", () => {
  for (const { protocol, example } of KINDS) {
    const d = { ...blank(protocol), address: example };
    assert.deepEqual(whereProblems(d), {}, protocol);
  }
  assert.deepEqual(settingsOf(opcua()), {
    endpoint: "opc.tcp://192.168.0.10:4840",
    security_policy: "Basic256Sha256",
    security_mode: "SignAndEncrypt",
  });
  assert.deepEqual(settingsOf({ ...blank("modbus_tcp"), address: "10.0.0.5" }), { host: "10.0.0.5", port: 502 });
});

test("an address is understood however it is written", () => {
  const read = (p: Protocol, t: string, e = true) => {
    const a = readAddress(p, t, e);
    return "problem" in a ? a.problem : `${a.host}:${a.port}${a.path}`;
  };
  assert.equal(read("opcua", " opc.tcp://plc:4841/server "), "plc:4841/server");
  assert.equal(read("opcua", "plc.local"), "plc.local:4840");
  assert.equal(read("mqtt", "mqtt://broker"), "broker:8883");
  assert.equal(read("mqtt", "broker", false), "broker:1883");
  assert.equal(read("modbus_tcp", "[fe80::1]:1502"), "[fe80::1]:1502");
  assert.match(read("opcua", "http://plc"), /not an address of this kind/);
  assert.match(read("opcua", "plc one"), /name or number/);
  assert.match(read("opcua", "plc:99999"), /not a port/);
  assert.match(read("opcua", "  "), /Type the device/);
});

test("reading in the clear is chosen, and choosing it is accepting it", () => {
  assert.equal(settingsOf(opcua()).allow_unencrypted, undefined);
  const plain = settingsOf(opcua({ encrypted: false }));
  assert.deepEqual([plain.security_policy, plain.security_mode, plain.allow_unencrypted], ["None", "None", true]);
  const broker = settingsOf({ ...blank("mqtt"), address: "mqtts://b", encrypted: false });
  assert.deepEqual([broker.broker, broker.allow_unencrypted], ["mqtt://b:1883", true]);
});

test("a sign-in needs both halves, and a stored password need not be typed again", () => {
  assert.deepEqual(Object.keys(whereProblems(opcua({ signsIn: true }))), ["username", "password"]);
  const d = opcua({ signsIn: true, username: "reader" });
  assert.deepEqual(whereProblems(d, true), {});
  assert.equal(passwordOf(d, true), undefined);
  assert.equal(passwordOf({ ...d, password: "x" }, true), "x");
  assert.equal(passwordOf(opcua(), true), "", "no longer signing in takes the password away");
  assert.equal(passwordOf(opcua(), false), undefined);
});

test("a broker is tried before its topics are chosen, and none is made up for it", () => {
  assert.equal("topic_filter" in settingsOf({ ...blank("mqtt"), address: "b", topics: " " }), false);
  assert.equal(settingsOf({ ...blank("mqtt"), address: "b", topics: " plant/# " }).topic_filter, "plant/#");
});

test("a default is left to the runtime, and a wrong number is said", () => {
  const d = { ...blank("modbus_tcp"), address: "m", advanced: { unit_id: "7", timeout_ms: " " } };
  assert.deepEqual(settingsOf(d), { host: "m", port: 502, unit_id: 7 });
  assert.match(whereProblems({ ...d, advanced: { unit_id: "300" } }).unit_id, /0 to 255/);
  assert.match(whereProblems({ ...d, advanced: { unit_id: "1.5" } }).unit_id, /whole number/);
});

test("what was saved is what is shown to change", () => {
  const drafts: Draft[] = [
    opcua({ name: "Press", address: "plc:4841/x", signsIn: true, username: "reader", advanced: { queue_size: "5" }, signals: [{ address: "a", name: "A" }] }),
    { ...blank("modbus_tcp"), name: "Oven", address: "10.0.0.5:1502", advanced: { unit_id: "3" } },
    { ...blank("mqtt"), name: "S", address: "b", encrypted: false, topics: "plant/#", payload: "json_pointer", pointer: "/v", type: "Boolean" },
  ];
  for (const d of drafts) {
    const again = draftOf(stored(d));
    assert.deepEqual(settingsOf(again), settingsOf(d));
    assert.deepEqual([again.name, again.signals, again.encrypted], [d.name, d.signals, d.protocol === "modbus_tcp" ? again.encrypted : d.encrypted]);
  }
  assert.equal(addressOf(stored(drafts[1])), "10.0.0.5:1502");
});

test("an answer is about the settings that were tried, and no others", () => {
  const d = opcua({ signsIn: true, username: "reader", password: "a" });
  assert.equal(whereKey({ ...d, name: "Press", signals: [{ address: "a", name: "A" }] }), whereKey(d));
  const others: Partial<Draft>[] = [
    { address: "10.0.0.9" }, { encrypted: !d.encrypted }, { signsIn: false }, { username: "x" }, { password: "b" },
    { advanced: { queue_size: "5" } }, { protocol: "mqtt" },
  ];
  for (const over of others) assert.notEqual(whereKey({ ...d, ...over }), whereKey(d), JSON.stringify(over));
});

test("every advanced setting says what happens if nobody touches it", () => {
  for (const s of Object.values(ADVANCED).flat()) assert.ok(s.fallback.length > 0 && s.label.length > 0, s.key);
});

test("something has to be chosen, and what is chosen has a name", () => {
  assert.ok(signalProblems(opcua()).signals);
  assert.deepEqual(signalProblems(opcua({ signals: [{ address: "a", name: "A" }] })), {});
  assert.ok(signalProblems(opcua({ signals: [{ address: "a", name: " " }] }))["name.0"]);
  const mqtt = { ...blank("mqtt"), topics: "plant/#" };
  assert.deepEqual(signalProblems(mqtt), {}, "a broker is listened to, whether or not topics are named");
  assert.ok(signalProblems({ ...mqtt, topics: " " }).topics);
  assert.ok(signalProblems({ ...mqtt, payload: "json_pointer" }).pointer);
});

test("a device is asked what it has when somebody is choosing, not when it is opened", () => {
  const chosen = opcua({ signals: [{ address: "a", name: "A" }] });
  assert.equal(browsesAtOnce(opcua(), false), true, "a new one");
  assert.equal(browsesAtOnce(chosen, false), true, "a new one somebody came back to");
  assert.equal(browsesAtOnce(opcua(), true), true, "a stored one with nothing chosen yet");
  assert.equal(browsesAtOnce(chosen, true), false, "a stored one that is being read");
});

test("a register is read as the manual prints it", () => {
  assert.deepEqual(readRegister("40101", "coil"), { area: "holding_register", address: 100 });
  assert.deepEqual(readRegister("30001", "coil"), { area: "input_register", address: 0 });
  assert.deepEqual(readRegister("400101", "coil"), { area: "holding_register", address: 100 });
  assert.deepEqual(readRegister("00017", "holding_register"), { area: "coil", address: 16 });
  assert.deepEqual(readRegister("100", "input_register"), { area: "input_register", address: 100 });
  assert.deepEqual(readRegister("20000", "holding_register"), { area: "holding_register", address: 20000 });
  assert.ok("problem" in readRegister("x", "coil"));
  assert.ok("problem" in readRegister("70000", "coil"));
});

test("one message says how to read the rest", () => {
  assert.deepEqual(guessPayload("21.5"), { payload: "json_value", pointer: "", type: "Double" });
  assert.deepEqual(guessPayload("true"), { payload: "json_value", pointer: "", type: "Boolean" });
  assert.deepEqual(guessPayload('{"ts":"x","n":3,"value":21.5}'), { payload: "json_pointer", pointer: "value", type: "Double" });
  assert.deepEqual(guessPayload('{"ts":"x","temp":3}'), { payload: "json_pointer", pointer: "temp", type: "Double" });
  assert.deepEqual(guessPayload("RUNNING"), { payload: "raw_string", pointer: "", type: "String" });
  assert.deepEqual(guessPayload("[1,2]").payload, "raw_string");
  assert.deepEqual(guessPayload(undefined).payload, "raw_string");
  assert.equal(pointerOf("temp.value"), "/temp/value");
  assert.equal(pointerOf("/a~1b"), "/a~1b");
});

test("the top of the page says the worst thing true of the devices", () => {
  const at = (state: string, enabled = true) => stored(opcua(), { enabled, status: { state, detail: null, since: null } });
  assert.equal(summary([]), null);
  assert.equal(summary([at("off", false)]), null);
  assert.deepEqual(summary([at("connected")]), { tone: "ok", word: "1 device connected" });
  assert.deepEqual(summary([at("connected"), at("pending")]), { tone: "warn", word: "1 of 2 devices connected" });
  assert.deepEqual(summary([at("connected"), at("not_connected"), at("off", false)]), { tone: "bad", word: "1 of 2 devices not connected" });
  assert.deepEqual(summary([at("refused")]), { tone: "bad", word: "1 device not connected" });
  assert.equal(statusWord("something new")[1], "something new");
});

test("a name is offered for a device nobody has named", () => {
  assert.equal(suggestName(opcua()), "OPC UA 192.168.0.10");
  assert.equal(suggestName(opcua({ address: "" })), "OPC UA");
});

test("what went wrong is said in words somebody can act on", () => {
  const said = (raw: string) => plainly(raw);
  assert.match(said("no answer within 8s (source test: get endpoints: opcua: could not resolve address nobody:4840)"), /no device by that name/i);
  assert.match(said("dial tcp: lookup nobody on 127.0.0.11:53: no such host"), /no device by that name/i);
  assert.match(said("dial tcp 10.0.0.5:502: connect: connection refused"), /nothing answers on that port/i);
  assert.match(said("source test: no endpoint offers Basic256Sha256 with SignAndEncrypt"), /does not offer encryption.*Not encrypted/i);
  assert.match(said("source test: no endpoint offers None with None"), /only accepts encrypted.*Encrypted/i);
  assert.match(said("opcua: The user identity token is not valid. StatusBadIdentityTokenRejected (0x80210000)"), /username or password/i);
  assert.match(said("StatusBadUserAccessDenied"), /username or password/i);
  assert.match(said("network Error : not Authorized"), /username or password/i);
  assert.match(said("dial tcp 10.0.0.5:4840: i/o timeout"), /did not answer in time/i);
  assert.match(said(`the broker refused to send "plant/#": failed to subscribe to topic: not authorized`), /does not let this user read/i);
  assert.match(said("no answer within 8s (context deadline exceeded)"), /did not answer in time/i);
});

test("a reason nobody has put into words is shown as it came", () => {
  assert.equal(plainly("the drive is on fire"), "the drive is on fire");
});

test("what a line would lose is said in the signals' names", () => {
  const c = stored(opcua({ name: "Press 1", signals: [{ address: "ns=2;s=A/b", name: "Oil" }, { address: "ns=2;s=C", name: "Speed" }] }));
  assert.deepEqual(
    losses(
      [
        { root: "p/l1", raw_topic: "raw/edge/press/ns=2;s=A%2Fb" },
        { root: "p/l1", raw_topic: "raw/edge/press/ns=2;s=C" },
        { root: "p/l2", raw_topic: "raw/edge/press/ns=2;s=C" },
        { root: "p/l2", raw_topic: "raw/edge/press/ns=2;s=C" },
      ],
      c,
    ),
    [{ root: "p/l1", signals: ["Oil", "Speed"] }, { root: "p/l2", signals: ["Speed"] }],
  );
  // A device that goes away altogether is one loss, not one per tag.
  assert.deepEqual(losses([{ root: "p/l1" }, { root: "p/l1" }], c), [{ root: "p/l1", signals: ["everything it takes from Press 1"] }]);
});

test("an IPv6 device can be opened again as it was saved", () => {
  const d = { ...blank("modbus_tcp"), address: "[fe80::1]:1502" };
  assert.equal(settingsOf(d).host, "fe80::1");
  assert.equal(addressOf(stored(d)), "[fe80::1]:1502");
  assert.deepEqual(settingsOf(draftOf(stored(d))), settingsOf(d));
});

test("saving keeps what the form does not show", () => {
  const had = { ...settingsOf(opcua()), security_policy: "Aes256Sha256RsaPss", security_mode: "Sign", something_new: 1 };
  const d = draftOf(stored(opcua(), { settings: had }));
  assert.deepEqual(settingsOf(d, had), had);
  // Choosing the other one is a choice, and wins.
  assert.equal(settingsOf({ ...d, encrypted: false }, had).security_mode, "None");
  // And what the form does show, and somebody emptied, is gone.
  const slow = { ...had, queue_size: 5 };
  assert.equal("queue_size" in settingsOf({ ...draftOf(stored(opcua(), { settings: slow })), advanced: {} }, slow), false);
  // Going back to encrypted from nothing is the usual kind.
  const open = settingsOf(opcua({ encrypted: false }));
  assert.equal(settingsOf(opcua(), open).security_mode, "SignAndEncrypt");
  assert.equal("allow_unencrypted" in settingsOf(opcua(), open), false);
});

test("the edges a form gets wrong first", () => {
  const modbus = (over: Partial<Draft>) => ({ ...blank("modbus_tcp"), address: "10.0.0.5", ...over });
  assert.ok(whereProblems(modbus({ advanced: { poll_interval_ms: "9" } })).poll_interval_ms);
  assert.deepEqual(whereProblems(modbus({ advanced: { poll_interval_ms: "10" } })), {});
  assert.ok(whereProblems(modbus({ address: "10.0.0.5:0" })).address);
  assert.equal(pointerOf("a~b"), "/a~0b");
  // Text has no type to declare, and the API refuses one that is.
  assert.equal("type" in settingsOf({ ...blank("mqtt"), address: "b", topics: "t", payload: "raw_string" }), false);
});
