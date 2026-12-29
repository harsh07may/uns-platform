/** Where in the console somebody is. Each place has an address, so reloading,
 *  going back and sending a link to a colleague all work. */
export type AdminSection = "people" | "tokens" | "runtimes" | "storage" | "audit" | "api";

export type Route =
  | { page: "tree" }
  | { page: "lines" }
  | { page: "connections"; at: "list" | "new" | number }
  | { page: "admin"; section: AdminSection };

export type Page = Route["page"];

const SECTIONS: readonly string[] = ["people", "tokens", "runtimes", "storage", "audit", "api"];

/** What an address means. One that means nothing is the tree, the page
 *  somebody most often wants. */
export function routeOf(pathname: string): Route {
  const [page, rest] = pathname.split("/").filter((s) => s.length > 0);
  if (page === "lines") return { page };
  if (page === "connections") {
    if (rest === "new") return { page, at: "new" };
    return { page, at: /^\d+$/.test(rest ?? "") ? Number(rest) : "list" };
  }
  if (page === "admin") {
    return { page, section: SECTIONS.includes(rest ?? "") ? (rest as AdminSection) : "people" };
  }
  return { page: "tree" };
}

export function pathOf(route: Route): string {
  switch (route.page) {
    case "tree":
      return "/";
    case "lines":
      return "/lines";
    case "connections":
      return route.at === "list" ? "/connections" : `/connections/${route.at}`;
    case "admin":
      return `/admin/${route.section}`;
  }
}
