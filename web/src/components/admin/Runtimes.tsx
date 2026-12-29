import { lines as failureLines } from "../../data/client";
import { useGateways } from "../../data/useGateways";
import { verdictTone } from "../../lib/tone";
import { Pill } from "../Pill";

/**
 * The programs that read the devices, for whoever looks after the install.
 * What each is asked to read is made from its devices, so there is nothing to
 * change here: only whether it is doing it.
 */
export function Runtimes({ onUnauthorised }: { onUnauthorised: () => void }) {
  const { view, failure } = useGateways(onUnauthorised);
  if (view === null) {
    return <p className="lines__empty">{failure ? failureLines(failure).join(" ") : "Reading…"}</p>;
  }
  return (
    <div className="stack">
      <p className="page__hint">
        The programs that read your devices. An install has one, called <code>edge</code>.
      </p>
      <div className="card card--table">
        {view.rows.length === 0 ? <p className="lines__empty">None has been given anything to read yet.</p> : (
        <table className="table">
          <thead>
            <tr><th>Runtime</th><th>Asked for</th><th>Running</th><th>State</th></tr>
          </thead>
          <tbody>
            {view.rows.map((row) => (
              <tr key={row.gateway_id} className={row.attention ? "table__row--attention" : undefined}>
                <td data-label="Runtime" className="lines__root table__long">{row.gateway_id}</td>
                <td data-label="Asked for" className="lines__rev">{row.desired_revision ?? "—"}</td>
                <td data-label="Running" className="lines__rev">{row.running_revision ?? "—"}</td>
                <td data-label="State" className="table__long">
                  <Pill tone={verdictTone(row.verdict)}>{row.verdict}</Pill>
                  {row.reason.map((r, i) => <div className="lines__detail" key={i}>{r}</div>)}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        )}
      </div>
    </div>
  );
}
