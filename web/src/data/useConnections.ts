import { useCallback, useEffect, useState } from "react";
import type { Connection, Loss } from "../lib/connection";
import { send, shouldRaiseGate, type Failure, type Result } from "./client";

export type Saved =
  | { ok: true; connection: Connection | null }
  | { ok: false; error: string; problems: string[]; loses: Loss[] };

/** A refusal to save, read once for every screen that saves. */
function saved(r: Result<Connection>): Saved {
  if (r.ok) return { ok: true, connection: r.data };
  const body = r.failure.body as { loses?: unknown } | null;
  const loses = Array.isArray(body?.loses) ? (body.loses as Loss[]) : [];
  return { ok: false, error: r.failure.error, problems: r.failure.problems, loses };
}

export interface Connections {
  /** `null` until the API has answered. */
  list: Connection[] | null;
  failure: Failure | null;
  get: (id: number) => Promise<Connection | null>;
  create: (body: unknown) => Promise<Saved>;
  update: (id: number, body: unknown, confirm?: boolean) => Promise<Saved>;
  remove: (id: number, confirm?: boolean) => Promise<Saved>;
}

/** Everything the console knows about devices. Asked again every few seconds:
 *  somebody who has just added one is watching for it to connect. */
export function useConnections(onUnauthorised: () => void, pollMs = 3000): Connections {
  const [list, setList] = useState<Connection[] | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);

  const load = useCallback(async () => {
    const r = await send<{ connections: Connection[] }>({ path: "/v1/connections" });
    if (r.ok) {
      setList(r.data.connections);
      setFailure(null);
      return;
    }
    if (shouldRaiseGate(r.failure)) onUnauthorised();
    setFailure(r.failure);
  }, [onUnauthorised]);

  useEffect(() => {
    void load();
    const timer = setInterval(() => void load(), pollMs);
    return () => clearInterval(timer);
  }, [load, pollMs]);

  const write = useCallback(
    async (method: "POST" | "PUT" | "DELETE", path: string, body?: unknown): Promise<Saved> => {
      const r = await send<Connection>({ method, path, body });
      if (!r.ok && shouldRaiseGate(r.failure)) onUnauthorised();
      if (r.ok) await load();
      return saved(r);
    },
    [load, onUnauthorised],
  );
  const at = (id: number, confirm?: boolean) => `/v1/connections/${id}${confirm ? "?confirm=true" : ""}`;

  return {
    list,
    failure,
    get: useCallback(
      async (id: number) => {
        const r = await send<Connection>({ path: `/v1/connections/${id}` });
        if (!r.ok && shouldRaiseGate(r.failure)) onUnauthorised();
        return r.ok ? r.data : null;
      },
      [onUnauthorised],
    ),
    create: (body) => write("POST", "/v1/connections", body),
    update: (id, body, confirm) => write("PUT", at(id, confirm), body),
    remove: (id, confirm) => write("DELETE", at(id, confirm)),
  };
}
