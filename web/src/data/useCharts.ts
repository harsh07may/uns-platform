import { useEffect, useState } from "react";
import { refreshEvery, windowOf, type Chart, type Range } from "../lib/live";
import { lines, send, shouldRaiseGate } from "./client";

export interface Charts {
  /** By topic, all over the same window. */
  charts: Map<string, Chart>;
  from: number;
  to: number;
}

/**
 * The charts of these topics, asked for again as time passes.
 *
 * `paused` is the moment the page was stopped at, or null while it runs. What
 * was drawn last stays while the next answer is on its way, and also when it
 * does not come: `error` then says so.
 */
export function useCharts(paths: string[], range: Range, paused: number | null, onUnauthorised: () => void) {
  const [answer, setAnswer] = useState<Charts | null>(null);
  const [error, setError] = useState<string | null>(null);
  const asked = JSON.stringify([paths, range, paused]);

  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const load = async () => {
      const { from, to } = windowOf(range, paused ?? Date.now());
      const window = { from: new Date(from).toISOString(), to: new Date(to).toISOString() };
      const replies = await Promise.all(
        paths.map((topic) =>
          send<Chart>({ path: `/v1/history/chart?${new URLSearchParams({ topic, ...window })}` }),
        ),
      );
      if (!live) return;
      const charts = new Map<string, Chart>();
      let failed: string | null = null;
      replies.forEach((r, i) => {
        if (r.ok) return void charts.set(paths[i], r.data);
        if (shouldRaiseGate(r.failure)) onUnauthorised();
        failed = lines(r.failure).join(" ");
      });
      if (failed === null) setAnswer({ charts, from, to });
      setError(failed);
      // Counted from the answer, so a slow one is not asked for twice.
      const every = refreshEvery(range);
      if (every !== null && paused === null) timer = setTimeout(() => void load(), every);
    };

    void load();
    return () => {
      live = false;
      clearTimeout(timer);
    };
    // `asked` is these three by value.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [asked, onUnauthorised]);

  return { answer, error };
}
