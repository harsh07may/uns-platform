/** Where in the console somebody is. Each place has an address, so reloading,
 *  going back and sending a link to a colleague all work. */
export type AlarmSection = "now" | "history" | "rules" | "codes" | "notifications" | "notify";

export type AdminSection = "people" | "tokens" | "runtimes" | "storage" | "transfer" | "backup" | "audit" | "api";

export type Route =
  | { page: "devices"; at: "list" | "new" | number }
  | { page: "lines" }
  | { page: "integrations"; at: "list" | "new" }
  | { page: "integrations"; at: "route" | "destination"; id: number }
  /** A folder or a tag of the catalog; "" is wherever it opens. */
  | { page: "monitor"; path: string }
  | { page: "live" }
  | { page: "alarms"; section: AlarmSection }
  | { page: "admin"; section: AdminSection };

export type Page = Route["page"];

const SECTIONS: readonly string[] = ["people", "tokens", "runtimes", "storage", "transfer", "backup", "audit", "api"];

const ALARMS: Record<AlarmSection, string> = {
  now: "/alarms",
  history: "/alarms/history",
  rules: "/alarms/rules",
  codes: "/alarms/codes",
  notifications: "/alarms/notifications",
  notify: "/alarms/notifications/new",
};

/** A segment as it was typed, if somebody typed half an escape. */
function decoded(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

/** What an address means. One that means nothing is the data, which is
 *  what somebody most often wants. */
export function routeOf(pathname: string): Route {
  const segments = pathname.split("/").filter((s) => s.length > 0);
  const [page, rest, which = ""] = segments;
  if (page === "onboarding") {
    if (rest === "lines") return { page: "lines" };
    if (which === "new") return { page: "devices", at: "new" };
    return { page: "devices", at: /^\d+$/.test(which) ? Number(which) : "list" };
  }
  if (page === "admin") {
    return { page, section: SECTIONS.includes(rest ?? "") ? (rest as AdminSection) : "people" };
  }
  if (page === "integrations") {
    if (rest === "new") return { page, at: "new" };
    const at = rest === "routes" ? "route" : rest === "destinations" ? "destination" : null;
    return at !== null && /^\d+$/.test(which) ? { page, at, id: Number(which) } : { page, at: "list" };
  }
  if (page === "alarms") {
    const at = `/${segments.join("/")}`;
    return { page, section: (Object.keys(ALARMS) as AlarmSection[]).find((s) => ALARMS[s] === at) ?? "now" };
  }
  if (page === "live-data") return { page: "live" };
  if (page === "monitor") return { page, path: segments.slice(1).map(decoded).join("/") };
  return { page: "monitor", path: "" };
}

export function pathOf(route: Route): string {
  switch (route.page) {
    case "devices":
      return route.at === "list" ? "/onboarding/devices" : `/onboarding/devices/${route.at}`;
    case "lines":
      return "/onboarding/lines";
    case "integrations":
      if (route.at === "route" || route.at === "destination") return `/integrations/${route.at}s/${route.id}`;
      return route.at === "new" ? "/integrations/new" : "/integrations";
    case "monitor":
      return ["/monitor", ...route.path.split("/").filter((s) => s.length > 0).map(encodeURIComponent)].join("/");
    case "alarms":
      return ALARMS[route.section];
    case "live":
      return "/live-data";
    case "admin":
      return route.section === "people" ? "/admin" : `/admin/${route.section}`;
  }
}
