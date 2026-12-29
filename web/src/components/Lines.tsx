import type { Failure } from "../data/client";
import { lines as failureLines } from "../data/client";
import type { ModelEditor } from "../data/useModelEditor";
import type { Row, View } from "../lib/lines";
import { verdictTone } from "../lib/tone";
import { ModelForm, type ModelFormProps } from "./ModelForm";
import { Pill } from "./Pill";

const SHORT: Record<Row["verdict"], string> = {
  running: "running",
  retired: "stopped",
  "not started": "not started",
  "not running": "not running",
  behind: "behind",
  unclaimed: "unclaimed",
  conflict: "conflict",
  unknown: "unknown",
};

/**
 * Every line, with what it is configured to run beside what the engine says it
 * is running.
 *
 * The two columns are the point. Activating a revision writes a row; the engine
 * notices a moment later, and refuses one it cannot run, so a line can be
 * configured one way and running another. One column would have been the screen
 * that hid it.
 */
export function Lines({
  view,
  failure,
  editor,
  devices,
  onRead,
  site,
  onCatalog,
  canWrite,
}: {
  view: View | null;
  failure: Failure | null;
  editor: ModelEditor;
  devices: ModelFormProps["devices"];
  onRead: ModelFormProps["onRead"];
  /** The first level of the tree, which every line here starts with. */
  site: string;
  onCatalog: () => void;
  /** Holds `line:write`. Without it nothing here offers to change anything. */
  canWrite: boolean;
}) {
  return (
    <main className="page">
      <div className="page__bar">
        <div className="facts">
          {view ? (
            <>
              <span className="fact">
                <b>{view.rows.length}</b> lines
              </span>
              <span className={`fact${view.attention > 0 ? " fact--warn" : ""}`}>
                <b>{view.attention}</b> not as configured
              </span>
              <span className="fact">
                engine <b>{view.reporting ? "reporting" : "not reporting"}</b>
              </span>
            </>
          ) : null}
        </div>
        {canWrite && editor.draft === null && !editor.loading ? (
          <button type="button" className="form__publish" onClick={() => editor.create(`${site}/`)}>
            Add a line
          </button>
        ) : null}
      </div>

      {failure ? (
        <p className="notice">
          <span className="notice__bar" aria-hidden="true" />
          <span>
            <b>The lines could not be read.</b>
            {failureLines(failure).map((l, i) => (
              <span className="notice__detail" key={i}>
                {l}
              </span>
            ))}
          </span>
        </p>
      ) : null}

      {view && view.unaccounted.length > 0 ? (
        <p className="notice">
          <span className="notice__bar" aria-hidden="true" />
          <span>
            <b>
              The engine is running{" "}
              {view.unaccounted.length === 1
                ? "a revision"
                : `${view.unaccounted.length} revisions`}{" "}
              no line claims.
            </b>{" "}
            This lasts a few seconds after a line is changed. If it stays, the engine cannot read
            the database.
            {view.unaccounted.map((r) => (
              <span className="notice__detail" key={r}>
                {r}
              </span>
            ))}
          </span>
        </p>
      ) : null}

      {view === null && failure === null ? <p className="lines__empty">Reading…</p> : null}
      {view && view.rows.length === 0 && editor.draft === null ? (
        <p className="lines__empty">
          There are no lines yet. A line puts the signals of your devices under names people know.
        </p>
      ) : null}

      {/* One thing at a time: with many lines the form would open out of sight. */}
      {view && view.rows.length > 0 && editor.draft === null ? (
        <div className="card card--table">
        <table className="table">
          <thead>
            <tr>
              <th>Line</th>
              <th>Configured</th>
              <th>Running</th>
              <th>State</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {view.rows.map((row) => (
              <tr
                key={row.root}
                className={row.attention ? "table__row--attention" : undefined}
              >
                <td data-label="Line" className="lines__root table__long">{row.root}</td>
                <td data-label="Configured" className="lines__rev table__long">{row.active ?? "—"}</td>
                <td data-label="Running" className="lines__rev table__long">
                  {/* Null and empty are different answers and must not render
                      the same: one is "the engine has not said", the other is
                      "the engine is running nothing for this line". */}
                  {row.running === null ? (
                    <span className="lines__unknown">not said</span>
                  ) : row.running.length === 0 ? (
                    "—"
                  ) : (
                    row.running.join(", ")
                  )}
                </td>
                <td data-label="State" className="table__long">
                  <Pill tone={verdictTone(row.verdict)}>{SHORT[row.verdict]}</Pill>
                  <div className="lines__detail">{row.detail}</div>
                </td>
                <td>
                  {canWrite ? (<>
                  {/* Saved as the line's next version. The one it was opened
                      from stays as it is, for the values that came from it. */}
                  <button
                    type="button"
                    className="form__add"
                    onClick={() => editor.open(row.active ?? row.revisions[0]?.revision ?? "")}
                    disabled={row.revisions.length === 0}
                  >
                    Edit
                  </button>
                  </>) : null}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        </div>
      ) : null}

      {editor.loading ? <p className="lines__empty">Reading it…</p> : null}

      {canWrite && editor.draft !== null ? (
        <section className="card">
          <h2 className="card__title">
            {editor.base === null ? "A new line" : editor.base.root}
          </h2>
          <ModelForm
            editor={editor}
            devices={devices}
            onRead={onRead}
            onCatalog={onCatalog}
          />
        </section>
      ) : null}
    </main>
  );
}
