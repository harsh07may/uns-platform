/** How long readings are kept: what the API says about it, and what somebody
 *  asks for. Plain functions, so they are tested without a page. */
import { when } from "../lib/when.ts";

export interface Storage {
  /** `null` keeps them for good. */
  keep_days: number | null;
  /** The start of the oldest day there is, or `null` with nothing stored. */
  oldest: string | null;
  bytes: number;
}

export function readStorage(body: unknown): Storage | null {
  if (body === null || typeof body !== "object") return null;
  const { keep_days, oldest, bytes } = body as Record<string, unknown>;
  // Not reported is not the same as "for good", which is said with `null`.
  if (keep_days !== null && typeof keep_days !== "number") return null;
  if (oldest !== null && typeof oldest !== "string") return null;
  if (typeof bytes !== "number") return null;
  return { keep_days, oldest, bytes };
}

export function kept(days: number | null): string {
  if (days === null) return "for good";
  return `for ${days} days`;
}

export function size(bytes: number): string {
  const units = ["kB", "MB", "GB", "TB"];
  let n = bytes / 1000;
  let i = 0;
  while (n >= 1000 && i < units.length - 1) {
    n /= 1000;
    i += 1;
  }
  return `${n < 10 ? n.toFixed(1) : Math.round(n)} ${units[i]}`;
}

/** What the form asks for. The API decides whether it is allowed. */
export function asked(forGood: boolean, days: string): { keep_days: number | null } | { error: string } {
  if (forGood) return { keep_days: null };
  if (!/^\d+$/.test(days.trim())) return { error: "give a whole number of days" };
  return { keep_days: Number(days) };
}

/** What saving would delete, when that is why it was refused. */
export function wouldDelete(status: number, body: unknown): string | null {
  if (status !== 409 || body === null || typeof body !== "object") return null;
  const to = ((body as Record<string, unknown>).deletes as { to?: unknown } | undefined)?.to;
  if (typeof to !== "string") return null;
  return `This deletes every reading from before ${when(to)}. It cannot be undone. The hourly summaries stay.`;
}
