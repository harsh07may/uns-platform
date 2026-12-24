import assert from "node:assert/strict";
import { test } from "node:test";
import { can, readMe, readSetup, readSignIn, type Me } from "./session.ts";

const body = (role: string, permissions: string[]) => ({
  id: 1,
  email: "a@b.c",
  name: "Ada",
  role,
  permissions,
  kind: "user",
});

test("a 200 with a valid body is a person", () => {
  const r = readMe(200, body("editor", ["data:read", "model:write"]));
  assert.ok("me" in r);
  assert.equal(r.me.role, "editor");
  assert.deepEqual(r.me.permissions, ["data:read", "model:write"]);
});

test("a 401 is signed out, not an error", () => {
  assert.deepEqual(readMe(401, { error: "sign in" }), { signedOut: true });
});

/** An unknown role must never be quietly treated as the weakest one. */
test("an unknown role is an error, not a viewer", () => {
  const r = readMe(200, body("root", ["data:read"]));
  assert.ok("error" in r, "an unknown role was accepted");
});

test("a malformed me body is an error", () => {
  assert.ok("error" in readMe(200, null));
  assert.ok("error" in readMe(200, { ...body("admin", []), permissions: "all" }));
  assert.ok("error" in readMe(500, null));
});

test("sign in: 204 ok, 401 refused with the apis words, 429 throttled, else error", () => {
  assert.deepEqual(readSignIn(204, null), { ok: true });
  assert.deepEqual(readSignIn(401, { error: "invalid email or password" }), {
    refused: "invalid email or password",
  });
  assert.deepEqual(readSignIn(429, { error: "too many attempts, try again later" }), {
    throttled: "too many attempts, try again later",
  });
  assert.ok("error" in readSignIn(500, null));
});

test("setup: needed is read, and a missing field is not 'no'", () => {
  assert.deepEqual(readSetup(200, { needed: true }), { needed: true });
  assert.deepEqual(readSetup(200, { needed: false }), { needed: false });
  assert.ok("error" in readSetup(200, {}));
  assert.ok("error" in readSetup(500, null));
});

test("can: a viewer reads only, null has nothing, matching is exact", () => {
  const viewer: Me = {
    name: "v",
    role: "viewer",
    permissions: ["data:read"],
    kind: "user",
  };
  assert.equal(can(viewer, "data:read"), true);
  assert.equal(can(viewer, "model:write"), false);
  assert.equal(can(null, "data:read"), false);
  const editor: Me = { ...viewer, role: "editor", permissions: ["model:write"] };
  assert.equal(can(editor, "model:writer"), false);
  assert.equal(can(editor, "model:write"), true);
});
