import { test } from "node:test";
import assert from "node:assert/strict";
import { progress } from "./onboarding.ts";

test("one thing is next at each point", () => {
  assert.deepEqual(progress(0, 0), { devices: "now", lines: "later", data: "later" });
  assert.deepEqual(progress(2, 0), { devices: "done", lines: "now", data: "later" });
  assert.deepEqual(progress(2, 1), { devices: "done", lines: "done", data: "now" });
});

test("lines stay within reach when their devices are gone", () => {
  assert.equal(progress(0, 3).lines, "done");
});

test("nothing is marked before the counts are known", () => {
  assert.deepEqual(progress(null, null), { devices: "later", lines: "later", data: "later" });
  assert.equal(progress(2, null).lines, "later");
  assert.equal(progress(null, 0).lines, "later");
});
