import { test } from "node:test";
import assert from "node:assert/strict";
import { isTaken, nextStep, findingsIn,
  problemsIn,
  verdictAfterRefusal,
  verdictOf,
  verdictOfWrite, } from "./verdict.ts";

// The bodies here are the control API's, spelled as `write.rs` spells them:
// `finding_json` for each finding, `refusals`/`warnings` for the two lists.
const collision = {
  kind: "topic_collision",
  path: "demo/line1/press1/state/temp",
  revision: "line1-r1",
  root: "demo/line1",
  refuses: true,
  message: "demo/line1/press1/state/temp is already published by revision line1-r1 of demo/line1",
};

const unreachable = {
  kind: "tag_not_collected",
  attr: 2,
  gateway: "gw1",
  source: "plc1",
  raw_topic: "raw/gw1/plc1/ns=2;s=Missing",
  refuses: false,
  message: "gw1/plc1 does not collect this tag, so raw/gw1/plc1/ns=2;s=Missing is never published",
};

test("a validate that found nothing says the document is loadable", () => {
  const v = verdictOf({
    valid: true,
    revision: "r1",
    root: "demo",
    problems: [],
    warnings: [],
    refusals: [],
  });
  assert.equal(v.valid, true);
  assert.deepEqual(v.problems, []);
  assert.deepEqual(v.warnings, []);
  assert.deepEqual(v.refusals, []);
});

test("a validate that refused carries its problems", () => {
  const v = verdictOf({
    valid: false,
    revision: "r1",
    problems: ["attribute 0: path demo/x is not under the root demo/line1"],
  });
  assert.equal(v.valid, false);
  assert.deepEqual(v.problems, ["attribute 0: path demo/x is not under the root demo/line1"]);
});

test("the two lists are kept apart", () => {
  const v = verdictOf({ valid: true, warnings: [unreachable], refusals: [collision] });
  assert.deepEqual(
    v.warnings.map((w) => w.kind),
    ["tag_not_collected"],
  );
  assert.deepEqual(
    v.refusals.map((w) => w.kind),
    ["topic_collision"],
  );
  // The distinction is the whole screen: one of these stops an activation
  // and the other does not, and a verdict that merged them would have the
  // console refusing to activate over a tag nobody collects yet.
  assert.notDeepEqual(v.warnings, v.refusals);
});

test("a finding with no sentence is dropped rather than shown as a kind", () => {
  assert.deepEqual(findingsIn({ warnings: [{ kind: "odd" }, unreachable] }, "warnings"), [
    { kind: "tag_not_collected", message: unreachable.message },
  ]);
});

test("a finding with no kind is still shown", () => {
  assert.deepEqual(findingsIn({ refusals: [{ message: "no" }] }, "refusals"), [
    { kind: "warning", message: "no" },
  ]);
});

test("a reply that is not the shape expected reads as empty, not as a crash", () => {
  for (const body of [null, undefined, 7, "no", [], {}, { warnings: "lots" }, { problems: 3 }]) {
    assert.deepEqual(findingsIn(body, "warnings"), []);
    assert.deepEqual(findingsIn(body, "refusals"), []);
    assert.deepEqual(problemsIn(body), []);
  }
});

test("problems that are not sentences are left out", () => {
  assert.deepEqual(problemsIn({ problems: ["one", 2, null, "two"] }), ["one", "two"]);
});

test("a write that happened is valid by the fact that it happened", () => {
  // The 201 carries no `valid` field. Reading one would make every saved
  // draft look invalid.
  const v = verdictOfWrite({
    revision: "r1",
    root: "demo",
    state: "draft",
    warnings: [unreachable],
    refusals: [],
  });
  assert.equal(v.valid, true);
  assert.equal(v.warnings.length, 1);
});

test("a write reports the refusals an activation would hit", () => {
  // This is what lets the screen disable Activate without asking twice.
  const v = verdictOfWrite({ revision: "r1", state: "draft", warnings: [], refusals: [collision] });
  assert.equal(v.refusals.length, 1);
  assert.match(v.refusals[0].message, /already published by revision line1-r1/);
});

test("a refused activation reads its collisions from refusals, not from warnings", () => {
  // The bug this test exists for: the 409 body puts the collisions under
  // `refusals`, and reading `warnings` showed an empty list on the one reply
  // that had something to say.
  const body = {
    error:
      "activating this revision would publish to a topic another line's active model already publishes",
    revision: "r2",
    refusals: [collision],
    warnings: [],
  };
  const v = verdictAfterRefusal({ valid: true, problems: [], warnings: [], refusals: [] }, body);
  assert.equal(v?.refusals.length, 1);
  assert.equal(v?.refusals[0].kind, "topic_collision");
});

test("a refusal does not make the document invalid", () => {
  const before = {
    valid: true,
    problems: [],
    warnings: [unreachable].map((w) => ({ kind: w.kind, message: w.message })),
    refusals: [],
  };
  const v = verdictAfterRefusal(before, { refusals: [collision], warnings: [] });
  assert.equal(v?.valid, true);
  assert.deepEqual(v?.problems, []);
  // The reachability warnings the check found are still true.
  assert.equal(v?.warnings.length, 1);
});

test("a 409 that says nothing leaves the previous verdict alone", () => {
  const before = { valid: true, problems: [], warnings: [], refusals: [] };
  assert.equal(verdictAfterRefusal(before, { error: "no" }), before);
  assert.equal(verdictAfterRefusal(null, { error: "no" }), null);
});

test("warnings that come with the refusal replace the stale ones", () => {
  const before = {
    valid: true,
    problems: [],
    warnings: [{ kind: "old", message: "stale" }],
    refusals: [],
  };
  const v = verdictAfterRefusal(before, { refusals: [collision], warnings: [unreachable] });
  assert.deepEqual(
    v?.warnings.map((w) => w.kind),
    ["tag_not_collected"],
  );
});

test("a line starts by itself only when there is nothing to say about it", () => {
  const finding = [{ kind: "k", message: "m" }];
  const v = (over: object) => ({ valid: true, problems: [], warnings: [], refusals: [], ...over });
  assert.equal(nextStep(v({}), false), "go");
  assert.equal(nextStep(v({ warnings: finding }), false), "ask");
  assert.equal(nextStep(v({ warnings: finding }), true), "go");
  // Somebody saying "anyway" is about warnings. It does not overrule a refusal.
  assert.equal(nextStep(v({ refusals: finding }), true), "stop");
  assert.equal(nextStep(v({ valid: false }), true), "stop");
});

test("only a name that is taken is tried again under another", () => {
  assert.equal(isTaken(409, { error: "", revision: "l1-2", state: "retired" }), true);
  assert.equal(isTaken(409, { error: "", refusals: [], revision: "l1-2" }), false);
  assert.equal(isTaken(422, { revision: "l1-2", state: "draft" }), false);
  assert.equal(isTaken(409, null), false);
});
