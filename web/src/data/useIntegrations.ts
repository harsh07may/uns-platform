import { useCallback, useEffect, useMemo, useState } from "react";
import { destinationPassword, destinationSettings, type Destination, type DestinationDraft, type Route } from "../lib/integration";
import { lines, send, shouldRaiseGate, type Failure, type Result } from "./client";
import type { Tried } from "./useDevice";

/** `data` is `null` after a deletion. */
export type Kept<T> =
  | { ok: true; data: T }
  | { ok: false; problems: string[]; /** Routes a deletion would take with it. */ routes: string[] };

function kept<T>(r: Result<T>): Kept<T> {
  if (r.ok) return { ok: true, data: r.data };
  const body = r.failure.body as { routes?: unknown } | null;
  const routes = Array.isArray(body?.routes) ? (body.routes as string[]) : [];
  return { ok: false, problems: lines(r.failure), routes };
}

export interface Integrations {
  /** `null` until the API has answered. */
  routes: Route[] | null;
  destinations: Destination[] | null;
  failure: Failure | null;
  saveRoute: (body: object, id?: number) => Promise<Kept<Route>>;
  removeRoute: (id: number) => Promise<Kept<null>>;
  saveDestination: (body: object, id?: number) => Promise<Kept<Destination>>;
  removeDestination: (id: number, confirm: boolean) => Promise<Kept<null>>;
  /** Whether it can be sent to. `id` is the stored one being changed, whose
   *  password is used while it is not retyped. */
  test: (d: DestinationDraft, id?: number) => Promise<Tried>;
}

/** Where data is sent and how that is going, asked again every few seconds. */
export function useIntegrations(onUnauthorised: () => void, pollMs = 4000): Integrations {
  const [all, setAll] = useState<{ routes: Route[]; destinations: Destination[] } | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);

  const ask = useCallback(
    async <T,>(method: "GET" | "POST" | "PUT" | "DELETE", path: string, body?: unknown): Promise<Result<T>> => {
      const r = await send<T>({ method, path, body });
      if (!r.ok && shouldRaiseGate(r.failure)) onUnauthorised();
      return r;
    },
    [onUnauthorised],
  );
  const load = useCallback(async () => {
    const [r, d] = await Promise.all([
      ask<{ routes: Route[] }>("GET", "/v1/routes"),
      ask<{ destinations: Destination[] }>("GET", "/v1/destinations"),
    ]);
    if (r.ok && d.ok) setAll({ routes: r.data.routes, destinations: d.data.destinations });
    setFailure(!r.ok ? r.failure : !d.ok ? d.failure : null);
  }, [ask]);

  useEffect(() => {
    void load();
    const timer = setInterval(() => void load(), pollMs);
    return () => clearInterval(timer);
  }, [load, pollMs]);

  const actions = useMemo(() => {
    const write = async <T,>(method: "POST" | "PUT" | "DELETE", path: string, body?: unknown): Promise<Kept<T>> => {
      const r = await ask<T>(method, path, body);
      if (r.ok) await load();
      return kept(r);
    };
    const save = <T,>(what: string) => (body: object, id?: number) =>
      id === undefined ? write<T>("POST", `/v1/${what}`, body) : write<T>("PUT", `/v1/${what}/${id}`, body);
    return {
      saveRoute: save<Route>("routes"),
      removeRoute: (id: number) => write<null>("DELETE", `/v1/routes/${id}`),
      saveDestination: save<Destination>("destinations"),
      removeDestination: (id: number, confirm: boolean) =>
        write<null>("DELETE", `/v1/destinations/${id}${confirm ? "?confirm=true" : ""}`),
      test: async (d: DestinationDraft, id?: number): Promise<Tried> => {
        const r = await ask<{ ok?: boolean; reason?: string | null }>("POST", "/v1/destinations:test", {
          kind: d.kind, settings: destinationSettings(d), password: destinationPassword(d, id !== undefined), id,
        });
        if (!r.ok) return { ok: false, why: lines(r.failure).join(". ") };
        return r.data.ok === true ? { ok: true } : { ok: false, why: r.data.reason ?? "it gave no reason" };
      },
    };
  }, [ask, load]);

  return { routes: all?.routes ?? null, destinations: all?.destinations ?? null, failure, ...actions };
}
