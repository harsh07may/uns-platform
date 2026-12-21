/**
 * Reading the admin replies: people, tokens, the audit trail.
 *
 * Plain functions of `(status, body)` like `verdict.ts`, so what a refusal
 * looks like on screen is decided where a test can reach it.
 */
import type { Role } from "./session";

export interface User {
  id: number;
  email: string;
  name: string;
  role: Role;
  disabled: boolean;
  created_at: string;
  last_sign_in: string | null;
}

export interface ApiToken {
  id: number;
  name: string;
  role: Role;
  created_by: string;
  created_at: string;
  last_used: string | null;
  revoked: boolean;
}

export interface AuditEntry {
  id: number;
  at: string;
  actor: string;
  action: string;
  subject: string;
  outcome: string;
  detail: string;
}

const rec = (b: unknown): Record<string, unknown> =>
  b !== null && typeof b === "object" ? (b as Record<string, unknown>) : {};

const said = (b: unknown, fallback: string): string => {
  const e = rec(b).error;
  return typeof e === "string" && e.length > 0 ? e : fallback;
};

const ROLES = ["admin", "editor", "viewer"];
const isRole = (v: unknown): v is Role => typeof v === "string" && ROLES.includes(v);
const optStr = (v: unknown): string | null => (typeof v === "string" ? v : null);

function toUser(v: unknown): User | null {
  const r = rec(v);
  if (typeof r.id !== "number" || typeof r.email !== "string" || typeof r.name !== "string") return null;
  if (!isRole(r.role)) return null;
  return {
    id: r.id,
    email: r.email,
    name: r.name,
    role: r.role,
    disabled: r.disabled === true,
    created_at: optStr(r.created_at) ?? "",
    last_sign_in: optStr(r.last_sign_in),
  };
}

function toToken(v: unknown): ApiToken | null {
  const r = rec(v);
  if (typeof r.id !== "number" || typeof r.name !== "string" || !isRole(r.role)) return null;
  return {
    id: r.id,
    name: r.name,
    role: r.role,
    created_by: optStr(r.created_by) ?? "",
    created_at: optStr(r.created_at) ?? "",
    last_used: optStr(r.last_used),
    revoked: r.revoked === true,
  };
}

function toEntry(v: unknown): AuditEntry | null {
  const r = rec(v);
  if (typeof r.id !== "number" || typeof r.action !== "string") return null;
  return {
    id: r.id,
    at: optStr(r.at) ?? "",
    actor: optStr(r.actor) ?? "",
    action: r.action,
    subject: optStr(r.subject) ?? "",
    outcome: optStr(r.outcome) ?? "",
    detail: optStr(r.detail) ?? "",
  };
}

function list<T>(
  status: number,
  body: unknown,
  key: string,
  one: (v: unknown) => T | null,
): { items: T[] } | { error: string } {
  if (status !== 200) return { error: said(body, `the API refused this with ${status}`) };
  const raw = rec(body)[key];
  if (!Array.isArray(raw)) return { error: `the API's reply had no ${key}` };
  const items = raw.map(one);
  if (items.some((i) => i === null)) return { error: `the API's reply had a malformed entry in ${key}` };
  return { items: items as T[] };
}

export function readUsers(status: number, body: unknown): { users: User[] } | { error: string } {
  const r = list(status, body, "users", toUser);
  return "error" in r ? r : { users: r.items };
}

export function readTokens(status: number, body: unknown): { tokens: ApiToken[] } | { error: string } {
  const r = list(status, body, "tokens", toToken);
  return "error" in r ? r : { tokens: r.items };
}

/** In the API's order, newest first. Never re-sorted here. */
export function readAudit(status: number, body: unknown): { entries: AuditEntry[] } | { error: string } {
  const r = list(status, body, "entries", toEntry);
  return "error" in r ? r : { entries: r.items };
}

export function readUserWrite(
  status: number,
  body: unknown,
): { user: User } | { conflict: string } | { error: string } {
  if (status === 409) return { conflict: said(body, "that conflicts with the current state") };
  if (status !== 200 && status !== 201) return { error: said(body, `the API refused this with ${status}`) };
  const user = toUser(body);
  return user ? { user } : { error: "the API's reply was not a user" };
}

export function readTokenCreated(
  status: number,
  body: unknown,
): { secret: string; token: ApiToken } | { error: string } {
  if (status !== 201) return { error: said(body, `the API refused this with ${status}`) };
  const secret = rec(body).token;
  if (typeof secret !== "string" || secret.length === 0) {
    return { error: "the API created a token but did not send its secret" };
  }
  const token = toToken(body);
  return token ? { secret, token } : { error: "the API's reply was not a token" };
}

/** A password change. 403 here is a wrong current password, not a missing permission. */
export function readPasswordSet(
  status: number,
  body: unknown,
): { ok: true } | { wrongCurrent: string } | { invalid: string } | { error: string } {
  if (status === 204) return { ok: true };
  if (status === 403) return { wrongCurrent: said(body, "the current password is not right") };
  if (status === 400) return { invalid: said(body, "that password is not acceptable") };
  return { error: said(body, `the API refused this with ${status}`) };
}
