/** Where in the console somebody is. Each place has an address, so reloading,
 *  going back and sending a link to a colleague all work. */
export type AdminSection = "people" | "tokens" | "runtimes" | "storage" | "audit" | "api";

export type Route =
  | { page: "monitor" }
  /** The steps, adding a device, or one device. */
  | { page: "onboarding"; at: "steps" | "new" | number }
  | { page: "admin"; section: AdminSection };

export type Page = Route["page"];

const SECTIONS: readonly string[] = ["people", "tokens", "runtimes", "storage", "audit", "api"];

/** What an address means. One that means nothing is the data, which is
 *  what somebody most often wants. */
export function routeOf(pathname: string): Route {
  const [page, rest, which = ""] = pathname.split("/").filter((s) => s.length > 0);
  if (page === "onboarding") {
    if (rest !== "devices") return { page, at: "steps" };
    if (which === "new") return { page, at: "new" };
    return { page, at: /^\d+$/.test(which) ? Number(which) : "steps" };
  }
  if (page === "admin") {
    return { page, section: SECTIONS.includes(rest ?? "") ? (rest as AdminSection) : "people" };
  }
  return { page: "monitor" };
}

export function pathOf(route: Route): string {
  switch (route.page) {
    case "monitor":
      return "/monitor";
    case "onboarding":
      return route.at === "steps" ? "/onboarding" : `/onboarding/devices/${route.at}`;
    case "admin":
      return route.section === "people" ? "/admin" : `/admin/${route.section}`;
  }
}
