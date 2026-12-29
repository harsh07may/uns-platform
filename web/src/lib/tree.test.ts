import { test } from "node:test";
import assert from "node:assert/strict";
import type { Reading } from "../types/api";
import { branchToShow, buildTree, foldersAbove, foldersOf } from "./tree.ts";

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

test("expanding everything opens the folders and not the tags", () => {
  const reading = (path: string): Reading => ({
    path, value: 1, unit: null, quality: "good", ts: "", age_s: 0, source: "", model: "", seq: null,
  });
  const tree = buildTree(["plant/a/oven/temp", "plant/a/door", "plant/b/speed"].map(reading));
  assert.deepEqual(foldersOf(tree), ["plant", "plant/a", "plant/a/oven", "plant/b"]);
  assert.deepEqual(foldersOf([]), []);
});

test("a tag is seen when each folder above it is open", () => {
  assert.deepEqual(foldersAbove("plant/a/oven/temp"), ["plant", "plant/a", "plant/a/oven"]);
  assert.deepEqual(foldersAbove("plant"), []);
  assert.deepEqual(foldersAbove(""), []);
});
