import { test } from "node:test";
import assert from "node:assert/strict";
import { branchToShow } from "./tree.ts";

// The first snapshot the console holds is the bundled example, before the API
// has answered. A new install showed the example's line as its own.
test("until a person picks a branch, the one shown follows the plant's own models", () => {
  const example = [{ root: "demo/lab/assembly/line1" }];
  assert.equal(branchToShow(null, example), "demo/lab/assembly/line1");
  assert.equal(branchToShow(null, [{ root: "pune/press/line2" }]), "pune/press/line2");
  assert.equal(branchToShow(null, []), "");
});

test("a branch a person picked stays picked", () => {
  assert.equal(branchToShow("pune/press", [{ root: "pune/press/line2" }]), "pune/press");
  assert.equal(branchToShow("pune/press", []), "pune/press");
});
