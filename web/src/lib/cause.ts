import type { Reading } from "../types/api";
import { statusWord, type Connection } from "./connection.ts";

/** A device that is not being read, and how many of these tags it feeds. */
export interface Cause {
  connection: Connection;
  tags: number;
}

/** The connection a reading comes from: `raw/<runtime>/<key>/…`. */
const feeds = (c: Connection, r: Reading) => r.source.startsWith(`raw/${c.runtime}/${c.key}/`);

/** The connections behind these readings, busiest first. */
export function sourcesOf(readings: Reading[], connections: Connection[]): Cause[] {
  return connections
    .map((connection) => ({ connection, tags: readings.filter((r) => feeds(connection, r)).length }))
    .filter((c) => c.tags > 0)
    .sort((a, b) => b.tags - a.tags);
}

/**
 * Why values here may be old. A tag that has gone stale says that something is
 * wrong; this says what, so nobody has to find the device from a raw topic.
 */
export function causes(readings: Reading[], connections: Connection[]): Cause[] {
  return sourcesOf(readings, connections).filter(({ connection: c }) => {
    const [tone] = statusWord(c.status.state);
    return tone === "bad" || !c.enabled || c.status.state === "no_signals";
  });
}
