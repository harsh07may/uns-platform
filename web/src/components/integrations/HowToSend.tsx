import type { Problems } from "../../lib/connection";
import type { DestinationKind, Format, RouteDraft } from "../../lib/integration";
import { Folded } from "../Folded";

const VALUES: [Format, string, string][] = [
  ["flat", "Path, value, time and quality", "The simplest to read for another system."],
  ["envelope", "The platform's own message", "Also its unit, its source and its number in order."],
];

const ALARMS: [Format, string, string][] = [
  ["envelope", "JSON", "Every part of the alarm by itself, for a program to read."],
  ["slack", "Slack message", "One line for each alarm."],
  ["teams", "Teams message", "One card, with a line for each alarm."],
];

/** What has a default that suits most. */
export function HowToSend({ draft: d, change, kind, problems }: {
  draft: RouteDraft;
  change: (d: RouteDraft) => void;
  kind: DestinationKind;
  problems: Problems;
}) {
  // A database has columns and a mail has words; another broker takes alarms as they are.
  const formats = d.carries === "alarms" ? (kind === "webhook" ? ALARMS : []) : kind === "postgres" ? [] : VALUES;
  return (
    <Folded title="Advanced" needed={problems.batch !== undefined || problems.seconds !== undefined}>
      <div className="step">
        <div className="step__pair">
          <label className="door__field">
            {d.carries === "alarms" ? "Alarms" : "Values"} to send together, at most
            <input inputMode="numeric" value={d.batch} onChange={(e) => change({ ...d, batch: e.target.value })} />
            {problems.batch ? <span className="field__problem">{problems.batch}</span> : null}
          </label>
          <label className="door__field">
            Wait for more of them (seconds)
            <input inputMode="decimal" value={d.seconds} onChange={(e) => change({ ...d, seconds: e.target.value })} />
            {problems.seconds ? <span className="field__problem">{problems.seconds}</span> : null}
          </label>
        </div>
        {formats.length > 0 ? (
          <fieldset className="choice">
            <legend>{d.carries === "alarms" ? "Alarms are sent as" : "Each value is sent as"}</legend>
            {formats.map(([format, name, about]) => (
              <label key={format}>
                <input type="radio" name="format" checked={d.format === format} onChange={() => change({ ...d, format })} />
                <span><b>{name}</b><small>{about}</small></span>
              </label>
            ))}
          </fieldset>
        ) : null}
      </div>
    </Folded>
  );
}
