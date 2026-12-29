import { test } from "node:test";
import assert from "node:assert/strict";
import {
  MOST_TAGS, add, at, axisTimes, brought, chosen, linePaths, nameIn, numeric, opened, panelsOf, refreshEvery,
  remove, spanPieces, stateSlots, windowOf, type Average, type Chart, type Pick,
} from "./live.ts";
import type { Reading } from "../types/api";

const NOW = Date.parse("2026-03-01T12:00:00Z");
const ts = (s: number) => new Date(NOW + s * 1000).toISOString();
const average = (s: number, value: number | null, unit: string | null = "bar"): Average => ({
  ts: ts(s), unit, readings: value === null ? 0 : 1, min: value, max: value, average: value,
});
const chart = (over: Partial<Chart>): Chart => ({
  from: ts(0), to: ts(60), step_s: 1, averages: [], spans: [], truncated: false, ...over,
});

test("a tag keeps its colour when another one is taken away", () => {
  let picks: Pick[] = [];
  for (const path of ["a", "b", "c"]) picks = add(picks, path);
  assert.deepEqual(picks.map((p) => p.slot), [0, 1, 2]);
  picks = remove(picks, "b");
  assert.deepEqual(picks, [{ path: "a", slot: 0 }, { path: "c", slot: 2 }]);
  assert.deepEqual(add(picks, "d").at(-1), { path: "d", slot: 1 }, "the free colour");
});

test("no more tags than there are colours, and none twice", () => {
  let picks: Pick[] = [];
  for (let i = 0; i < MOST_TAGS + 3; i++) picks = add(picks, `tag${i}`);
  assert.equal(picks.length, MOST_TAGS);
  assert.equal(new Set(picks.map((p) => p.slot)).size, MOST_TAGS);
  assert.deepEqual(add(picks, "tag0"), picks);
});

test("tags share a chart only when they are measured in the same unit", () => {
  const picks = ["p1", "t1", "p2", "door", "n1", "n2"].map((path, slot) => ({ path, slot }));
  const panels = panelsOf(picks, new Map([
    ["p1", chart({ averages: [average(0, 1)] })],
    ["t1", chart({ averages: [average(0, 80, "°C")] })],
    ["p2", chart({ averages: [average(0, 2)] })],
    ["door", chart({ spans: [{ from: ts(0), to: ts(9), value: true, quality: "good" }] })],
    ["n1", chart({ averages: [average(0, 1, null)] })],
    ["n2", chart({ averages: [average(0, 5000, null)] })],
  ]));
  assert.deepEqual(
    panels.map((p) => [p.kind, p.unit, p.series.map((s) => s.pick.path)]),
    [
      ["line", "bar", ["p1", "p2"]],
      ["line", "°C", ["t1"]],
      ["state", null, ["door"]],
      ["line", null, ["n1"]],
      ["line", null, ["n2"]],
    ],
  );
});

test("a tag whose unit changed is drawn under the one it has now", () => {
  const panels = panelsOf([{ path: "t", slot: 0 }], new Map([
    ["t", chart({ averages: [average(0, 20, "°C"), average(1, 70, "°F"), average(2, null, null)] })],
  ]));
  assert.equal(panels[0].unit, "°F");
  assert.deepEqual(panels[0].series[0].points.map((p) => p.average), [70, null]);
  assert.equal(panels[0].series[0].otherUnits, true);
});

test("what was stored before units were is drawn with the rest", () => {
  const panels = panelsOf([{ path: "t", slot: 0 }], new Map([
    ["t", chart({ averages: [average(0, 20, null), average(1, 21, "°C"), average(2, 22, null)] })],
  ]));
  assert.equal(panels[0].unit, "°C");
  assert.equal(panels[0].series[0].points.length, 3);
  assert.equal(panels[0].series[0].otherUnits, false);
});

test("a tag that has not answered yet, or has nothing stored, is not a chart", () => {
  const picks = ["waiting", "empty", "bad"].map((path, slot) => ({ path, slot }));
  const bad = chart({ averages: [average(0, null)], spans: [{ from: ts(0), to: ts(1), value: null, quality: "bad" }] });
  assert.deepEqual(panelsOf(picks, new Map([["empty", chart({})], ["bad", bad]])), []);
});

test("a number that was bad for a while is still a number", () => {
  const c = chart({ averages: [average(0, 3)], spans: [{ from: ts(1), to: ts(2), value: null, quality: "bad" }] });
  assert.equal(numeric(c), true);
  assert.equal(numeric(chart({ spans: [{ from: ts(1), to: ts(2), value: "idle", quality: "good" }] })), false);
});

test("a line stops where there was no good reading and starts again after it", () => {
  const points = [average(0, 1), average(1, 2), average(2, null), average(3, 4), average(4, 5)];
  const paths = linePaths(points, (t) => (t - NOW) / 1000, (v) => v);
  assert.equal(paths.line, "M0.0,1.0L1.0,2.0M3.0,4.0L4.0,5.0");
});

test("the shade behind a line reaches from the lowest to the highest reading", () => {
  const spike = { ...average(1, 2), min: 0, max: 9 };
  const { shade } = linePaths([average(0, 1), spike, average(2, null), average(3, 1)], (t) => (t - NOW) / 1000, (v) => v);
  assert.equal(shade, "M0.0,1.0L1.0,9.0L1.0,0.0L0.0,1.0Z");
});

test("a state lasts until the next one, and the last as long as it was seen", () => {
  const good = "good" as const;
  const pieces = spanPieces([
    { from: ts(0), to: ts(4), value: false, quality: good },
    { from: ts(5), to: ts(5), value: true, quality: good },
    { from: ts(6), to: ts(9), value: false, quality: good },
  ]);
  assert.deepEqual(pieces.map((p) => [p.state, (p.from - NOW) / 1000, (p.to - NOW) / 1000]),
    [["false", 0, 5], ["true", 5, 6], ["false", 6, 9]]);
});

test("pointing at a moment reads the step or the state it is in", () => {
  const line = { points: [average(0, 1), average(10, 2)] };
  assert.equal(at(line, NOW + 4_000, 10)?.average, 1);
  assert.equal(at(line, NOW + 7_000, 10)?.average, 2, "the nearest one");
  assert.equal(at(line, NOW + 60_000, 10), null, "nothing was read there");
  assert.equal(at({ points: [average(0, 1), average(12, 2)] }, NOW + 5_000, 1)?.average, 1,
    "a tag that is read every 12 s has a value between two readings");
});

test("a live window ends now, and a chosen one is what was asked", () => {
  assert.deepEqual(windowOf({ kind: "last", seconds: 3600 }, NOW), { from: NOW - 3_600_000, to: NOW });
  assert.deepEqual(windowOf({ kind: "between", from: 5, to: 9 }, NOW), { from: 5, to: 9 });
});

test("a long window is asked for less often, and a chosen one once", () => {
  assert.equal(refreshEvery({ kind: "last", seconds: 300 }), 5_000);
  assert.equal(refreshEvery({ kind: "last", seconds: 3600 }), 5_000);
  assert.equal(refreshEvery({ kind: "last", seconds: 86_400 }), 60_000);
  assert.equal(refreshEvery({ kind: "between", from: 5, to: 9 }), null);
});

test("the time axis has a handful of round moments inside the window", () => {
  for (const seconds of [300, 900, 3600, 21_600, 86_400, 604_800, 2_592_000, 31_536_000]) {
    const times = axisTimes(NOW - seconds * 1000, NOW);
    assert.ok(times.length >= 4 && times.length <= 9, `${seconds}: ${times.length}`);
    assert.ok(times.every((t) => t >= NOW - seconds * 1000 && t <= NOW), `${seconds}`);
  }
  assert.ok(axisTimes(NOW - 300_000, NOW).every((t) => t % 60_000 === 0));
});

const tag = (path: string, value: Reading["value"]): Reading => ({
  path, value, unit: null, quality: "good", ts: "", age_s: 0, source: "", model: "", seq: null,
});

test("the page opens on the first line's numbers rather than on nothing", () => {
  const readings = [tag("p/l1/door", true), ...[1, 2, 3, 4, 5].map((n) => tag(`p/l1/n${n}`, n)), tag("p/l10/x", 1)];
  const view = opened(["p/l1", "p/l10"], readings);
  assert.equal(view.line, "p/l1");
  assert.deepEqual(view.picks.map((p) => p.path), ["p/l1/n1", "p/l1/n2", "p/l1/n3", "p/l1/n4"]);
  assert.deepEqual(opened(["p/l1"], [readings[0]]).picks.map((p) => p.path), ["p/l1/door"]);
  assert.deepEqual(opened([], []), { line: "", picks: [] });
});

test("a tag brought from the catalog joins its own line's and replaces another's", () => {
  const lines = ["p/l1", "p/l10"];
  const view = { line: "p/l1", picks: [{ path: "p/l1/a", slot: 0 }] };
  assert.deepEqual(brought(view, lines, "p/l1/b").picks.map((p) => p.path), ["p/l1/a", "p/l1/b"]);
  assert.deepEqual(brought(view, lines, "p/l10/x"), { line: "p/l10", picks: [{ path: "p/l10/x", slot: 0 }] });
  const full = { line: "p/l1", picks: Array.from({ length: MOST_TAGS }, (_, slot) => ({ path: `p/l1/${slot}`, slot })) };
  assert.deepEqual(brought(full, lines, "p/l1/new").picks, [{ path: "p/l1/new", slot: 0 }], "never silently dropped");
});

test("dates are asked for again until they make a window", () => {
  const now = new Date("2026-03-01T12:00").getTime();
  assert.deepEqual(chosen("2026-03-01T08:00", "2026-03-01T09:00", now), {
    kind: "between", from: new Date("2026-03-01T08:00").getTime(), to: new Date("2026-03-01T09:00").getTime(),
  });
  assert.equal(chosen("", "2026-03-01T09:00", now), "Choose both a start and an end.");
  assert.equal(chosen("2026-03-01T09:00", "2026-03-01T09:00", now), "The end has to be after the start.");
  assert.equal(chosen("2026-03-02T09:00", "2026-03-03T09:00", now), "That has not happened yet.");
});

test("a tag is named by where it is in its line", () => {
  assert.equal(nameIn("p/l1", "p/l1/oven/state/temp"), "oven/temp");
  assert.equal(nameIn("p/l1", "p/l1/speed"), "speed");
  assert.equal(nameIn("p/l1", "p/l10/speed"), "p/l10/speed");
});

test("a state keeps its colour while the window moves on", () => {
  const piece = (state: string) => ({ state, quality: "good" as const, from: 0, to: 1 });
  const before = stateSlots(["true", "false", "true"].map(piece));
  const after = stateSlots(["false", "true"].map(piece));
  assert.deepEqual([...before], [...after]);
});
