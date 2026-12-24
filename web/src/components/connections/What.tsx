import type { Signal } from "../../lib/connection";
import { BrowseTopics } from "./BrowseTopics";
import { BrowseTree } from "./BrowseTree";
import { Registers } from "./Registers";
import type { StepProps } from "./Where";

/** What to collect from it. How that is found depends on what the device can
 *  say about itself; what was chosen is shown the same way for all of them. */
export function What({ canWrite = true, ...props }: StepProps & { canWrite?: boolean }) {
  const { draft: d, change, problems } = props;
  const setSignals = (signals: Signal[]) => change({ ...d, signals });

  return (
    <div className="step">
      {/* Asking a device what it has is for those who can choose from it. */}
      {canWrite && d.protocol === "opcua" ? <BrowseTree {...props} /> : null}
      {canWrite && d.protocol === "mqtt" ? <BrowseTopics {...props} /> : null}
      {d.protocol === "modbus_tcp" ? <Registers {...props} /> : null}

      {problems.signals ? <p className="door__error" role="alert">{problems.signals}</p> : null}

      {d.signals.length > 0 ? (
        <section className="chosen">
          <h3>Chosen <b>{d.signals.length}</b></h3>
          <p className="field__hint">The names are how you will find them later. Change them if the device's own say little.</p>
          <ul>
            {d.signals.map((s, i) => (
              <li key={s.address}>
                <label>
                  <span className="sr">Name of {s.address}</span>
                  <input
                    value={s.name}
                    onChange={(e) => setSignals(d.signals.map((x, j) => (j === i ? { ...x, name: e.target.value } : x)))}
                    aria-invalid={problems[`name.${i}`] !== undefined}
                  />
                </label>
                <label>
                  <span className="sr">Unit of {s.name}</span>
                  <input
                    className="chosen__unit"
                    value={s.unit ?? ""}
                    placeholder="unit"
                    onChange={(e) =>
                      setSignals(d.signals.map((x, j) => (j === i ? { ...x, unit: e.target.value || undefined } : x)))
                    }
                  />
                </label>
                <code title={s.address}>{describe(s)}</code>
                <button
                  type="button"
                  className="form__remove"
                  aria-label={`Do not collect ${s.name}`}
                  onClick={() => setSignals(d.signals.filter((_, j) => j !== i))}
                >
                  ×
                </button>
                {problems[`name.${i}`] ? <span className="field__problem">{problems[`name.${i}`]}</span> : null}
              </li>
            ))}
          </ul>
        </section>
      ) : null}
    </div>
  );
}

function describe(s: Signal): string {
  if (s.register === undefined) return s.address;
  return `${s.register.area.replace("_", " ")} ${s.register.address}, ${s.register.type}`;
}
