import { test } from "node:test";
import assert from "node:assert/strict";
import { pathOf, routeOf, type Route } from "./route.ts";

test("every place has an address that leads back to it", () => {
  const places: Route[] = [
    { page: "tree" },
    { page: "lines" },
    { page: "connections", at: "list" },
    { page: "connections", at: "new" },
    { page: "connections", at: 12 },
    { page: "admin", section: "people" },
    { page: "admin", section: "storage" },
    { page: "admin", section: "audit" },
    { page: "admin", section: "api" },
  ];
  for (const place of places) assert.deepEqual(routeOf(pathOf(place)), place);
  assert.equal(new Set(places.map(pathOf)).size, places.length);
});

test("an address that means nothing still shows something", () => {
  assert.deepEqual(routeOf("/nowhere"), { page: "tree" });
  assert.deepEqual(routeOf("/connections/abc"), { page: "connections", at: "list" });
  assert.deepEqual(routeOf("/admin/secrets"), { page: "admin", section: "people" });
  assert.deepEqual(routeOf("/lines/"), { page: "lines" });
});

test("the list has the plain address", () => {
  assert.equal(pathOf({ page: "connections", at: "list" }), "/connections");
});
