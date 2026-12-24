import assert from "node:assert/strict";
import { test } from "node:test";
import { readAudit, readPasswordSet, readTokenCreated, readTokens, readUsers, readUserWrite } from "./admin.ts";

const user = {
  id: 2,
  email: "v@x.y",
  name: "Vi",
  role: "viewer",
  disabled: false,
  created_at: "2026-12-01T00:00:00Z",
  last_sign_in: null,
};

test("a 409 on a user write carries the apis sentence verbatim", () => {
  const r = readUserWrite(409, { error: "this would leave no enabled administrator" });
  assert.deepEqual(r, { conflict: "this would leave no enabled administrator" });
});

test("a user write that succeeded returns the user; other statuses are errors", () => {
  const ok = readUserWrite(200, user);
  assert.ok("user" in ok);
  assert.equal(ok.user.email, "v@x.y");
  assert.ok("user" in readUserWrite(201, user));
  assert.ok("error" in readUserWrite(400, { error: "password too short" }));
  assert.ok("error" in readUserWrite(200, { nope: 1 }));
});

test("a created token without its secret is an error, not an empty secret", () => {
  const r = readTokenCreated(201, { id: 1, name: "ci", role: "editor" });
  assert.ok("error" in r, "a missing secret was accepted");
  const ok = readTokenCreated(201, { token: "s3cret", id: 1, name: "ci", role: "editor" });
  assert.ok("secret" in ok);
  assert.equal(ok.secret, "s3cret");
  assert.ok("error" in readTokenCreated(201, { token: "", id: 1, name: "ci", role: "editor" }));
  assert.ok("error" in readTokenCreated(403, { error: "no" }));
});

test("the audit trail keeps the apis order", () => {
  const entry = (id: number, at: string) => ({
    id, at, actor: "a", action: "x", subject: "s", outcome: "ok", detail: "",
  });
  const r = readAudit(200, {
    entries: [entry(1, "2026-12-01T00:00:00Z"), entry(3, "2026-12-03T00:00:00Z"), entry(2, "2026-12-02T00:00:00Z")],
  });
  assert.ok("entries" in r);
  assert.deepEqual(r.entries.map((e) => e.id), [1, 3, 2]);
});

test("lists read their key, and a missing key is an error", () => {
  const u = readUsers(200, { users: [user] });
  assert.ok("users" in u && u.users.length === 1);
  assert.ok("error" in readUsers(200, {}));
  const t = readTokens(200, {
    tokens: [{ id: 1, name: "ci", role: "editor", created_by: "a", created_at: "t", last_used: null, revoked: false }],
  });
  assert.ok("tokens" in t && t.tokens[0].revoked === false);
  assert.ok("error" in readTokens(403, { error: "your role (viewer) cannot token:admin" }));
  assert.ok("error" in readAudit(200, { entries: "x" }));
});

test("a password change: 204 done, 403 is a wrong current password, 400 is refused input", () => {
  assert.deepEqual(readPasswordSet(204, null), { ok: true });
  assert.deepEqual(readPasswordSet(403, { error: "the current password is not right" }), {
    wrongCurrent: "the current password is not right",
  });
  assert.deepEqual(readPasswordSet(400, { error: "password must be at least 12 characters" }), {
    invalid: "password must be at least 12 characters",
  });
  assert.ok("error" in readPasswordSet(500, null));
});
