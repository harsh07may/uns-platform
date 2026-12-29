/** Where in the console somebody is. Each place has an address, so reloading,
 *  going back and sending a link to a colleague all work. */
export type AdminSection = "people" | "tokens" | "runtimes" | "storage" | "audit" | "api";

export type Route =
  | { page: "devices"; at: "list" | "new" | number }
  | { page: "lines" }
  | { page: "monitor" }
  | { page: "admin"; section: AdminSection };

export type Page = Route["page"];

const SECTIONS: readonly string[] = ["people", "tokens", "runtimes", "storage", "audit", "api"];

/** What an address means. One that means nothing is the data, which is
 *  what somebody most often wants. */
export function routeOf(pathname: string): Route {
  const [page, rest, which = ""] = pathname.split("/").filter((s) => s.length > 0);
  if (page === "onboarding") {
    if (rest === "lines") return { page: "lines" };
    if (which === "new") return { page: "devices", at: "new" };
    return { page: "devices", at: /^\d+$/.test(which) ? Number(which) : "list" };
  }
  if (page === "admin") {
    return { page, section: SECTIONS.includes(rest ?? "") ? (rest as AdminSection) : "people" };
  }
  return { page: "monitor" };
}

export function pathOf(route: Route): string {
  switch (route.page) {
    case "devices":
      return route.at === "list" ? "/onboarding/devices" : `/onboarding/devices/${route.at}`;
    case "lines":
      return "/onboarding/lines";
    case "monitor":
      return "/monitor";
    case "admin":
      return route.section === "people" ? "/admin" : `/admin/${route.section}`;
  }
}
