import { useCallback, useEffect, useState } from "react";
import { send } from "./client";
import { readMe, readSetup, readSignIn, type Me } from "./session";

export type SessionState = "loading" | "setup" | "signed-out" | "signed-in";

export interface Session {
  state: SessionState;
  me: Me | null;
  /** Resolves to a sentence to show when sign-in did not happen, else null. */
  signIn: (email: string, password: string) => Promise<string | null>;
  /** Resolves to a sentence to show when setup did not happen, else null. */
  setup: (email: string, name: string, password: string) => Promise<string | null>;
  signOut: () => Promise<void>;
  /** What the data hooks call on a 401: the session is gone. */
  lost: () => void;
}

/**
 * Who is signed in. The cookie is the browser's; this holds only the
 * `/v1/me` answer. Reading replies is `session.ts`'s job, not this hook's.
 */
export function useSession(): Session {
  const [state, setState] = useState<SessionState>("loading");
  const [me, setMe] = useState<Me | null>(null);

  const resolve = useCallback(async () => {
    const who = await send<unknown>({ path: "/v1/me" });
    const status = who.ok ? 200 : who.failure.status;
    const read = readMe(status, who.ok ? who.data : who.failure.body);
    if ("me" in read) {
      setMe(read.me);
      setState("signed-in");
      return;
    }
    setMe(null);
    if (!("signedOut" in read)) {
      // The API answered something unreadable; ask the door rather than guess.
      setState("signed-out");
      return;
    }
    const needed = await send<unknown>({ path: "/v1/setup" });
    const s = readSetup(needed.ok ? 200 : needed.failure.status, needed.ok ? needed.data : needed.failure.body);
    setState("needed" in s && s.needed ? "setup" : "signed-out");
  }, []);

  useEffect(() => {
    void resolve();
  }, [resolve]);

  const signIn = useCallback(
    async (email: string, password: string) => {
      const r = await send<unknown>({ method: "POST", path: "/v1/session", body: { email, password } });
      const read = readSignIn(r.ok ? 204 : r.failure.status, r.ok ? null : r.failure.body);
      if ("ok" in read) {
        await resolve();
        return null;
      }
      if ("refused" in read) return read.refused;
      if ("throttled" in read) return read.throttled;
      return read.error;
    },
    [resolve],
  );

  const setup = useCallback(
    async (email: string, name: string, password: string) => {
      const r = await send<unknown>({ method: "POST", path: "/v1/setup", body: { email, name, password } });
      if (r.ok) {
        await resolve();
        return null;
      }
      return r.failure.error;
    },
    [resolve],
  );

  const signOut = useCallback(async () => {
    await send<unknown>({ method: "DELETE", path: "/v1/session" });
    setMe(null);
    setState("signed-out");
  }, []);

  const lost = useCallback(() => {
    setMe(null);
    setState("signed-out");
  }, []);

  return { state, me, signIn, setup, signOut, lost };
}
