import { test } from "node:test";
import assert from "node:assert/strict";
import type { Reading } from "../types/api";
import { causes, sourcesOf } from "./cause.ts";
import type { Connection } from "./connection.ts";

const reading = (source: string) => ({ source }) as Reading;
const connection = (key: string, state: string, enabled = true) =>
  ({ key, runtime: "edge", enabled, status: { state, detail: null, since: null } }) as Connection;

test("the device behind a tag is found, and one with a similar name is not", () => {
  const readings = [reading("raw/edge/press/a"), reading("raw/edge/press/b"), reading("raw/edge/press_2/a"), reading("raw/other/press/a")];
  const found = sourcesOf(readings, [connection("press_2", "connected"), connection("press", "connected"), connection("oven", "connected")]);
  assert.deepEqual(found.map((c) => [c.connection.key, c.tags]), [["press", 2], ["press_2", 1]]);
});

test("only a device that is not being read is a cause", () => {
  const readings = ["a", "b", "c", "d", "e"].map((k) => reading(`raw/edge/${k}/x`));
  const connections = [
    connection("a", "connected"), connection("b", "not_connected"), connection("c", "off", false),
    connection("d", "pending"), connection("e", "runtime_offline"),
  ];
  assert.deepEqual(causes(readings, connections).map((c) => c.connection.key), ["b", "c", "e"]);
});

test("a device with nothing chosen is why its tags stand still", () => {
  assert.equal(causes([reading("raw/edge/a/x")], [connection("a", "no_signals")]).length, 1);
});
