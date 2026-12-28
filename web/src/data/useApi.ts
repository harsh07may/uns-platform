import { useEffect, useState } from "react";
import { groupsOf, type Group } from "../lib/api";
import { lines, send, shouldRaiseGate } from "./client";

/** The API's description of itself. It changes only with the installed version. */
export function useApi(onUnauthorised: () => void) {
  const [groups, setGroups] = useState<Group[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    void send<unknown>({ path: "/v1/openapi.json" }).then((r) => {
      if (!live) return;
      if (!r.ok) {
        if (shouldRaiseGate(r.failure)) onUnauthorised();
        return setError(lines(r.failure).join(" "));
      }
      const read = groupsOf(r.data);
      if (read === null) setError("the control API did not describe itself");
      setGroups(read);
    });
    return () => {
      live = false;
    };
  }, [onUnauthorised]);

  return { groups, error };
}
