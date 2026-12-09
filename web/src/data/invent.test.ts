import { test } from "node:test";
import assert from "node:assert/strict";
import type { Reading } from "../types/api";
import { INVENTED_SAMPLES, invent } from "./invent.ts";

const reading = (value: Reading["value"]): Reading => ({
  path: "demo/lab/assembly/line1/rack/state/fill_state",
  value,
  unit: null,
  quality: "good",
  ts: new Date().toISOString(),
  age_s: 0.4,
  source: "raw/gw_lab_1/rig_plc/ns=2;s=Rack.StatusWord",
  model: "rig-2026-12-02",
  seq: 43,
});

const HOUR = 3600;
const topic = "demo/lab/assembly/line1/rack/state/fill_state";

test("the same tag invents the same window twice", () => {
  // A screenshot or a demo that redraws itself differently on every poll is
  // not a demo of anything.
  const a = invent(topic, reading(500), HOUR).map((p) => p.value);
  const b = invent(topic, reading(500), HOUR).map((p) => p.value);
  assert.deepEqual(a, b);
});

test("two tags do not invent the same window", () => {
  const a = invent(topic, reading(500), HOUR).map((p) => p.value);
  const b = invent(topic + "_2", reading(500), HOUR).map((p) => p.value);
  assert.notDeepEqual(a, b);
});

test("the last invented point is the value the table is showing", () => {
  // The chart sits under the row it was opened from. If its head disagreed
  // with that row, one of the two would be lying and the reader cannot tell
  // which.
  const points = invent(topic, reading(4957.5), HOUR);
  assert.equal(points[points.length - 1].value, 4957.5);
  // Several tags, because one tag's walk can end on the current state by
  // chance and a test that passes by chance is not a test.
  for (const t of ["a", "b", "c", "d", "e", "f", "g", "h"].map((n) => `${topic}_${n}`)) {
    const states = invent(t, reading("filling"), HOUR, ["filling", "full", "draining"]);
    assert.equal(states[states.length - 1].value, "filling", `${t} ended elsewhere`);
  }
});

test("an invented window is numbers when the tag is numbers", () => {
  const points = invent(topic, reading(500.25), HOUR);
  assert.ok(points.every((p) => typeof p.value === "number"));
});

test("a counter does not sprout decimals", () => {
  const points = invent(topic, reading(365), HOUR);
  assert.ok(
    points.every((p) => Number.isInteger(p.value as number)),
    "an integer tag was invented with fractional history",
  );
});

test("a numeric window stays near the value it is walking around", () => {
  const points = invent(topic, reading(5000), HOUR).map((p) => p.value as number);
  const far = points.filter((v) => Math.abs(v - 5000) > 5000 * 0.5);
  assert.equal(far.length, 0, `invented ${far.length} values more than 50% off`);
});

test("only the states the model declares appear in the band", () => {
  const declared = ["filling", "full", "draining"];
  const points = invent(topic, reading("filling"), HOUR, declared);
  const seen = new Set(points.map((p) => String(p.value)));
  for (const s of seen) assert.ok(declared.includes(s), `invented the state ${s}`);
});

test("with no declared states the band shows only what is showing now", () => {
  // The alternative is putting a word on the screen that no model knows.
  const points = invent(topic, reading("filling"), HOUR);
  assert.deepEqual([...new Set(points.map((p) => p.value))], ["filling"]);
});

test("a declared set is actually used, not just permitted", () => {
  const points = invent(topic, reading("filling"), HOUR, ["filling", "full", "draining"]);
  assert.ok(
    new Set(points.map((p) => p.value)).size > 1,
    "a band that never changes state shows nothing a band is for",
  );
});

test("a boolean tag changes between true and false", () => {
  const points = invent(topic, reading(true), HOUR);
  const seen = new Set(points.map((p) => p.value));
  assert.deepEqual([...seen].sort(), [false, true]);
});

test("the window runs forwards and covers the time asked for", () => {
  const points = invent(topic, reading(1), HOUR);
  assert.equal(points.length, INVENTED_SAMPLES + 1);
  const t = points.map((p) => new Date(p.ts).getTime());
  for (let i = 1; i < t.length; i++) assert.ok(t[i] > t[i - 1], `sample ${i} went backwards`);
  const span = (t[t.length - 1] - t[0]) / 1000;
  assert.ok(Math.abs(span - HOUR) < HOUR * 0.05, `window spans ${span}s, asked for ${HOUR}s`);
});

test("a shorter window is a shorter window", () => {
  const five = invent(topic, reading(1), 300);
  const span = (new Date(five[five.length - 1].ts).getTime() - new Date(five[0].ts).getTime()) / 1000;
  assert.ok(Math.abs(span - 300) < 20, `five-minute window spans ${span}s`);
});

test("invented samples are not passed off as vouched-for stored rows", () => {
  const points = invent(topic, reading(1), HOUR);
  assert.ok(points.every((p) => p.seq === null), "an invented sample carried a sequence number");
});
