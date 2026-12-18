/**
 * What `GET /v1/gateways` means, turned into something a screen can show.
 *
 * Three facts per gateway are deliberately not reduced to one by the API, and
 * are not reduced to one here either: what was asked for (`desired_revision`),
 * what the gateway says it is doing (`reported`), and whether it is answering
 * at all (`health`). The case that matters most is the one where the first two
 * agree and the gateway is still not collecting -- a rejected revision is
 * reported *as* that revision -- so a console that compared the two numbers
 * would call it in step and say nothing.
 *
 * The sentences come from the API, which writes them per gateway; only the
 * word for the column and the order of precedence are decided here, because
 * they are what a test can reach and what an operator reads first.
 */

export interface Reported {
  revision: number | null;
  /** `applied`, `rejected` or `failed`, or something a later gateway sends. */
  status: string | null;
  ts: string | null;
  error: string | null;
}

export interface Health {
  status: string | null;
  ts: string | null;
  /**
   * Whether that health message is inside the freshness horizon. `false` means
   * a retained message older than the horizon, which is a gateway nobody has
   * heard from rather than a gateway that is up.
   */
  current: boolean | null;
}

export interface Gateway {
  gateway_id: string;
  desired_revision: number | null;
  /** The revision the gateway's health says it is running, where it says. */
  running_revision: number | null;
  /** The lowest revision a `PUT` will accept. Typed by nobody. */
  next_revision: number | null;
  reported: Reported | null;
  health: Health | null;
  in_step: boolean;
  /** The API's own sentences about the disagreement. Empty when in step. */
  detail: string[];
}

export interface GatewaysReply {
  gateways: Gateway[];
  note: string | null;
}

export type Verdict =
  /** In step, and answering. */
  | "running"
  /** The gateway refused the configuration outright. */
  | "rejected"
  /** Valid, and the gateway could not apply it. */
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

export interface Row extends Gateway {
  verdict: Verdict;
  /** Why, in sentences: the API's where it wrote them, ours only where not. */
  reason: string[];
  attention: boolean;
}

const alive = (health: Health | null): boolean => health !== null && health.current !== false;

/**
 * One gateway's verdict.
 *
 * The order is what to do about it, not what is easiest to compute. A refusal
 * outranks being offline because a refusal is a specific thing to fix and it
 * stays true while the gateway is away; being offline outranks running
 * because a gateway nobody has heard from is not running, whatever its last
 * retained report said.
 */
export function verdictOf(gateway: Gateway): Row {
  const status = gateway.reported?.status ?? null;
  const row = (verdict: Verdict, ours: string[] = []): Row => ({
    ...gateway,
    verdict,
    reason: gateway.detail.length > 0 ? gateway.detail : ours,
    attention: verdict !== "running",
  });

  if (status === "rejected") return row("rejected");
  if (status === "failed") return row("failed");
  if (gateway.desired_revision === null && gateway.reported !== null) return row("unconfigured");
  if (gateway.desired_revision !== null && gateway.reported === null) return row("silent");
  if (status !== null && status !== "applied") {
    return row("unknown", [
      `the gateway reports status ${status}, which this console does not know; it may not be collecting what was asked for`,
    ]);
  }
  if (!gateway.in_step) return row("behind");
  if (!alive(gateway.health)) {
    return row("offline", [
      "the gateway has not published health inside the freshness horizon, so this is what it last said rather than what it is doing now",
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

export function view(reply: GatewaysReply): View {
  const rows = reply.gateways.map(verdictOf);
  return { rows, attention: rows.filter((r) => r.attention).length, note: reply.note };
}

/**
 * The revision a `PUT` for this gateway should carry.
 *
 * From the API rather than from the document: `next_revision` accounts for a
 * gateway whose health reports a revision higher than anything retained, which
 * is the case where the obvious answer -- one more than what is published --
 * is published and then ignored in silence.
 */
export function nextRevision(gateway: Gateway | null): number {
  return gateway?.next_revision ?? 1;
}

/** What became of a revision this console published. */
export type Landing =
  /** Published, and the gateway has not reported on it. */
  | "waiting"
  /** The gateway is running it. */
  | "applied"
  /** The gateway refused it. */
  | "rejected"
  /** Valid, and the gateway could not apply it. */
  | "failed"
  /** The gateway has moved past it: somebody published a higher revision. */
  | "superseded";

/**
 * Whether the revision just published has landed.
 *
 * `202 Accepted` means the broker took a retained message, which is not the
 * same event as a gateway running it, and the API says so in its own reply
 * ("not yet: poll this gateway for the revision it reports"). Without this the
 * console would show a green tick for a configuration that was about to be
 * rejected, which is the specific lie the three-field reply exists to prevent.
 */
export function landed(revision: number, gateway: Gateway | null): Landing {
  const reported = gateway?.reported ?? null;
  if (reported === null || reported.revision === null) return "waiting";
  if (reported.revision > revision) return "superseded";
  if (reported.revision < revision) return "waiting";
  if (reported.status === "rejected") return "rejected";
  if (reported.status === "failed") return "failed";
  if (reported.status === "applied") return "applied";
  // A status this build does not know, on the right revision: not an
  // acceptance, and the row's own verdict says the rest.
  return "waiting";
}
