import { useCallback, useRef, useState } from "react";
import { send, shouldRaiseGate, type Failure } from "./client";
import { readAnswer, requestFor, type Answer } from "../lib/discovery";
import type { SourceDraft } from "../lib/gatewayDraft";

/**
 * One browse at a time, for one source of the gateway being configured.
 *
 * One rather than one per source because a browse opens a session on a
 * person's PLC: four sources on screen must not become four sessions because
 * somebody clicked four buttons. The gateway bounds this too -- it answers a
 * fifth concurrent browse as busy -- but a console that asked for them has
 * already made the mess the gateway then has to refuse.
 *
 * `trail` is where in the address space the panel is. Empty is the root, and
 * each descent pushes the node it went into, so going back is popping rather
 * than re-browsing from the top -- and the panel can show the path rather than
 * leaving a person three folders deep with no idea where.
 */
export interface Browse {
  /** Which source in the draft this browse belongs to. */
  index: number;
  /** The folders descended into. The last one is where the answer is from. */
  trail: string[];
  /** The gateway's answer, or `null` while the first one is in flight. */
  answer: Answer | null;
  /** Why no answer: a refusal from this console, the API, or a timeout. */
  failure: Failure | null;
  /** This protocol has nothing to browse, and this says why. */
  reason: string | null;
  running: boolean;
}

export interface Discovery {
  browse: Browse | null;
  /** Start at the root of a source's address space. */
  start: (index: number, gateway: string, source: SourceDraft) => void;
  /** Descend into a folder. */
  into: (gateway: string, source: SourceDraft, address: string) => void;
  /** Back out of the folder currently open. */
  back: (gateway: string, source: SourceDraft) => void;
  close: () => void;
}

export function useDiscovery(token: string | null, onUnauthorised: () => void): Discovery {
  const [browse, setState] = useState<Browse | null>(null);
  // Mirrored, because `into` and `back` need the trail they are moving along
  // and a state updater is not the place to start a request from: React may
  // call an updater twice, and the second call would open a second session on
  // somebody's PLC.
  const current = useRef<Browse | null>(null);
  const setBrowse = useCallback((next: Browse | null | ((b: Browse | null) => Browse | null)) => {
    setState((b) => {
      const value = typeof next === "function" ? next(b) : next;
      current.current = value;
      return value;
    });
  }, []);

  const run = useCallback(
    (index: number, gateway: string, source: SourceDraft, trail: string[]) => {
      const path = trail.length > 0 ? trail[trail.length - 1] : undefined;
      const built = requestFor(source, path);
      if ("reason" in built) {
        setBrowse({
          index,
          trail,
          answer: null,
          failure: null,
          reason: built.reason,
          running: false,
        });
        return;
      }
      // The previous answer is kept on screen while the next is in flight, so
      // descending into a folder does not blank the panel and jump the page.
      setBrowse((b) => ({
        index,
        trail,
        answer: b !== null && b.index === index ? b.answer : null,
        failure: null,
        reason: null,
        running: true,
      }));
      void (async () => {
        const result = await send<unknown>({
          method: "POST",
          path: `/v1/gateways/${encodeURIComponent(gateway)}/discover`,
          token,
          body: built.body,
        });
        if (!result.ok) {
          if (shouldRaiseGate(result.failure)) onUnauthorised();
          setBrowse((b) =>
            b === null || b.index !== index
              ? b
              : { ...b, failure: result.failure, reason: null, running: false },
          );
          return;
        }
        const answer = readAnswer(result.data);
        setBrowse((b) =>
          b === null || b.index !== index
            ? b
            : { ...b, answer, failure: null, reason: null, running: false },
        );
      })();
    },
    [token, onUnauthorised, setBrowse],
  );

  const start = useCallback(
    (index: number, gateway: string, source: SourceDraft) => run(index, gateway, source, []),
    [run],
  );

  const into = useCallback(
    (gateway: string, source: SourceDraft, address: string) => {
      const b = current.current;
      if (b !== null) run(b.index, gateway, source, [...b.trail, address]);
    },
    [run],
  );

  const back = useCallback(
    (gateway: string, source: SourceDraft) => {
      const b = current.current;
      if (b !== null) run(b.index, gateway, source, b.trail.slice(0, -1));
    },
    [run],
  );

  const close = useCallback(() => setBrowse(null), [setBrowse]);

  return { browse, start, into, back, close };
}
