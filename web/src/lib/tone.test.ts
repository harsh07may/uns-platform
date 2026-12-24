import { test } from "node:test";
import assert from "node:assert/strict";
import { TONE_ICON, gatewayState, qualityTone, verdictTone } from "./tone.ts";

const gateway = (over: Record<string, unknown> = {}) =>
  ({
    gateway_id: "edge",
    health: { status: "online", sources: {} },
    sources: [{}, {}],
    config_mismatch: false,
    ...over,
  }) as unknown as Parameters<typeof gatewayState>[0];

test("no two tones share an icon, so a status is never told by colour alone", () => {
  const icons = Object.values(TONE_ICON);
  assert.equal(new Set(icons).size, icons.length);
});

test("a quality keeps its signal colour", () => {
  assert.deepEqual((["good", "stale", "bad", "off"] as const).map(qualityTone), ["ok", "warn", "bad", "neutral"]);
});

test("only a line or gateway doing what it was asked is shown as fine", () => {
  const all = [
    "running", "retired", "not running", "behind", "unclaimed", "conflict", "unknown",
    "rejected", "failed", "silent", "unconfigured", "offline",
  ] as const;
  assert.deepEqual(all.filter((v) => verdictTone(v) === "ok"), ["running"]);
  assert.deepEqual(all.filter((v) => verdictTone(v) === "bad"), ["conflict", "rejected", "failed"]);
  assert.deepEqual(all.filter((v) => verdictTone(v) === "neutral"), ["retired", "offline"]);
});

test("a gateway in step says how many sources it reads", () => {
  assert.deepEqual(gatewayState(gateway()), { tone: "ok", word: "2 sources" });
  assert.deepEqual(gatewayState(gateway({ sources: [{}] })), { tone: "ok", word: "1 source" });
});

test("a gateway says the worst thing true of it, in words", () => {
  const down = { status: "online", sources: { a: { connected: false }, b: { connected: true }, c: { connected: true } } };
  const sources = [{}, {}, {}];
  assert.deepEqual(gatewayState(gateway({ health: null })), { tone: "bad", word: "offline" });
  assert.deepEqual(gatewayState(gateway({ health: { status: "offline", sources: {} }, config_mismatch: true })), {
    tone: "bad",
    word: "offline",
  });
  assert.deepEqual(gatewayState(gateway({ sources, health: down })), { tone: "warn", word: "1 of 3 sources down" });
  assert.deepEqual(gatewayState(gateway({ config_mismatch: true })), {
    tone: "warn",
    word: "configuration not adopted",
  });
  assert.deepEqual(gatewayState(gateway({ sources, health: down, config_mismatch: true })), {
    tone: "warn",
    word: "configuration not adopted, 1 of 3 sources down",
  });
});
