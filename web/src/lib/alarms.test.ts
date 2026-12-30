import assert from "node:assert/strict";
import { test } from "node:test";
import {
  attention, blankRule, inOrder, kindsFor, lasted, nothing, readCodes, readMinutes, ruleBody, ruleDraft, ruleProblems, sentence,
  tagName, whoSaw, wouldBe, writeCodes, type Alarm, type CodeTable, type Rule,
} from "./alarms.ts";

const alarm = (over: Partial<Alarm>): Alarm => ({
  id: 1, about: "tag", subject: "p/oven/state/t", device_id: null, severity: "warning", message: "hot", value: 1, unit: null,
  began_at: "2026-12-29T10:00:00Z", ended_at: null, end_reason: null, late: false, acked_at: null, acked_by: null, comment: null, ...over,
});
const now = "2026-12-29T11:00:00Z";

test("what nobody has seen is first, then the most serious, then the newest", () => {
  const list = [
    alarm({ id: 1, severity: "critical", acked_at: now }),
    alarm({ id: 2, severity: "info", began_at: now }),
    alarm({ id: 3, severity: "warning" }),
    alarm({ id: 4, severity: "warning", began_at: now }),
    alarm({ id: 5, severity: "critical" }),
  ];
  assert.deepEqual(inOrder(list).map((a) => a.id), [5, 4, 3, 1, 2]);
  assert.equal(attention(list, { ok: true, since: null }), 3);
});

test("an empty list is not good news while nobody is watching", () => {
  const away = { ok: false, since: now };
  assert.equal(nothing([], away, 3), "away");
  assert.equal(nothing([], { ok: true, since: null }, 0), "no rules");
  assert.equal(nothing([], { ok: true, since: null }, 3), "all is well");
  assert.equal(nothing([alarm({})], away, 3), null);
  assert.equal(attention([], away), 1);
});

test("how long, and which tag", () => {
  assert.equal(lasted("2026-12-29T10:00:00Z", "2026-12-29T10:00:42Z"), "42 s");
  assert.equal(lasted("2026-12-28T09:00:00Z", now), "1 day 2 h");
  assert.equal(tagName("plant-1/hall/oven2/state/temperature"), "oven2 temperature");
});

test("only what a tag's values allow is offered", () => {
  const kinds = (v: Parameters<typeof kindsFor>[0]) => kindsFor(v).map(([k]) => k).join(" ");
  assert.equal(kinds(true), "on off");
  assert.equal(kinds(81.5), "above below");
  assert.equal(kinds(4), "above below on off bit codes");
  assert.equal(kinds(undefined), "above below on off bit codes");
  assert.equal(kinds("filling"), "");
});

test("what is typed becomes what the API takes, and comes back", () => {
  const typed = { ...blankRule("p/oven/state/t", 1.5), limit: " 80,5 ", deadband: "2", delay: "60", severity: "critical" as const };
  const body = ruleBody(typed);
  assert.deepEqual(body, {
    kind: "above", tag: "p/oven/state/t", limit_value: 80.5, deadband: 2, delay_s: 60, bit: null, code_table_id: null,
    severity: "critical", message: null,
  });
  const stored: Rule = { ...body, id: 3, connection_id: null, enabled: true, version: 1, device: null, tag_exists: true };
  assert.deepEqual(ruleBody(ruleDraft(stored)), body);
  assert.equal(sentence(typed, undefined, "°C"), "Critical when oven t is above 80,5 °C for a minute");
  assert.deepEqual(Object.keys(ruleProblems({ ...typed, tag: null, limit: "hot", deadband: "-1", delay: "1.5" })), ["tag", "limit", "deadband", "delay"]);
  // Left from another kind, it is neither in the way nor sent.
  const on = { ...typed, kind: "on" as const, limit: "hot" };
  assert.deepEqual(ruleProblems(on), {});
  assert.equal(ruleBody(on).limit_value, null);
});

test("the form says whether it would be an alarm now", () => {
  const at = (value: number | boolean | string | null, quality: "good" | "stale" = "good") => ({ value, quality });
  const above = { ...blankRule("p/a/state/t"), limit: "80" };
  assert.equal(wouldBe(above, at(81)), true);
  assert.equal(wouldBe(above, at(80)), false);
  assert.equal(wouldBe(above, at(81, "stale")), null);
  assert.equal(wouldBe({ ...above, limit: "" }, at(81)), null);
  assert.equal(wouldBe({ ...above, kind: "bit", bit: "31" }, at(-2147483648)), true);
  const list: CodeTable = { id: 1, name: "E", reads: "bits", version: 1, rules: 0, entries: [{ code: 0, text: "ready", severity: "none" }] };
  assert.equal(wouldBe({ ...above, kind: "codes" }, at(1), list), false);
  assert.equal(wouldBe({ ...above, kind: "codes" }, at(3), list), true);
});

test("a list of codes is read as people have it", () => {
  const { entries, wrong } = readCodes(
    ['Code\tMeaning\tHow serious', "1\tMotor too hot\tCritical", "2; Door open, left side; warning", '3,"Oil low, refill",', "0x10;Ready;none", "five;x", "2;again", "7;"].join("\r\n"),
  );
  assert.deepEqual(entries, [
    { code: 1, text: "Motor too hot", severity: "critical" },
    { code: 2, text: "Door open, left side", severity: "warning" },
    { code: 3, text: "Oil low, refill" },
    { code: 16, text: "Ready", severity: "none" },
  ]);
  assert.deepEqual(wrong.map((w) => w.line), [6, 7, 8]);
  // A list with no heading does not lose its first line in silence.
  assert.equal(readCodes("1 Motor").wrong.length, 1);
  const odd = [...entries, { code: 9, text: "see manual; info" }];
  assert.deepEqual(readCodes(writeCodes(odd)), { entries: odd, wrong: [] });
});

test("minutes without data", () => {
  assert.equal(readMinutes("10"), 600);
  assert.equal(readMinutes("0,5"), null);
  assert.equal(readMinutes(""), null);
});

test("who saw it is a name, and a script says that it is one", () => {
  assert.equal(whoSaw("user:1:ann@example.com"), "ann@example.com");
  assert.equal(whoSaw("token:4:shift report"), "shift report (API token)");
  assert.equal(whoSaw("bootstrap"), "bootstrap");
});
