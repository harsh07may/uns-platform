/**
 * What `GET /v1/lines` means, turned into something a screen can show.
 *
 * The reply carries two facts per line that are easy to confuse: `active` is
 * what somebody configured, and `running` is what the modelling engine says it
 * has actually loaded. They are allowed to differ, and when they do it is not
 * an error -- the engine takes a few seconds to notice an activation, and it
 * refuses a revision it cannot run.
 * A console that showed only `active` would be the thing the API was changed
 * to stop.
 *
 * The verdict is a word, because an operator reads a column before they read a
 * sentence, and a sentence, because the word alone does not say what to do.
 * Both are decided here rather than in the component: this is where a test can
 * reach them.
 */

/** One stored revision of a line, as the reply lists it. */
export interface Revision {
  revision: string;
  state: string;
  created_at: string;
  activated_at: string | null;
  created_by: string | null;
}

/** What to expect of a line whose activation has not taken effect yet. */
const SOON = "it takes a few seconds; if it stays like this, the engine's log says why it was refused";

export interface Line {
  root: string;
  /** The revision the database calls active, or `null` for none. */
  active: string | null;
  /**
   * The revisions of *this* line the engine reports running. `null` -- never
   * `[]` -- when the engine has not said: an engine running nothing and an
   * engine that has not answered are different problems with different people
   * to call.
   */
  running: string[] | null;
  in_step: boolean | null;
  revisions: Revision[];
}

export interface Engine {
  /** Everything the engine reports running, across lines. */
  revisions: string[] | null;
  /** Why there is no list, when there is none. The API writes this sentence. */
  why: string | null;
  /** Revisions the engine runs that no line claims at all. */
  unaccounted: string[] | null;
}

export interface LinesReply {
  engine: Engine;
  lines: Line[];
}

export type Verdict =
  /** Configured and running the same revision. */
  | "running"
  /** No active revision and nothing running: a line both sides have let go. */
  | "retired"
  /** Stored and never started. */
  | "not started"
  /** Active, and the engine is running nothing for it. */
  | "not running"
  /** Active, and the engine is running a different revision of this line. */
  | "behind"
  /** Not active, and the engine is running one of its revisions anyway. */
  | "unclaimed"
  /** The engine reports more than one revision of one line. */
  | "conflict"
  /** The engine has not said. */
  | "unknown";

export interface Row extends Line {
  verdict: Verdict;
  /** What the verdict means, and what it implies for what to do next. */
  detail: string;
  /** Worth drawing attention to: configured and running disagree. */
  attention: boolean;
}

const list = (xs: string[]): string =>
  xs.length === 1 ? xs[0] : `${xs.slice(0, -1).join(", ")} and ${xs[xs.length - 1]}`;

/**
 * One line's verdict.
 *
 * `in_step` from the API is not re-derived here -- it is the server's answer
 * and two places deciding it is two places to disagree -- but it does not say
 * *how* the two differ, and the four ways they can differ are four different
 * things to do.
 */
export function verdictOf(line: Line, engine: Engine): Row {
  const { active, running } = line;
  if (running === null) {
    return {
      ...line,
      verdict: "unknown",
      detail:
        engine.why ??
        "the engine has not said which revisions it is running, so what is active here may not be what is running",
      attention: false,
    };
  }
  if (running.length > 1) {
    return {
      ...line,
      verdict: "conflict",
      detail: `the engine reports ${list(running)} running at once for this line, which would have two models publishing to the same topics`,
      attention: true,
    };
  }
  if (active === null) {
    if (running.length === 0 && line.revisions.length > 0 && line.revisions.every((r) => r.state === "draft")) {
      return { ...line, verdict: "not started", detail: "it is saved and has never been started", attention: false };
    }
    return running.length === 0
      ? {
          ...line,
          verdict: "retired",
          detail: "no revision is active and the engine is running none: this line is not collecting",
          attention: false,
        }
      : {
          ...line,
          verdict: "unclaimed",
          detail: `the engine is still running ${running[0]}, which is no longer active here; it should stop within a few seconds`,
          attention: true,
        };
  }
  if (running.length === 0) {
    return {
      ...line,
      verdict: "not running",
      detail: `${active} is active and the engine is running nothing for this line; ${SOON}`,
      attention: true,
    };
  }
  if (running[0] === active) {
    return {
      ...line,
      verdict: "running",
      detail: `the engine is running ${active}, which is what is active`,
      attention: false,
    };
  }
  return {
    ...line,
    verdict: "behind",
    detail: `${active} is active but the engine is still running ${running[0]}; ${SOON}`,
    attention: true,
  };
}

export interface View {
  rows: Row[];
  /** How many rows want attention. Zero is the thing to be able to see. */
  attention: number;
  /** Whether the engine answered the question at all. */
  reporting: boolean;
  /** Revisions running that no line claims. Always a list, possibly empty. */
  unaccounted: string[];
}

export function view(reply: LinesReply): View {
  const rows = reply.lines.map((l) => verdictOf(l, reply.engine));
  return {
    rows,
    attention: rows.filter((r) => r.attention).length,
    reporting: reply.engine.revisions !== null,
    unaccounted: reply.engine.unaccounted ?? [],
  };
}
