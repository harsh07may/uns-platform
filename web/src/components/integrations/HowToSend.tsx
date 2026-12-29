import type { Problems } from "../../lib/connection";
import type { DestinationKind, RouteDraft } from "../../lib/integration";
import { Folded } from "../Folded";

/** What has a default that suits most. */
export function HowToSend({ draft: d, change, kind, problems }: {
  draft: RouteDraft;
  change: (d: RouteDraft) => void;
  kind: DestinationKind;
  problems: Problems;
}) {
  return (
    <Folded title="Advanced" needed={problems.batch !== undefined || problems.seconds !== undefined}>
      <div className="step">
        <div className="step__pair">
          <label className="door__field">
            Values to send together, at most
            <input inputMode="numeric" value={d.batch} onChange={(e) => change({ ...d, batch: e.target.value })} />
            {problems.batch ? <span className="field__problem">{problems.batch}</span> : null}
          </label>
          <label className="door__field">
            Wait for more of them (seconds)
            <input inputMode="decimal" value={d.seconds} onChange={(e) => change({ ...d, seconds: e.target.value })} />
            {problems.seconds ? <span className="field__problem">{problems.seconds}</span> : null}
          </label>
        </div>
        {kind !== "postgres" ? (
          <fieldset className="choice">
            <legend>Each value is sent as</legend>
            <label>
              <input type="radio" checked={d.format === "flat"} onChange={() => change({ ...d, format: "flat" })} />
              <span><b>Path, value, time and quality</b><small>The simplest to read for another system.</small></span>
            </label>
            <label>
              <input type="radio" checked={d.format === "envelope"} onChange={() => change({ ...d, format: "envelope" })} />
              <span><b>The platform's own message</b><small>Also its unit, its source and its number in order.</small></span>
            </label>
          </fieldset>
        ) : null}
      </div>
    </Folded>
  );
}
