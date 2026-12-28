/**
 * What `GET /v1/runtimes` means, turned into something a screen can show.
 *
 * Three facts per runtime are deliberately not reduced to one by the API, and
 * are not reduced to one here either: what was asked for (`desired_revision`),
 * what the runtime says it is doing (`reported`), and whether it is answering
 * at all (`health`). The case that matters most is the one where the first two
 * agree and the runtime is still not collecting -- a rejected revision is
 * reported *as* that revision -- so a console that compared the two numbers
 * would call it in step and say nothing.
 *
 * The sentences come from the API, which writes them per runtime; only the
 * word for the column and the order of precedence are decided here, because
 * they are what a test can reach and what an operator reads first.
 */

export interface Reported {
  revision: number | null;
  /** `applied`, `rejected` or `failed`, or something a later runtime sends. */
  status: string | null;
  ts: string | null;
  error: string | null;
}

export interface Health {
  status: string | null;
  ts: string | null;
  /**
   * Whether that health message is inside the freshness horizon. `false` means
   * a retained message older than the horizon, which is a runtime nobody has
   * heard from rather than a runtime that is up.
   */
  current: boolean | null;
}

export interface Runtime {
  id: string;
  desired_revision: number | null;
  /** The revision the runtime's health says it is running, where it says. */
  running_revision: number | null;
  reported: Reported | null;
  health: Health | null;
  in_step: boolean;
  /** The API's own sentences about the disagreement. Empty when in step. */
  detail: string[];
}

export interface RuntimesReply {
  runtimes: Runtime[];
  note: string | null;
}

export type Verdict =
  /** In step, and answering. */
  | "running"
  /** The runtime refused the configuration outright. */
  | "rejected"
  /** Valid, and the runtime could not apply it. */
  | "failed"
  /** Applied something below the revision that is waiting. */
  | "behind"
  /** Configured, and has never reported on any configuration. */
  | "silent"
  /** Reporting on a configuration that is not on the broker. */
  | "unconfigured"
  /** In step, and not heard from inside the freshness horizon. */
  | "offline"
  /** Reporting a status this console does not know. */
  | "unknown";

export interface Row extends Runtime {
  verdict: Verdict;
  /** Why, in sentences: the API's where it wrote them, ours only where not. */
  reason: string[];
  attention: boolean;
}

const alive = (health: Health | null): boolean => health !== null && health.current !== false;

/**
 * One runtime's verdict.
 *
 * The order is what to do about it, not what is easiest to compute. A refusal
 * outranks being offline because a refusal is a specific thing to fix and it
 * stays true while the runtime is away; being offline outranks running
 * because a runtime nobody has heard from is not running, whatever its last
 * retained report said.
 */
export function verdictOf(runtime: Runtime): Row {
  const status = runtime.reported?.status ?? null;
  const row = (verdict: Verdict, ours: string[] = []): Row => ({
    ...runtime,
    verdict,
    reason: runtime.detail.length > 0 ? runtime.detail : ours,
    attention: verdict !== "running",
  });

  if (status === "rejected") return row("rejected");
  if (status === "failed") return row("failed");
  if (runtime.desired_revision === null && runtime.reported !== null) return row("unconfigured");
  if (runtime.desired_revision !== null && runtime.reported === null) return row("silent");
  if (status !== null && status !== "applied") {
    return row("unknown", [
      `the runtime reports status ${status}, which this console does not know; it may not be collecting what was asked for`,
    ]);
  }
  if (!runtime.in_step) return row("behind");
  if (!alive(runtime.health)) {
    return row("offline", [
      "the runtime has not published health inside the freshness horizon, so this is what it last said rather than what it is doing now",
    ]);
  }
  return row("running");
}

export interface View {
  rows: Row[];
  /** How many want attention. Zero is the thing to be able to see at a glance. */
  attention: number;
  note: string | null;
}

export function view(reply: RuntimesReply): View {
  const rows = reply.runtimes.map(verdictOf);
  return { rows, attention: rows.filter((r) => r.attention).length, note: reply.note };
}
