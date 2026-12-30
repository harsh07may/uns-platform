import assert from "node:assert/strict";
import { test } from "node:test";
import { checkedOf, chosenAtFirst, fileOf, outcome, type Item } from "./bundle.ts";

const item = (id: string, status: Item["status"], todo: string[] = []): Item => ({
  id,
  part: "connection",
  name: id,
  status,
  fields: [],
  why: status === "refused" ? ["no"] : [],
  todo,
});

test("only what is new is ticked: nothing is replaced unasked", () => {
  const items = [item("a", "new"), item("b", "different"), item("c", "same"), item("d", "refused")];
  assert.deepEqual([...chosenAtFirst(items)], ["a"]);
});

test("a reply that is not a list of items is no list at all", () => {
  assert.equal(checkedOf({ error: "no" }), null);
  assert.equal(checkedOf(null), null);
  assert.equal(fileOf("not json").hasOwnProperty("error"), true);
  assert.equal(fileOf('{"items": []}').hasOwnProperty("error"), true);
});

test("after an import, what is left to do is of what was brought in", () => {
  const checked = {
    items: [item("a", "new", ["type a"]), item("b", "new", ["type b"]), item("d", "refused")],
    imported: ["a"],
  };
  const done = outcome(checked, new Set(["a", "d"]));
  assert.equal(done.brought, 1);
  assert.deepEqual(done.todo, ["type a"]);
  assert.deepEqual(done.failed.map((i) => i.id), ["d"]);
});
