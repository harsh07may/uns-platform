import type { Warning } from "./client";

/**
 * Reading what the control API said about a model document.
 *
 * Three endpoints answer with the same two lists -- `warnings` for findings
 * that stop nothing, `refusals` for findings that would stop an activation --
 * and they answer with them under those names whether the status is 200, 201
 * or 409. Getting the key wrong is silent: the screen shows an empty list and
 * reads as "nothing to report" on the one call that refused. So the keys are
 * read here, in a module a test can reach, rather than in the hook.
 */
export interface Verdict {
  /** The document is one the engine would load. */
  valid: boolean;
  /** What is wrong with it, in the API's own sentences. */
  problems: string[];
  /** Findings that do not stop anything. */
  warnings: Warning[];
  /** Findings that would stop an activation. */
  refusals: Warning[];
}

/**
 * What to do about a line that was asked to start.
 *
 * `stop` is what the engine or another line will not have. `ask` is what it
 * will have and somebody may not want, such as a signal nothing collects.
 */
export function nextStep(v: Verdict, anyway: boolean): "go" | "ask" | "stop" {
  if (!v.valid || v.refusals.length > 0) return "stop";
  return v.warnings.length > 0 && !anyway ? "ask" : "go";
}

/** A write refused because the name was taken, which only needs another. */
export function isTaken(status: number, body: unknown): boolean {
  const b = body as Record<string, unknown> | null;
  return status === 409 && typeof b?.revision === "string" && typeof b?.state === "string";
}

/** The findings under one key of a reply, ignoring anything malformed. */
export function findingsIn(body: unknown, key: "warnings" | "refusals"): Warning[] {
  const raw = (body as Record<string, unknown> | null)?.[key];
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((w) => {
    const r = w as Record<string, unknown>;
    const message = typeof r.message === "string" ? r.message : null;
    // A finding with no sentence is not showable. The API writes the
    // sentence; this never composes one from the kind.
    if (message === null) return [];
    return [{ kind: typeof r.kind === "string" ? r.kind : "warning", message }];
  });
}

export function problemsIn(body: unknown): string[] {
  const raw = (body as Record<string, unknown> | null)?.problems;
  if (!Array.isArray(raw)) return [];
  return raw.filter((p): p is string => typeof p === "string");
}

/** What `POST /v1/lines:validate` answered. */
export function verdictOf(body: unknown): Verdict {
  const d = body as Record<string, unknown> | null;
  return {
    valid: d?.valid === true,
    problems: problemsIn(body),
    warnings: findingsIn(body, "warnings"),
    refusals: findingsIn(body, "refusals"),
  };
}

/**
 * What a 201 from `POST /v1/lines/revisions` answered.
 *
 * A write that happened is by definition of a document the API would load, so
 * `valid` is settled by the status rather than by a field the reply does not
 * carry. It reports the same reachability a validate would have, refusals
 * included, which is why the screen can offer activation without asking
 * again.
 */
export function verdictOfWrite(body: unknown): Verdict {
  return {
    valid: true,
    problems: [],
    warnings: findingsIn(body, "warnings"),
    refusals: findingsIn(body, "refusals"),
  };
}

/**
 * What a refused activation leaves on screen.
 *
 * The 409 names the collisions that stopped it. Keeping the previous
 * verdict's `valid` and `problems` is deliberate: the document did not become
 * invalid by being refused, and saying so would send somebody editing
 * attributes that are fine.
 */
export function verdictAfterRefusal(previous: Verdict | null, body: unknown): Verdict | null {
  const refusals = findingsIn(body, "refusals");
  const warnings = findingsIn(body, "warnings");
  if (refusals.length === 0 && warnings.length === 0) return previous;
  return {
    valid: previous?.valid ?? true,
    problems: previous?.problems ?? [],
    warnings: warnings.length > 0 ? warnings : (previous?.warnings ?? []),
    refusals,
  };
}
