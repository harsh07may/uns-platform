import { test } from "node:test";
import assert from "node:assert/strict";
import { choiceFrom, themeFor } from "./theme.ts";

test("a chosen theme is used whatever the computer is set to", () => {
  assert.equal(themeFor("light", true), "light");
  assert.equal(themeFor("dark", false), "dark");
});

test("following the computer means following it", () => {
  assert.equal(themeFor("system", true), "dark");
  assert.equal(themeFor("system", false), "light");
});

test("nothing stored, or something this version does not know, follows the computer", () => {
  assert.equal(choiceFrom("dark"), "dark");
  assert.equal(choiceFrom("light"), "light");
  assert.equal(choiceFrom(null), "system");
  assert.equal(choiceFrom("solarized"), "system");
});
