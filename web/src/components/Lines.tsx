import type { Failure } from "../data/client";
import { lines as failureLines } from "../data/client";
import type { ModelEditor } from "../data/useModelEditor";
import type { Row, View } from "../lib/lines";
import { ModelForm, type ModelFormProps } from "./ModelForm";

const SHORT: Record<Row["verdict"], string> = {
  running: "running",
  retired: "retired",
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
 * The two columns are the point. Activating a revision writes a row and starts
 * nothing: the engine adopts models when it starts, so a line can be
 * configured one way and running another for as long as that process lives.
 * One column would have been the screen that hid it.
 */
export function Lines({
  view,
  failure,
  editor,
  configs,
  onNeedConfig,
  gateways,
}: {
  view: View | null;
  failure: Failure | null;
  editor: ModelEditor;
  configs: ModelFormProps["configs"];
  onNeedConfig: ModelFormProps["onNeedConfig"];
  gateways: string[];
}) {
  return (
    <section className="lines">
      <div className="head">
        <div className="head__path">Lines</div>
        <div className="head__facts">
          {view ? (
            <>
              <span className="head__fact">
                <b>{view.rows.length}</b> lines
              </span>
              <span className={`head__fact${view.attention > 0 ? " head__fact--warn" : ""}`}>
                <b>{view.attention}</b> not as configured
              </span>
              <span className="head__fact">
                engine <b>{view.reporting ? "reporting" : "not reporting"}</b>
              </span>
            </>
          ) : null}
        </div>
      </div>

      {/* A console with no token has nothing to report here: the gate above
          is already asking for one, and "could not be read" would read as a
          fault in the API. */}
      {failure && failure.withoutToken ? (
        <p className="lines__empty">
          Paste the control API's token above to see what each line is configured to run and what
          the engine is running.
        </p>
      ) : null}

      {failure && !failure.withoutToken ? (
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
            A model deleted from the database goes on publishing to the tree until the engine
            restarts.
            {view.unaccounted.map((r) => (
              <span className="notice__detail" key={r}>
                {r}
              </span>
            ))}
          </span>
        </p>
      ) : null}

      {view === null && failure === null ? <p className="lines__empty">Reading…</p> : null}
      {view && view.rows.length === 0 ? (
        <p className="lines__empty">
          No models are stored. A line appears here once a revision is written for it.
        </p>
      ) : null}

      {view && view.rows.length > 0 ? (
        <table className="lines__table">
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
                className={row.attention ? "lines__row lines__row--attention" : "lines__row"}
              >
                <td className="lines__root">{row.root}</td>
                <td className="lines__rev">{row.active ?? "—"}</td>
                <td className="lines__rev">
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
                <td>
                  <span className={`verdict verdict--${row.verdict.replace(" ", "-")}`}>
                    {SHORT[row.verdict]}
                  </span>
                  <div className="lines__detail">{row.detail}</div>
                </td>
                <td>
                  {/* Editing opens a *copy*: the stored revision stays, and
                      this gets a new one. Two revisions publishing to the
                      same topics is what the engine refuses at boot, so the
                      editor never offers to overwrite one in place. */}
                  <button
                    type="button"
                    className="form__add"
                    onClick={() => editor.open(row.active ?? row.revisions[0]?.revision ?? "")}
                    disabled={row.revisions.length === 0}
                  >
                    Edit a copy
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}

      {editor.draft === null && !editor.loading ? (
        <div className="lines__new">
          <button type="button" className="form__publish" onClick={() => editor.create("")}>
            Model a new line
          </button>
        </div>
      ) : null}

      {editor.loading ? <p className="lines__empty">Reading that revision…</p> : null}

      {editor.draft !== null ? (
        <section className="lines__editor">
          <div className="head">
            <div className="head__path">
              {editor.base === null ? "A new model" : `From ${editor.base.revision}`}
            </div>
          </div>
          <ModelForm
            editor={editor}
            configs={configs}
            onNeedConfig={onNeedConfig}
            gateways={gateways}
          />
        </section>
      ) : null}
    </section>
  );
}
