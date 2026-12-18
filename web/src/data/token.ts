/**
 * The bearer token the console writes with.
 *
 * There is no sign-in, and this file is deliberately not pretending there is.
 * The control API ships one shared token and records one actor in
 * `control_audit`; per-user identity is still ahead. So the console asks for
 * that token and keeps it for the tab, and the gate that asks says as much.
 *
 * Three decisions worth keeping:
 *
 * - **`sessionStorage`, not `localStorage`.** It dies with the tab, which is
 *   the weakest promise that is still true. A token in `localStorage` outlives
 *   the person at the keyboard on a shared control-room machine.
 * - **Never in the bundle.** A token compiled into client JavaScript is a
 *   token published to anyone who opens the page. This holds whatever the
 *   environment: the development proxy used to attach one for convenience, and
 *   stopped, so the authenticated path is the only path and is the one that
 *   gets exercised.
 * - **Storage is passed in.** Every decision here is testable without a
 *   browser, and a storage that throws -- Safari in private mode, a blocked
 *   third-party context -- must not take the console down with it.
 */

/** The slice of `Storage` this needs. Narrow so a test can pass an object. */
export interface Store {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export const KEY = "uns.control-token";

/**
 * Cleans up what somebody pasted.
 *
 * A token copied out of a `curl` line or a compose file arrives with
 * surrounding quotes, a `Bearer ` prefix, or a trailing newline, and all three
 * would be sent verbatim and refused with no hint as to why. Returns `null`
 * for anything that is not a token, so "the field is empty" and "the field has
 * a space in it" cannot both read as a token.
 */
export function clean(input: string): string | null {
  let t = input.trim();
  if (t.length === 0) return null;
  // `Bearer` only at the start, and only once: a token may legitimately
  // contain the word.
  if (/^bearer\s+/i.test(t)) t = t.replace(/^bearer\s+/i, "").trim();
  if ((t.startsWith('"') && t.endsWith('"')) || (t.startsWith("'") && t.endsWith("'"))) {
    t = t.slice(1, -1).trim();
  }
  if (t.length === 0) return null;
  // The prefix and nothing else. Legal as a token value in the abstract, and
  // in practice somebody who pasted `Bearer ` and lost the part that mattered;
  // accepting it would send `Authorization: Bearer Bearer` and be refused with
  // no hint as to why.
  if (/^bearer$/i.test(t)) return null;
  // A header value cannot hold whitespace or control characters. Refusing here
  // turns a paste that took in the next word into a visible rejection rather
  // than a request the browser refuses to send.
  if (/[\s\u0000-\u001f\u007f]/.test(t)) return null;
  return t;
}

/** The stored token, or `null`. A storage that throws reads as no token. */
export function read(store: Store | null): string | null {
  if (!store) return null;
  try {
    const raw = store.getItem(KEY);
    return raw === null ? null : clean(raw);
  } catch {
    return null;
  }
}

/**
 * Stores a token, and reports the cleaned value it stored.
 *
 * Returns `null` without storing anything when the input is not a token, so a
 * gate cannot accept an empty field. A storage that refuses to write is not a
 * failure: the token is still returned and the tab works with it held in
 * memory, because refusing to let somebody in because their browser will not
 * persist a string would be the wrong trade.
 */
export function save(store: Store | null, input: string): string | null {
  const token = clean(input);
  if (token === null) return null;
  try {
    store?.setItem(KEY, token);
  } catch {
    // Held in memory for this page instead.
  }
  return token;
}

export function clear(store: Store | null): void {
  try {
    store?.removeItem(KEY);
  } catch {
    // Nothing to do: the caller is already dropping it from memory.
  }
}

/** `sessionStorage`, or `null` where there is none to have. */
export function sessionStore(): Store | null {
  try {
    return globalThis.sessionStorage ?? null;
  } catch {
    return null;
  }
}
