import { test } from "node:test";
import assert from "node:assert/strict";
import { asked, kept, readStorage, size, wouldDelete } from "./storage.ts";
import { when } from "../lib/when.ts";

test("a reply without the limit is not read as keeping readings for good", () => {
  const good = { keep_days: null, oldest: null, bytes: 0 };
  assert.deepEqual(readStorage(good), good);
  const limited = { keep_days: 90, oldest: "2026-11-19T00:00:00Z", bytes: 5 };
  assert.deepEqual(readStorage(limited), limited);
  for (const bad of [null, "x", {}, { oldest: null, bytes: 0 }, { ...good, bytes: "1" }, { ...good, oldest: 3 }]) {
    assert.equal(readStorage(bad), null, JSON.stringify(bad));
  }
});

test("the limit in words", () => {
  assert.equal(kept(90), "for 90 days");
  assert.equal(kept(null), "for good");
});

test("a size is short enough to read", () => {
  assert.equal(size(0), "0.0 kB");
  assert.equal(size(3_334_144), "3.3 MB");
  assert.equal(size(999_999), "1000 kB");
  assert.equal(size(48_200_000_000), "48 GB");
  assert.equal(size(7_000_000_000_000_000), "7000 TB");
});

test("an empty or odd number of days is not sent", () => {
  assert.deepEqual(asked(false, " 30 "), { keep_days: 30 });
  assert.deepEqual(asked(true, "30"), { keep_days: null });
  for (const bad of ["", " ", "1.5", "-7", "1e3", "week"]) {
    assert.ok("error" in asked(false, bad), bad);
  }
});

test("only a refusal over deleting is a question", () => {
  const to = "2026-11-29T00:00:00Z";
  assert.ok(wouldDelete(409, { deletes: { from: to, to } })?.includes(when(to)));
  assert.equal(wouldDelete(400, { error: "no", deletes: { to } }), null);
  assert.equal(wouldDelete(409, { error: "no" }), null);
  assert.equal(wouldDelete(409, null), null);
});
