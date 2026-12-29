import { test } from "node:test";
import assert from "node:assert/strict";
import type { Point } from "../data/useHistory";
import type { Quality, Reading } from "../types/api";
import {
  BAND_H,
  GLYPH,
  H,
  PAD,
  STATE_SLOTS,
  W,
  fitsLabel,
  isNumeric,
  label,
  legend,
  runs,
  slotsFor,
  ticks,
  timeScale,
  unitsOf,
  valueScale,
} from "./trend-shape.ts";

const at = (secondsAgo: number) => new Date(1_700_000_000_000 - secondsAgo * 1000).toISOString();

function series(values: Reading["value"][], quality: Quality[] = []): Point[] {
  return values.map((value, i) => ({
    ts: at(values.length - i),
    value,
    quality: quality[i] ?? "good",
    seq: null,
    unit: null,
  }));
}

test("a run holds one state until it changes", () => {
  const segments = runs(series(["idle", "idle", "idle", "running", "running", "idle"]));
  assert.deepEqual(
    segments.map((s) => s.state),
    ["idle", "running", "idle"],
  );
});

test("a segment starts where the one before it ended, so the band has no holes", () => {
  const segments = runs(series(["idle", "running", "idle"]));
  assert.equal(segments[1].from, segments[0].to);
  assert.equal(segments[2].from, segments[1].to);
});

test("the same state at a different quality is a different run", () => {
  // `running` the historian could not vouch for is not the same fact as
  // `running`, and the band must not smear the two into one segment.
  const segments = runs(series(["running", "running", "running"], ["good", "bad", "good"]));
  assert.equal(segments.length, 3);
  assert.deepEqual(
    segments.map((s) => s.quality),
    ["good", "bad", "good"],
  );
});

test("an empty window draws no segments", () => {
  assert.deepEqual(runs([]), []);
});

test("slots are handed out in the order the states first appear", () => {
  const slots = slotsFor(series(["b", "a", "b", "c"]));
  assert.deepEqual([...slots.entries()], [
    ["b", 0],
    ["a", 1],
    ["c", 2],
  ]);
});

test("a sixth state reuses the first slot rather than falling off the palette", () => {
  const slots = slotsFor(series(["s0", "s1", "s2", "s3", "s4", "s5"]));
  assert.equal(slots.get("s5"), slots.get("s0"));
  assert.equal(new Set(slots.values()).size, STATE_SLOTS);
});

test("booleans and nulls are named, never printed raw", () => {
  assert.equal(label(true), "true");
  assert.equal(label(false), "false");
  assert.equal(label(null), "no value");
  assert.equal(label(4957.5), "4957.5");
});

test("a series of states is not drawn as a line", () => {
  assert.equal(isNumeric(series(["idle", "running"])), false);
  assert.equal(isNumeric(series([true, false])), false);
  assert.equal(isNumeric(series([1, 2])), true);
});

test("one number among the states is still drawn as a line", () => {
  // A tag whose transform was changed mid-window: the numbers are real and
  // must not be hidden because a string arrived first.
  assert.equal(isNumeric(series(["idle", 12])), true);
});

test("ticks land on round numbers across the range", () => {
  assert.deepEqual(ticks(4600, 5200), [4600, 4800, 5000, 5200]);
  assert.deepEqual(ticks(0, 1), [0, 0.25, 0.5, 0.75, 1]);
});

test("a range of nothing yields one tick, not an endless loop", () => {
  assert.deepEqual(ticks(7, 7), [7]);
  assert.deepEqual(ticks(7, 3), [7]);
});

test("a flat series is given a scale to sit in the middle of", () => {
  // With no padding the line is drawn on the axis, which reads as zero rather
  // than as a value that has not moved.
  const { lo, hi } = valueScale([400, 400, 400]);
  assert.ok(lo < 400 && hi > 400, `expected 400 inside (${lo}, ${hi})`);
});

test("a moving series keeps its extremes off the edges", () => {
  const { lo, hi } = valueScale([10, 20]);
  assert.ok(lo < 10 && hi > 20);
});

test("a series of nothing but NaN still has a scale", () => {
  const { lo, hi } = valueScale([NaN, NaN]);
  assert.ok(hi > lo);
});

test("the window is drawn edge to edge", () => {
  const points = series([1, 2, 3]);
  const x = timeScale(points);
  assert.equal(Math.round(x(points[0].ts)), PAD.left);
  assert.equal(Math.round(x(points[2].ts)), W - PAD.right);
});

test("a window of one point does not divide by zero", () => {
  const points = series([1]);
  assert.ok(Number.isFinite(timeScale(points)(points[0].ts)));
});

test("a segment too narrow for its name is left unlabelled", () => {
  // The bug this pins printed "fillin" inside a 60px segment.
  assert.equal(fitsLabel(60, "filling"), false);
  assert.equal(fitsLabel("filling".length * GLYPH + 16, "filling"), true);
  assert.equal(fitsLabel(60, "on"), true);
});

test("legend entries are spaced by how long each name is", () => {
  const entries = legend(new Map([["transport_stopped", 0], ["on", 1]]));
  assert.equal(entries[0].at, PAD.left);
  assert.ok(
    entries[1].at > entries[0].at + "transport_stopped".length * GLYPH,
    "the second swatch sits on top of the first name",
  );
});

test("the band is drawn on a shorter canvas than the trace", () => {
  // Otherwise a third of the panel is empty below a band that needs no value
  // axis.
  assert.ok(BAND_H < H, `band ${BAND_H} should be shorter than trace ${H}`);
});

test("a change of unit is noticed, and a missing unit is not one", () => {
  const points = series([20, 21, 70, 71]);
  assert.deepEqual(unitsOf(points), []);
  points[1].unit = "°C";
  assert.deepEqual(unitsOf(points), ["°C"]);
  points[2].unit = "°F";
  points[3].unit = "°F";
  assert.deepEqual(unitsOf(points), ["°C", "°F"]);
});
