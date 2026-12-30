import { test } from "node:test";
import assert from "node:assert/strict";
import { pathOf, routeOf, type Route } from "./route.ts";

test("every place has an address that leads back to it", () => {
  const places: Route[] = [
    { page: "monitor", path: "" },
    { page: "monitor", path: "plant-1/hall/50% mix/temp °C?" },
    { page: "live" },
    { page: "alarms", section: "now" },
    { page: "alarms", section: "rules" },
    { page: "alarms", section: "notify" },
    { page: "lines" },
    { page: "devices", at: "list" },
    { page: "devices", at: "new" },
    { page: "devices", at: 12 },
    { page: "integrations", at: "list" },
    { page: "integrations", at: "new" },
    { page: "integrations", at: "route", id: 3 },
    { page: "integrations", at: "destination", id: 3 },
    { page: "admin", section: "people" },
    { page: "admin", section: "storage" },
    { page: "admin", section: "audit" },
    { page: "admin", section: "api" },
  ];
  for (const place of places) assert.deepEqual(routeOf(pathOf(place)), place);
  assert.equal(new Set(places.map(pathOf)).size, places.length);
});

test("an address that means nothing still shows something", () => {
  assert.deepEqual(routeOf("/nowhere"), { page: "monitor", path: "" });
  assert.deepEqual(routeOf("/onboarding/devices/abc"), { page: "devices", at: "list" });
  assert.deepEqual(routeOf("/admin/secrets"), { page: "admin", section: "people" });
  assert.deepEqual(routeOf("/onboarding/lines/"), { page: "lines" });
  assert.deepEqual(routeOf("/monitor/plant/50%"), { page: "monitor", path: "plant/50%" });
});

test("each page has a plain address", () => {
  assert.equal(pathOf({ page: "devices", at: "list" }), "/onboarding/devices");
  assert.equal(pathOf({ page: "lines" }), "/onboarding/lines");
  assert.equal(pathOf({ page: "monitor", path: "" }), "/monitor");
  assert.equal(pathOf({ page: "monitor", path: "plant/is it 5%?" }), "/monitor/plant/is%20it%205%25%3F");
  assert.equal(pathOf({ page: "admin", section: "people" }), "/admin");
});

test("onboarding starts with the devices", () => {
  assert.deepEqual(routeOf("/onboarding"), { page: "devices", at: "list" });
});
