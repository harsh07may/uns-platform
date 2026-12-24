/**
 * The one thing that talks to the control API.
 *
 * Every call goes through here so that two properties hold everywhere rather
 * than in whichever component remembered them:
 *
 * - **Credentials are attached once.** The session is an HttpOnly cookie the
 *   browser sends itself (`credentials: "same-origin"`); no component builds a
 *   header and nothing here ever sees the secret.
 * - **A refusal is read, not reported as "request failed".** The API answers
 *   every refusal with a body that says what was wrong -- `error`, and for a
 *   422 the list of `problems`, for a 409 the revision floor, and alongside an
 *   accepted write the reachability `warnings`. A console that threw that away
 *   and printed the status code would make a person open `curl` to find out
 *   what they had typed wrong, which is the whole thing this increment is for.
 *
 * `interpret` is where that reading happens and it is a pure function of
 * `(status, body)`, so the decisions are tested without a server. `send` is
 * the thin part: a fetch and a parse.
 */

/** One reachability finding, as `write::finding_json` serves it. */
export interface Warning {
  /** `gateway_not_configured`, `source_not_configured`, ... — for grouping. */
  kind: string;
  /** The sentence to show. Written by the API; never composed here. */
  message: string;
}

/** Why a call did not do what was asked. */
export interface Failure {
  status: number;
  /** The API's own sentence, or one written here when it sent none. */
  error: string;
  /** A 422's list of what is wrong with the document. Empty otherwise. */
  problems: string[];
  /** A 409's answer to "then what revision should I use?". */
  next_revision: number | null;
  /** The request was not authorised. */
  unauthorised: boolean;
  /** The request never reached the API, or its reply was not JSON. */
  unreachable: boolean;
  /**
   * The refusal's whole body, for the fields only one endpoint has.
   *
   * `error`, `problems` and `next_revision` are read above because every
   * endpoint may send them. A few send more: activation answers 409 with the
   * `warnings` naming the paths another line already publishes to, which is
   * the one thing a person needs in order to fix it. Reading those here, as
   * named fields, would be a client that grew a field per endpoint; handing
   * the body over lets the caller that knows the endpoint read its own.
   */
  body: unknown;
}

export type Result<T> =
  | { ok: true; data: T; warnings: Warning[] }
  | { ok: false; failure: Failure };

const str = (v: unknown): string | null => (typeof v === "string" && v.length > 0 ? v : null);

function asRecord(body: unknown): Record<string, unknown> {
  return body !== null && typeof body === "object" ? (body as Record<string, unknown>) : {};
}

/** The `warnings` an accepted reply carried, dropping anything malformed. */
export function warningsOf(body: unknown): Warning[] {
  const raw = asRecord(body).warnings;
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((w) => {
    const message = str(asRecord(w).message);
    if (message === null) return [];
    return [{ kind: str(asRecord(w).kind) ?? "warning", message }];
  });
}

function problemsOf(body: unknown): string[] {
  const raw = asRecord(body).problems;
  if (!Array.isArray(raw)) return [];
  return raw.filter((p): p is string => typeof p === "string");
}

/**
 * What a status and a body mean.
 *
 * `unreachable` is passed separately because the two cases a person acts on
 * differently cannot be told apart from a status: a 503 from the API means the
 * broker would not take a publish and *nothing changed*, while no reply at all
 * means the console cannot see the API and nothing is known either way.
 */
export function interpret<T>(
  status: number,
  body: unknown,
  unreachable = false,
): Result<T> {
  if (unreachable) {
    return {
      ok: false,
      failure: {
        status,
        error:
          "the control API did not answer, so nothing was sent and nothing has changed",
        problems: [],
        next_revision: null,
        unauthorised: false,
        unreachable: true,
        body,
      },
    };
  }
  if (status >= 200 && status < 300) {
    return { ok: true, data: body as T, warnings: warningsOf(body) };
  }
  const record = asRecord(body);
  const next = record.next_revision;
  return {
    ok: false,
    failure: {
      status,
      // The API writes the sentence. The fallback is for a reply with no body
      // at all, which is a bug somewhere rather than something to paraphrase.
      error: str(record.error) ?? `the control API refused this with ${status}`,
      problems: problemsOf(body),
      next_revision: typeof next === "number" ? next : null,
      unauthorised: status === 401,
      unreachable: false,
      body,
    },
  };
}

/**
 * Whether this failure means the person has been signed out.
 *
 * One function, so the condition is not written out at each call site.
 */
export function shouldRaiseGate(failure: Failure): boolean {
  return failure.unauthorised;
}

/** Everything a `Failure` has to say, as lines to show. */
export function lines(failure: Failure): string[] {
  const out = [failure.error, ...failure.problems];
  if (failure.next_revision !== null) {
    out.push(`The next revision this gateway will accept is ${failure.next_revision}.`);
  }
  return out;
}

export interface Call {
  method?: "GET" | "POST" | "PUT" | "PATCH" | "DELETE";
  path: string;
  body?: unknown;
  /** Injected in tests. Defaults to the global `fetch`. */
  fetcher?: typeof fetch;
}

/**
 * Sends one call and interprets the reply.
 *
 * The session cookie rides along on its own. A 401 reads as `unauthorised`, so
 * callers have one branch for "you are signed out".
 */
export async function send<T>({
  method = "GET",
  path,
  body,
  fetcher,
}: Call): Promise<Result<T>> {
  const headers: Record<string, string> = { accept: "application/json" };
  if (body !== undefined) headers["content-type"] = "application/json";

  let response: Response;
  try {
    response = await (fetcher ?? fetch)(path, {
      method,
      headers,
      credentials: "same-origin",
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    return interpret<T>(0, null, true);
  }

  let parsed: unknown = null;
  const text = await response.text().catch(() => "");
  if (text.length > 0) {
    try {
      parsed = JSON.parse(text);
    } catch {
      // A reply that is not JSON from an API that only speaks JSON is a proxy
      // or a crash, not a refusal anybody can act on.
      return interpret<T>(response.status, null, true);
    }
  }
  return interpret<T>(response.status, parsed);
}
