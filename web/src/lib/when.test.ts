import { test } from "node:test";
import assert from "node:assert/strict";
import { when } from "./when.ts";

test("a time is shown to the second, without the microseconds and offset it is stored with", () => {
  const shown = when("2026-12-23T12:33:41.874623+00:00");
  assert.equal(shown, new Date("2026-12-23T12:33:41Z").toLocaleString());
  assert.ok(!shown.includes("874623"));
});

test("something that never happened has no time, and one that cannot be read is shown as it came", () => {
  assert.equal(when(null), "never");
  assert.equal(when("yesterday-ish"), "yesterday-ish");
});
