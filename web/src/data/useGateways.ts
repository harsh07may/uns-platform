import { useCallback, useEffect, useState } from "react";
import { send, shouldRaiseGate, type Failure } from "./client";
import { view, type GatewaysReply, type View } from "../lib/gateways";

export interface GatewaysState {
  view: View | null;
  failure: Failure | null;
  /** Fetch again now, for after a publish. */
  reload: () => void;
}

const EMPTY: GatewaysReply = { gateways: [], note: null };

/**
 * `GET /v1/gateways`: every gateway the broker retains anything for.
 *
 * No fixture fallback, for the reason `useLines` gives: this answers a
 * question about agreement between a published configuration and a running
 * device, and an invented answer to that would put "in step" on a screen that
 * had never spoken to either.
 *
 * It keeps polling while the form is open. A gateway that applies a
 * configuration answers within a second or two, and the thing a person wants
 * to see after pressing publish is the gateway picking it up -- which a view
 * that only refreshed on demand would make them ask for.
 */
export function useGateways(
  token: string | null,
  onUnauthorised: () => void,
  pollMs = 5000,
): GatewaysState {
  const [state, setState] = useState<{ view: View | null; failure: Failure | null }>({
    view: null,
    failure: null,
  });
  const [nonce, setNonce] = useState(0);
  const reload = useCallback(() => setNonce((n) => n + 1), []);

  useEffect(() => {
    let live = true;
    const load = async () => {
      const result = await send<GatewaysReply>({ path: "/v1/gateways", token });
      if (!live) return;
      if (result.ok) {
        setState({ view: view({ ...EMPTY, ...result.data }), failure: null });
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
