import { useCallback, useEffect, useState } from "react";
import { pathOf, routeOf, type Route } from "../lib/route";

export function useRoute(): [Route, (route: Route) => void] {
  const [route, setRoute] = useState<Route>(() => routeOf(location.pathname));
  useEffect(() => {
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
