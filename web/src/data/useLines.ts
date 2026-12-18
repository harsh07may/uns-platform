import { useCallback, useEffect, useState } from "react";
import { send, shouldRaiseGate, type Failure } from "./client";
import { view, type LinesReply, type View } from "../lib/lines";

export interface LinesState {
  view: View | null;
  failure: Failure | null;
  /** Fetch again now, for after an activation. */
  reload: () => void;
}

const EMPTY: LinesReply = {
  engine: { revisions: null, why: null, unaccounted: null },
  lines: [],
};

/**
 * `GET /v1/lines`: every line, with what it is configured to run against what
 * the engine says it is running.
 *
 * No fixture fallback, unlike the overview. The overview falls back so the
 * console renders with nothing else running, and says on the page that the
 * numbers are invented. This answers a question about agreement between two
 * services, and an invented answer to that is worse than no answer: somebody
 * would read "in step" off a screen that had never spoken to either one.
 */
export function useLines(
  token: string | null,
  onUnauthorised: () => void,
  pollMs = 5000,
): LinesState {
  const [state, setState] = useState<{ view: View | null; failure: Failure | null }>({
    view: null,
    failure: null,
  });
  const [nonce, setNonce] = useState(0);
  const reload = useCallback(() => setNonce((n) => n + 1), []);

  useEffect(() => {
    let live = true;
    const load = async () => {
      const result = await send<LinesReply>({ path: "/v1/lines", token });
      if (!live) return;
      if (result.ok) {
        // A reply missing `lines` is a reply from something that is not this
        // API; rendering it as zero lines would read as "no models".
        setState({
          view: view({ ...EMPTY, ...result.data }),
          failure: null,
        });
        return;
      }
      if (shouldRaiseGate(result.failure)) onUnauthorised();
      setState((s) => ({ view: s.view, failure: result.failure }));
    };
    void load();
    const timer = setInterval(() => void load(), pollMs);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [token, onUnauthorised, pollMs, nonce]);

  return { ...state, reload };
}
