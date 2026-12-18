import { useCallback, useRef, useState } from "react";
import { send, shouldRaiseGate } from "./client";

/**
 * The gateway configurations the console has read, kept by gateway id.
 *
 * The model editor turns the tags a gateway collects into a model's
 * attributes, and those tags live in `config/<gw>/desired`, which the control
 * API serves at `GET /v1/gateways/{id}/config`. One per gateway and read on
 * demand rather than all at once: a plant has more gateways than a person
 * models in one sitting.
 *
 * A gateway with nothing retained reads as `{}` rather than as an error. It
 * is not a failure -- it is a gateway nobody has configured, which has no
 * tags to offer, and the editor says so in those words.
 */
export interface GatewayConfigs {
  /** By gateway id. Absent means not read yet; `{}` means nothing retained. */
  configs: Record<string, unknown>;
  need: (gatewayId: string) => void;
}

export function useGatewayConfigs(
  token: string | null,
  onUnauthorised: () => void,
): GatewayConfigs {
  const [configs, setConfigs] = useState<Record<string, unknown>>({});
  // Which reads are in flight, so a select fired twice does not ask twice.
  // A ref rather than state: nothing on screen depends on it, and starting a
  // request from inside a state updater would start two of them, because
  // React may call an updater twice.
  const asking = useRef<Set<string>>(new Set());

  const need = useCallback(
    (gatewayId: string) => {
      if (gatewayId.length === 0 || asking.current.has(gatewayId)) return;
      asking.current.add(gatewayId);
      void (async () => {
        const result = await send<{ desired?: unknown }>({
          path: `/v1/gateways/${encodeURIComponent(gatewayId)}/config`,
          token,
        });
        asking.current.delete(gatewayId);
        if (!result.ok) {
          if (shouldRaiseGate(result.failure)) onUnauthorised();
          // A 404 is a gateway with nothing retained. Recording it as an
          // empty configuration is the truth and stops the editor asking
          // again on every render; any other failure is left unrecorded so
          // choosing the gateway again retries.
          if (result.failure.status === 404) {
            setConfigs((c) => ({ ...c, [gatewayId]: {} }));
          }
          return;
        }
        setConfigs((c) => ({ ...c, [gatewayId]: result.data.desired ?? {} }));
      })();
    },
    [token, onUnauthorised],
  );

  return { configs, need };
}
