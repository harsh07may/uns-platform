import assert from "node:assert/strict";
import { test } from "node:test";
import { groupsOf } from "./api.ts";

const doc = {
  tags: [
    { name: "Lines", description: "What signals mean." },
    { name: "Access", description: "Signing in." },
    { name: "Empty", description: "Nothing is here." },
  ],
  paths: {
    "/v1/lines": {
      get: { tags: ["Lines"], summary: "List the lines", "x-roles": ["viewer", "editor", "admin"], parameters: [] },
    },
    "/v1/session": {
      post: {
        tags: ["Access"],
        summary: "Sign in",
        requestBody: { content: { "application/json": { example: { email: "a@b.c" } } } },
      },
    },
    "/v1/lines/revisions/{revision}": {
      delete: {
        tags: ["Lines"],
        summary: "Delete a revision",
        "x-roles": ["editor", "admin"],
        parameters: [
          { name: "revision", in: "path" },
          { name: "confirm", in: "query", description: "go ahead" },
        ],
      },
    },
  },
};

test("endpoints are found under their label, in the order the api gives", () => {
  const groups = groupsOf(doc);
  assert.deepEqual(groups?.map((g) => [g.name, g.about, g.endpoints.map((e) => `${e.method} ${e.path}`)]), [
    ["Lines", "What signals mean.", ["GET /v1/lines", "DELETE /v1/lines/revisions/{revision}"]],
    ["Access", "Signing in.", ["POST /v1/session"]],
  ]);
});

test("who may call it is said as the least role a token needs", () => {
  const who = groupsOf(doc)?.flatMap((g) => g.endpoints.map((e) => e.who));
  assert.deepEqual(who, ["viewer", "editor", "anybody"]);
});

test("what can be sent is shown: a body to copy, and what follows the question mark", () => {
  const [lines, access] = groupsOf(doc) ?? [];
  assert.equal(access.endpoints[0].example, '{\n  "email": "a@b.c"\n}');
  assert.equal(lines.endpoints[0].example, null);
  assert.deepEqual(lines.endpoints[1].query, [{ name: "confirm", about: "go ahead" }]);
});

test("a reply that is not a description is not shown as an empty one", () => {
  for (const body of [null, {}, { paths: {} }, { tags: [] }, "no"]) assert.equal(groupsOf(body), null);
});
