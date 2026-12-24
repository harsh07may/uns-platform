import { useCallback, useEffect, useState } from "react";
import {
  readAudit,
  readTokenCreated,
  readTokens,
  readUsers,
  readUserWrite,
  type ApiToken,
  type AuditEntry,
  type User,
} from "./admin";
import { send, shouldRaiseGate, type Result } from "./client";
import type { Role } from "./session";

/** Splits a send result into the pieces `admin.ts` reads. */
function parts(r: Result<unknown>): [number, unknown] {
  return r.ok ? [200, r.data] : [r.failure.status, r.failure.body];
}

/** A sentence to show, or null when it worked. */
type Outcome = string | null;

export function useUsers(onUnauthorised: () => void) {
  const [users, setUsers] = useState<User[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    const r = await send<unknown>({ path: "/v1/users" });
    if (!r.ok && shouldRaiseGate(r.failure)) return onUnauthorised();
    const read = readUsers(...parts(r));
    if ("users" in read) {
      setUsers(read.users);
      setError(null);
    } else setError(read.error);
  }, [onUnauthorised]);

  useEffect(() => {
    void load();
  }, [load]);

  const write = useCallback(
    async (call: Parameters<typeof send>[0]): Promise<Outcome> => {
      const r = await send<unknown>(call);
      if (!r.ok && shouldRaiseGate(r.failure)) {
        onUnauthorised();
        return "you are signed out";
      }
      const read = readUserWrite(r.ok ? (call.method === "POST" ? 201 : 200) : r.failure.status, r.ok ? r.data : r.failure.body);
      if ("user" in read) {
        await load();
        return null;
      }
      return "conflict" in read ? read.conflict : read.error;
    },
    [load, onUnauthorised],
  );

  const add = (email: string, name: string, role: Role, password: string) =>
    write({ method: "POST", path: "/v1/users", body: { email, name, role, password } });
  const patch = (id: number, change: { role?: Role; disabled?: boolean; name?: string }) =>
    write({ method: "PATCH", path: `/v1/users/${id}`, body: change });

  const resetPassword = async (id: number, password: string): Promise<Outcome> => {
    const r = await send<unknown>({ method: "POST", path: `/v1/users/${id}/password`, body: { password } });
    if (r.ok) return null;
    if (shouldRaiseGate(r.failure)) {
      onUnauthorised();
      return "you are signed out";
    }
    return r.failure.error;
  };

  return { users, error, add, patch, resetPassword };
}

export function useTokens(onUnauthorised: () => void) {
  const [tokens, setTokens] = useState<ApiToken[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** The secret of the token just made. Held only until dismissed. */
  const [secret, setSecret] = useState<{ name: string; secret: string } | null>(null);

  const load = useCallback(async () => {
    const r = await send<unknown>({ path: "/v1/tokens" });
    if (!r.ok && shouldRaiseGate(r.failure)) return onUnauthorised();
    const read = readTokens(...parts(r));
    if ("tokens" in read) {
      setTokens(read.tokens);
      setError(null);
    } else setError(read.error);
  }, [onUnauthorised]);

  useEffect(() => {
    void load();
  }, [load]);

  const create = async (name: string, role: Role): Promise<Outcome> => {
    const r = await send<unknown>({ method: "POST", path: "/v1/tokens", body: { name, role } });
    if (!r.ok && shouldRaiseGate(r.failure)) {
      onUnauthorised();
      return "you are signed out";
    }
    const read = readTokenCreated(r.ok ? 201 : r.failure.status, r.ok ? r.data : r.failure.body);
    if ("error" in read) return read.error;
    setSecret({ name: read.token.name, secret: read.secret });
    await load();
    return null;
  };

  const revoke = async (id: number): Promise<Outcome> => {
    const r = await send<unknown>({ method: "DELETE", path: `/v1/tokens/${id}` });
    if (r.ok) {
      await load();
      return null;
    }
    if (shouldRaiseGate(r.failure)) onUnauthorised();
    return r.failure.error;
  };

  return { tokens, error, secret, dismissSecret: () => setSecret(null), create, revoke };
}

const PAGE = 50;

export function useAudit(onUnauthorised: () => void) {
  const [entries, setEntries] = useState<AuditEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [more, setMore] = useState(false);

  const fetchPage = useCallback(
    async (before: number | null) => {
      const q = new URLSearchParams({ limit: String(PAGE) });
      if (before !== null) q.set("before", String(before));
      const r = await send<unknown>({ path: `/v1/audit?${q}` });
      if (!r.ok && shouldRaiseGate(r.failure)) {
        onUnauthorised();
        return null;
      }
      const read = readAudit(...parts(r));
      if ("error" in read) {
        setError(read.error);
        return null;
      }
      setError(null);
      setMore(read.entries.length === PAGE);
      return read.entries;
    },
    [onUnauthorised],
  );

  useEffect(() => {
    void fetchPage(null).then((e) => e && setEntries(e));
  }, [fetchPage]);

  const older = async () => {
    const last = entries?.[entries.length - 1];
    if (!last) return;
    const next = await fetchPage(last.id);
    if (next) setEntries([...(entries ?? []), ...next]);
  };

  return { entries, error, more, older };
}
