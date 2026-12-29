import { test } from "node:test";
import assert from "node:assert/strict";
import { pathOf, routeOf, type Route } from "./route.ts";

test("every place has an address that leads back to it", () => {
  const places: Route[] = [
    { page: "monitor" },
    { page: "onboarding", at: "steps" },
    { page: "onboarding", at: "new" },
    { page: "onboarding", at: 12 },
    { page: "admin", section: "people" },
    { page: "admin", section: "storage" },
    { page: "admin", section: "audit" },
    { page: "admin", section: "api" },
  ];
  for (const place of places) assert.deepEqual(routeOf(pathOf(place)), place);
  assert.equal(new Set(places.map(pathOf)).size, places.length);
});

test("an address that means nothing still shows something", () => {
  assert.deepEqual(routeOf("/nowhere"), { page: "monitor" });
  assert.deepEqual(routeOf("/onboarding/devices/abc"), { page: "onboarding", at: "steps" });
  assert.deepEqual(routeOf("/admin/secrets"), { page: "admin", section: "people" });
  assert.deepEqual(routeOf("/onboarding/"), { page: "onboarding", at: "steps" });
  assert.deepEqual(routeOf("/"), { page: "monitor" });
});

test("each page has a plain address", () => {
  assert.equal(pathOf({ page: "onboarding", at: "steps" }), "/onboarding");
  assert.equal(pathOf({ page: "monitor" }), "/monitor");
  assert.equal(pathOf({ page: "admin", section: "people" }), "/admin");
});
