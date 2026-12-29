import { test } from "node:test";
import assert from "node:assert/strict";
import { initials } from "./initials.ts";

test("two letters at most, whatever the name looks like", () => {
  assert.equal(initials("Ada Lovelace"), "AL");
  assert.equal(initials("  ada   king  lovelace "), "AL");
  assert.equal(initials("First"), "F");
  assert.equal(initials("élodie"), "É");
  assert.equal(initials("𝒜da"), "𝒜");
  assert.equal(initials("  "), "?");
});
