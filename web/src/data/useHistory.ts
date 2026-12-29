import { useEffect, useState } from "react";
import type { Quality, Reading } from "../types/api";
import type { Origin } from "./useOverview";
import { send, shouldRaiseGate } from "./client";
import { rawFixture } from "./fixture.generated";
import { invent } from "./invent";

/**
 * The states each enumerated tag can take, lifted from the model's own
 * `enum_to_text` and `bit_to_state` specs by scripts/make-fixtures.mjs.
 *
 * Only the fixture fallback reads this. Inventing state names would put words
 * on the screen that no model declares; these are the model's own words.
 */
const exampleStates = (rawFixture as unknown as { example_states?: Record<string, string[]> })
  .example_states ?? {};

/** One stored sample, as `GET /v1/history` serves it. */
export interface Point {
  ts: string;
  value: Reading["value"];
  /**
   * The same word the overview serves. The service maps the stored 0/1/2 and
   * the console never sees a code: two places deciding what "stale" means is
   * two places to disagree.
   */
  quality: Quality;
  seq: number | null;
  /** What it was stored with. `null` when the line gave none, and for
   *  everything stored before units were. */
  unit: string | null;
}

export interface History {
  topic: string;
  from: string;
  to: string;
  /** The service hit its row limit, so the window starts later than asked. */
  truncated: boolean;
  points: Point[];
  origin: Origin;
  /** Set when the request failed for a reason worth showing. */
  error: string | null;
}

/** The windows offered. Short ones first: a console is opened because
 *  something is happening now. */
export const WINDOWS: { label: string; seconds: number }[] = [
  { label: "5 min", seconds: 300 },
  { label: "1 hour", seconds: 3600 },
  { label: "6 hours", seconds: 21_600 },
  { label: "24 hours", seconds: 86_400 },
];

/**
 * History for one UNS path.
 *
 * `reading` is the row the person clicked: it supplies the current value, which
 * the fixture fallback walks backwards from so the chart's last point and the
 * table's number are the same number. With the API answering it is unused.
 */
export function useHistory(
  path: string | null,
  reading: Reading | null,
  seconds: number,
  onUnauthorised: () => void,
): History | null {
  const [history, setHistory] = useState<History | null>(null);

  useEffect(() => {
    if (!path || !reading) {
      setHistory(null);
      return;
    }
    let live = true;

    const load = async () => {
      const to = new Date();
      const from = new Date(to.getTime() - seconds * 1000);
      const query = new URLSearchParams({
        topic: path,
        from: from.toISOString(),
        to: to.toISOString(),
      });
      const result = await send<Omit<History, "origin" | "error">>({
        path: `/v1/history?${query}`,
      });
      if (!live) return;
      if (result.ok) {
        setHistory({ ...result.data, origin: "api", error: null });
      } else {
        if (shouldRaiseGate(result.failure)) onUnauthorised();
        setHistory({
          topic: path,
          from: from.toISOString(),
          to: to.toISOString(),
          truncated: false,
          points: invent(path, reading, seconds, exampleStates[path]),
          origin: "fixture",
          error: null,
        });
      }
    };

    void load();
    // Slower than the overview's poll: a chart redrawing twice a second is
    // harder to read than one that holds still, and the window is minutes
    // wide.
    const timer = setInterval(() => void load(), 5000);
    return () => {
      live = false;
      clearInterval(timer);
    };
    // reading.value is deliberately not a dependency: it changes on every
    // poll and would refetch the window each time.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [path, seconds, onUnauthorised]);

  return history;
}
