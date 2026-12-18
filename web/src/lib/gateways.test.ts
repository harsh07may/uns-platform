import assert from "node:assert/strict";
import { test } from "node:test";
import { landed, nextRevision, verdictOf, view, type Gateway } from "./gateways.ts";

const gateway = (over: Partial<Gateway>): Gateway => ({
  gateway_id: "line_one",
  desired_revision: 3,
  running_revision: 3,
  next_revision: 4,
  reported: { revision: 3, status: "applied", ts: "2026-12-18T09:00:00Z", error: null },
  health: { status: "online", ts: "2026-12-18T09:00:10Z", current: true },
  in_step: true,
  detail: [],
  ...over,
});

test("in step and answering is the quiet case", () => {
  const row = verdictOf(gateway({}));
  assert.equal(row.verdict, "running");
  assert.equal(row.attention, false);
  assert.deepEqual(row.reason, []);
});

/** The case the three fields exist to keep apart: a rejected revision is
 *  reported *as* that revision, so the numbers agree while it runs something
 *  else. A console comparing numbers would call this in step. */
test("a rejected revision is not in step however the numbers read", () => {
  const row = verdictOf(
    gateway({
      reported: { revision: 3, status: "rejected", ts: "t", error: "source plc: no endpoint" },
      in_step: false,
      detail: ["Revision 3 was rejected: source plc: no endpoint"],
    }),
  );
  assert.equal(row.verdict, "rejected");
  assert.equal(row.attention, true);
  assert.deepEqual(row.reason, ["Revision 3 was rejected: source plc: no endpoint"]);
});

test("a rejection outranks being offline, because it is still the thing to fix", () => {
  const row = verdictOf(
    gateway({
      reported: { revision: 3, status: "rejected", ts: "t", error: null },
      health: { status: "online", ts: "old", current: false },
      in_step: false,
      detail: ["Revision 3 was rejected."],
    }),
  );
  assert.equal(row.verdict, "rejected");
});

test("valid but not applied is its own verdict, not a rejection", () => {
  const row = verdictOf(
    gateway({
      reported: { revision: 3, status: "failed", ts: "t", error: "device unreachable" },
      in_step: false,
      detail: ["Revision 3 could not be applied: device unreachable"],
    }),
  );
  assert.equal(row.verdict, "failed");
});

test("a gateway that has never reported is silent, not behind", () => {
  const row = verdictOf(
    gateway({
      reported: null,
      health: null,
      in_step: false,
      detail: ["The gateway has not reported back on any configuration."],
    }),
  );
  assert.equal(row.verdict, "silent");
  assert.equal(row.attention, true);
});

test("a gateway collecting on something not on the broker is unconfigured", () => {
  const row = verdictOf(
    gateway({
      desired_revision: null,
      next_revision: 3,
      in_step: false,
      detail: ["The gateway is collecting on a configuration that is not on the broker."],
    }),
  );
  assert.equal(row.verdict, "unconfigured");
});

test("applied below what is waiting is behind", () => {
  const row = verdictOf(
    gateway({
      desired_revision: 4,
      reported: { revision: 3, status: "applied", ts: "t", error: null },
      in_step: false,
      detail: ["Running revision 3; revision 4 is waiting."],
    }),
  );
  assert.equal(row.verdict, "behind");
  assert.deepEqual(row.reason, ["Running revision 3; revision 4 is waiting."]);
});

/** A retained health message older than the horizon is a gateway nobody has
 *  heard from, and `current: false` is the API saying exactly that. */
test("in step and not heard from is offline, and says what it is looking at", () => {
  const row = verdictOf(gateway({ health: { status: "online", ts: "old", current: false } }));
  assert.equal(row.verdict, "offline");
  assert.equal(row.attention, true);
  assert.match(row.reason[0], /freshness horizon/);
});

test("no health at all, with a configuration applied, is also offline", () => {
  const row = verdictOf(gateway({ health: null }));
  assert.equal(row.verdict, "offline");
});

test("a status this console does not know is reported as unknown, not assumed applied", () => {
  const row = verdictOf(
    gateway({ reported: { revision: 3, status: "degraded", ts: "t", error: null } }),
  );
  assert.equal(row.verdict, "unknown");
  assert.equal(row.attention, true);
  assert.match(row.reason[0], /degraded/);
});

test("the API's sentences are preferred to ours wherever it wrote any", () => {
  const row = verdictOf(
    gateway({
      reported: { revision: 3, status: "degraded", ts: "t", error: null },
      detail: ["The gateway reports a status this service does not know."],
    }),
  );
  assert.deepEqual(row.reason, ["The gateway reports a status this service does not know."]);
});

test("the view counts only what wants attention", () => {
  const v = view({
    gateways: [
      gateway({ gateway_id: "a" }),
      gateway({ gateway_id: "b", health: null }),
      gateway({ gateway_id: "c", reported: null, in_step: false, detail: ["x"] }),
    ],
    note: "A gateway appears here once it has configuration published for it.",
  });
  assert.equal(v.rows.length, 3);
  assert.equal(v.attention, 2);
  assert.match(v.note ?? "", /appears here once/);
});

test("the revision to send comes from the API, and is 1 for a gateway it has never seen", () => {
  assert.equal(nextRevision(gateway({ next_revision: 9 })), 9);
  assert.equal(nextRevision(null), 1);
  assert.equal(nextRevision(gateway({ next_revision: null })), 1);
});

// --- what became of a publish ----------------------------------------------

test("a publish the gateway has not reported on is still waiting", () => {
  assert.equal(landed(5, null), "waiting");
  assert.equal(landed(5, gateway({ reported: null })), "waiting");
  assert.equal(
    landed(5, gateway({ reported: { revision: 4, status: "applied", ts: "t", error: null } })),
    "waiting",
  );
});

test("the gateway running the published revision is the only applied case", () => {
  assert.equal(
    landed(5, gateway({ reported: { revision: 5, status: "applied", ts: "t", error: null } })),
    "applied",
  );
});

/** 202 means the broker took a retained message. A console that showed that
 *  as success would show a tick for a configuration about to be refused. */
test("a refusal of the published revision is reported as the refusal it is", () => {
  assert.equal(
    landed(5, gateway({ reported: { revision: 5, status: "rejected", ts: "t", error: "no" } })),
    "rejected",
  );
  assert.equal(
    landed(5, gateway({ reported: { revision: 5, status: "failed", ts: "t", error: "no" } })),
    "failed",
  );
});

test("a status this console does not know is not read as an acceptance", () => {
  assert.equal(
    landed(5, gateway({ reported: { revision: 5, status: "degraded", ts: "t", error: null } })),
    "waiting",
  );
});

test("a higher revision reported means somebody else has published since", () => {
  assert.equal(
    landed(5, gateway({ reported: { revision: 6, status: "applied", ts: "t", error: null } })),
    "superseded",
  );
});
