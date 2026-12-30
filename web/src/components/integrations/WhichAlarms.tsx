import type { Severity } from "../../lib/alarms";
import { tells, type RouteDraft } from "../../lib/integration";

const LEAST: [Severity, string, string][] = [
  ["critical", "Critical only", "What cannot wait."],
  ["warning", "Critical and warnings", "Everything somebody has to look at."],
  ["info", "Everything", "Also what is only good to know."],
];

/** Which alarms go. */
export function WhichAlarms({ draft: d, change }: { draft: RouteDraft; change: (d: RouteDraft) => void }) {
  return (
    <div className="step">
      <fieldset className="choice choice--three">
        <legend>How serious</legend>
        {LEAST.map(([least, name, about]) => (
          <label key={least}>
            <input type="radio" name="least" checked={d.least === least} onChange={() => change({ ...d, least })} />
            <span><b>{name}</b><small>{about}</small></span>
          </label>
        ))}
      </fieldset>
      <label className="tick">
        <input type="checkbox" checked={d.over} onChange={(e) => change({ ...d, over: e.target.checked })} />
        Also say when an alarm is over
      </label>
      <p className="wizard__sum" role="status"><b>{tells(d.least, d.over)}</b><br />From every machine and every device.</p>
    </div>
  );
}
