import { test } from "node:test";
import assert from "node:assert/strict";
import { TONE_ICON, historyTone, qualityTone, verdictTone } from "./tone.ts";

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

test("history is behind only when it has missed what it should have by now", () => {
  // The report this is judged by is written every ten seconds.
  assert.deepEqual(historyTone(0.4), { tone: "ok", word: "History up to date" });
  assert.deepEqual(historyTone(25), { tone: "ok", word: "History up to date" });
  assert.deepEqual(historyTone(26), { tone: "warn", word: "History 26s behind" });
  assert.deepEqual(historyTone(600), { tone: "warn", word: "History 10m behind" });
  assert.deepEqual(historyTone(-1), { tone: "warn", word: "No history yet" });
});
