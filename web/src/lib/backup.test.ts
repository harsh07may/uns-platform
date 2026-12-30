import assert from "node:assert/strict";
import { test } from "node:test";
import { backupOf, passphraseProblem, restoredOf } from "./backup.ts";

test("a passphrase is long enough and typed twice alike", () => {
  assert.notEqual(passphraseProblem("short", "short"), null);
  assert.notEqual(passphraseProblem("a long passphrase", "a long passphrasE"), null);
  assert.equal(passphraseProblem("a long passphrase", "a long passphrase"), null);
});

test("a file cut short is said to be that, and a reply that is none says nothing", () => {
  assert.ok("error" in backupOf('{"uns_backup":1,"data":"abc'));
  assert.ok("backup" in backupOf('{"uns_backup":1}'));
  assert.equal(restoredOf({ error: "no" }), null);
  assert.equal(restoredOf({ restored: { people: 1, devices: 2 } })?.words, "1 person, 2 devices, 0 destinations, 0 alarm rules");
});
