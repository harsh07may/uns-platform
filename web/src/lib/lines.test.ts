import assert from "node:assert/strict";
import { test } from "node:test";
import { verdictOf, view, type Engine, type Line, type LinesReply } from "./lines.ts";

const engine = (revisions: string[] | null, why: string | null = null): Engine => ({
  revisions,
  why,
  unaccounted: revisions === null ? null : [],
});

const line = (over: Partial<Line>): Line => ({
  root: "demo/line1",
  active: null,
  running: null,
  in_step: null,
  revisions: [],
  ...over,
});

test("configured and running the same revision is the quiet case", () => {
  const row = verdictOf(
    line({ active: "r2", running: ["r2"], in_step: true }),
    engine(["r2"]),
  );
  assert.equal(row.verdict, "running");
  assert.equal(row.attention, false);
  assert.match(row.detail, /r2/);
});

/** Usually a line is here for a few seconds after it is activated. If it
 *  stays, the engine refused it, and its log is where that is said. */
test("a line running the revision it retired says so, and says why", () => {
  const row = verdictOf(
    line({ active: "r2", running: ["r1"], in_step: false }),
    engine(["r1"]),
  );
  assert.equal(row.verdict, "behind");
  assert.equal(row.attention, true);
  assert.match(row.detail, /r2 is active/);
  assert.match(row.detail, /still running r1/);
  assert.match(row.detail, /few seconds/, "a person has to know whether to wait");
  assert.match(row.detail, /log/, "and where to look if waiting does not help");
  assert.doesNotMatch(row.detail, /restart/);
});

test("active with nothing running is not the same as running the wrong one", () => {
  const row = verdictOf(line({ active: "r2", running: [], in_step: false }), engine([]));
  assert.equal(row.verdict, "not running");
  assert.equal(row.attention, true);
  assert.match(row.detail, /running nothing/);
});

/** A retired line both sides agree on is not a problem, and must not sit in
 *  the attention count where it would train somebody to ignore it. */
test("nothing active and nothing running is agreement", () => {
  const row = verdictOf(line({ active: null, running: [], in_step: true }), engine([]));
  assert.equal(row.verdict, "retired");
  assert.equal(row.attention, false);
});

test("a revision still running after its line was retired is flagged", () => {
  const row = verdictOf(line({ active: null, running: ["r1"], in_step: false }), engine(["r1"]));
  assert.equal(row.verdict, "unclaimed");
  assert.equal(row.attention, true);
  assert.match(row.detail, /no longer active/);
});

/** The engine refuses a topic collision at load, so this should be
 *  unreachable -- which is exactly why a reply that reports it must not be
 *  rendered as whichever revision happened to be first. */
test("two revisions of one line running at once is its own verdict", () => {
  const row = verdictOf(
    line({ active: "r2", running: ["r1", "r2"], in_step: false }),
    engine(["r1", "r2"]),
  );
  assert.equal(row.verdict, "conflict");
  assert.equal(row.attention, true);
  assert.match(row.detail, /r1 and r2/);
  assert.match(row.detail, /same topics/);
});

/** "We have not heard" is not "nothing is running", and it is not an alarm
 *  either: the lines may be perfectly in step. */
test("an engine that has not said is unknown rather than wrong", () => {
  const why = "the engine's last health said offline";
  const row = verdictOf(line({ active: "r2", running: null, in_step: null }), engine(null, why));
  assert.equal(row.verdict, "unknown");
  assert.equal(row.attention, false, "a silent engine must not light up every line");
  assert.equal(row.detail, why, "the API's own reason is what gets shown");
});

test("an unknown engine with no reason still says something", () => {
  const row = verdictOf(line({ active: "r2", running: null, in_step: null }), engine(null));
  assert.equal(row.verdict, "unknown");
  assert.match(row.detail, /has not said/);
});

test("the view counts what wants attention and says whether the engine answered", () => {
  const reply: LinesReply = {
    engine: { revisions: ["l1-r1", "gone"], why: null, unaccounted: ["gone"] },
    lines: [
      line({ root: "demo/l1", active: "l1-r2", running: ["l1-r1"], in_step: false }),
      line({ root: "demo/l2", active: "l2-r1", running: ["l2-r1"], in_step: true }),
      line({ root: "demo/l3", active: null, running: [], in_step: true }),
    ],
  };
  const v = view(reply);
  assert.deepEqual(
    v.rows.map((r) => r.verdict),
    ["behind", "running", "retired"],
  );
  assert.equal(v.attention, 1, "only the disagreeing line counts");
  assert.equal(v.reporting, true);
  assert.deepEqual(v.unaccounted, ["gone"]);
});

test("a silent engine reports as not reporting and names nothing unaccounted", () => {
  const v = view({
    engine: { revisions: null, why: "the engine has published no health", unaccounted: null },
    lines: [line({ root: "demo/l1", active: "r1" })],
  });
  assert.equal(v.reporting, false);
  assert.deepEqual(v.unaccounted, [], "a null list must not reach the screen as a null");
  assert.equal(v.attention, 0);
});

test("a line saved and never started is not one that was stopped", () => {
  const with_ = (...states: string[]) =>
    verdictOf(line({ active: null, running: [], revisions: states.map((state, i) => ({ revision: `l-${i}`, state, created_at: "", activated_at: null, created_by: null })) }), engine([])).verdict;
  assert.equal(with_("draft", "draft"), "not started");
  assert.equal(with_("retired", "draft"), "retired");
  assert.equal(with_(), "retired");
});
