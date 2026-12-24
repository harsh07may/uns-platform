/**
 * Who the console is signed in as, and how the API's replies about that are read.
 *
 * The session itself is an HttpOnly cookie the browser sends; the console never
 * sees it. What it holds is the `/v1/me` answer. Like `verdict.ts`, the
 * reading is plain functions of `(status, body)` so the decisions are tested
 * without a DOM or a server.
 */

export type Role = "admin" | "editor" | "viewer";

export interface Me {
  id?: number;
  email?: string;
  name: string;
  role: Role;
  permissions: string[];
  kind: "user" | "token";
}

const ROLES: readonly string[] = ["admin", "editor", "viewer"];

const rec = (b: unknown): Record<string, unknown> =>
  b !== null && typeof b === "object" ? (b as Record<string, unknown>) : {};

const said = (b: unknown, fallback: string): string => {
  const e = rec(b).error;
  return typeof e === "string" && e.length > 0 ? e : fallback;
};

export function readMe(
  status: number,
  body: unknown,
): { me: Me } | { signedOut: true } | { error: string } {
  if (status === 401) return { signedOut: true };
  if (status !== 200) return { error: said(body, `could not read who you are (${status})`) };
  const b = rec(body);
  const { role, name, kind, permissions } = b;
  if (typeof role !== "string" || !ROLES.includes(role)) {
    return { error: `the API reported a role this console does not know: ${String(role)}` };
  }
  if (typeof name !== "string") return { error: "the API's answer about you had no name" };
  if (kind !== "user" && kind !== "token") {
    return { error: "the API's answer about you had no kind" };
  }
  if (!Array.isArray(permissions) || !permissions.every((p) => typeof p === "string")) {
    return { error: "the API's answer about you had no permissions" };
  }
  const me: Me = { name, role: role as Role, permissions: permissions as string[], kind };
  if (typeof b.id === "number") me.id = b.id;
  if (typeof b.email === "string") me.email = b.email;
  return { me };
}

export function readSetup(status: number, body: unknown): { needed: boolean } | { error: string } {
  if (status !== 200) return { error: said(body, `could not ask whether setup is needed (${status})`) };
  const needed = rec(body).needed;
  if (typeof needed !== "boolean") return { error: "the API did not say whether setup is needed" };
  return { needed };
}

export function readSignIn(
  status: number,
  body: unknown,
): { ok: true } | { refused: string } | { throttled: string } | { error: string } {
  if (status === 204) return { ok: true };
  if (status === 401) return { refused: said(body, "invalid email or password") };
  if (status === 429) return { throttled: said(body, "too many attempts, try again later") };
  return { error: said(body, `sign in failed (${status})`) };
}

/** Exact match: `model:write` is not `model:writer`. */
export function can(me: Me | null, permission: string): boolean {
  return me !== null && me.permissions.includes(permission);
}
