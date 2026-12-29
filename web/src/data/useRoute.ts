import { useCallback, useEffect, useState } from "react";
import { pathOf, routeOf, type Route } from "../lib/route";

export function useRoute(): [Route, (route: Route) => void] {
  const [route, setRoute] = useState<Route>(() => routeOf(location.pathname));
  useEffect(() => {
    // "/" and an address that means nothing show a page that has its own.
    const shown = pathOf(routeOf(location.pathname));
    if (shown !== location.pathname) history.replaceState(null, "", shown);
    const moved = () => setRoute(routeOf(location.pathname));
    addEventListener("popstate", moved);
    return () => removeEventListener("popstate", moved);
  }, []);
  const go = useCallback((to: Route) => {
    if (pathOf(to) !== location.pathname) history.pushState(null, "", pathOf(to));
    setRoute(to);
  }, []);
  return [route, go];
}
