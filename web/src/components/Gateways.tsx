import type { Failure } from "../data/client";
import { lines as failureLines } from "../data/client";
import type { Editor } from "../data/useConfigEditor";
import type { Discovery } from "../data/useDiscovery";
import { landed, type Row, type View } from "../lib/gateways";
import { verdictTone } from "../lib/tone";
import { GatewayForm } from "./GatewayForm";
import { Pill } from "./Pill";

const REPORTED: Record<string, string> = {
  applied: "applied",
  rejected: "rejected",
  failed: "failed",
};

function Verdict({ row }: { row: Row }) {
  return (
    <>
      <Pill tone={verdictTone(row.verdict)}>{row.verdict}</Pill>
      {row.reason.map((r, i) => (
        <div className="lines__detail" key={i}>
          {r}
        </div>
      ))}
    </>
  );
}

/**
 * What happened to the revision this console published.
 *
 * `202 Accepted` is the broker taking a retained message, and the API says as
 * much in its own reply. The gateway applying it is a later event and it may
 * not happen, so the banner waits for the gateway's own report rather than
 * treating the accepted publish as the end of the story.
 */
function Landing({ gateway, revision }: { gateway: Row | null; revision: number }) {
  const state = landed(revision, gateway);
  if (state === "applied") {
    return (
      <p className="notice notice--good">
        <span className="notice__bar" aria-hidden="true" />
        <span>
          <b>Revision {revision} is running.</b> The gateway reports it applied.
        </span>
      </p>
    );
  }
  if (state === "rejected" || state === "failed") {
    return (
      <p className="notice">
        <span className="notice__bar" aria-hidden="true" />
        <span>
          <b>
            The gateway {state === "rejected" ? "rejected" : "could not apply"} revision {revision}.
          </b>{" "}
          It is still collecting on whatever it had before.
          {(gateway?.reason ?? []).map((r, i) => (
            <span className="notice__detail" key={i}>
              {r}
            </span>
          ))}
        </span>
      </p>
    );
  }
  if (state === "superseded") {
    return (
      <p className="notice">
        <span className="notice__bar" aria-hidden="true" />
        <span>
          <b>The gateway has moved past revision {revision}.</b> It reports revision{" "}
          {gateway?.reported?.revision}, so something else has been published since.
        </span>
      </p>
    );
  }
  return (
    <p className="notice notice--waiting">
      <span className="notice__bar" aria-hidden="true" />
      <span>
        <b>Revision {revision} is published.</b> The gateway has not reported on it yet. This view
        polls, so the answer appears here when it does.
      </span>
    </p>
  );
}

/**
 * Every gateway, what it was asked to run, what it says it is running, and the
 * form that changes the first of those.
 *
 * Onboarding a device was a JSON file and a hand-published retained message
 * until this screen; `PUT /v1/gateways/{id}/config` has existed since I6.5 and
 * only `curl` called it.
 */
export function Gateways({
  view,
  failure,
  editor,
  discovery,
  canWrite,
}: {
  view: View | null;
  failure: Failure | null;
  editor: Editor;
  discovery: Discovery;
  /** Holds `connection:write`. Without it nothing here offers to change anything. */
  canWrite: boolean;
}) {
  const rows = view?.rows ?? [];
  const publishedRow = editor.published
    ? (rows.find((r) => r.gateway_id === editor.published?.gateway) ?? null)
    : null;

  return (
    <main className="page">
      <div className="page__bar">
        <div className="facts">
          {view ? (
            <>
              <span className="fact">
                <b>{rows.length}</b> gateways
              </span>
              <span className={`fact${view.attention > 0 ? " fact--warn" : ""}`}>
                <b>{view.attention}</b> not as configured
              </span>
            </>
          ) : null}
        </div>
        {canWrite && editor.draft === null && !editor.loading ? (
          <button type="button" className="form__publish" onClick={editor.create}>
            Configure a new gateway
          </button>
        ) : null}
      </div>

      {failure ? (
        <p className="notice">
          <span className="notice__bar" aria-hidden="true" />
          <span>
            <b>The gateways could not be read.</b>
            {failureLines(failure).map((l, i) => (
              <span className="notice__detail" key={i}>
                {l}
              </span>
            ))}
          </span>
        </p>
      ) : null}

      {view === null && failure === null ? <p className="lines__empty">Reading…</p> : null}

      {view && rows.length === 0 ? (
        <p className="lines__empty">
          {view.note ??
            "No gateway has configuration published for it or has reported on any. There is no registry of gateways that have never been configured."}
        </p>
      ) : null}

      {rows.length > 0 ? (
        <div className="card card--table">
        <table className="table">
          <thead>
            <tr>
              <th>Gateway</th>
              <th>Asked for</th>
              <th>Reported</th>
              <th>State</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => (
              <tr
                key={row.gateway_id}
                className={row.attention ? "table__row--attention" : undefined}
              >
                <td data-label="Gateway" className="lines__root table__long">{row.gateway_id}</td>
                <td data-label="Asked for" className="lines__rev">{row.desired_revision ?? "—"}</td>
                <td data-label="Reported" className="lines__rev">
                  {/* Revision and status together: a rejected revision is
                      reported as that revision, so the number alone agrees
                      with what was asked for while nothing is collecting. */}
                  {row.reported === null ? (
                    <span className="lines__unknown">nothing</span>
                  ) : (
                    <>
                      {row.reported.revision ?? "—"}{" "}
                      <span className="lines__unknown">
                        {REPORTED[row.reported.status ?? ""] ?? row.reported.status ?? ""}
                      </span>
                    </>
                  )}
                </td>
                <td data-label="State" className="table__long">
                  <Verdict row={row} />
                </td>
                <td>
                  {canWrite ? (
                    <button
                      type="button"
                      className="form__add"
                      onClick={() => editor.edit(row.gateway_id)}
                    >
                      Configure
                    </button>
                  ) : null}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        </div>
      ) : null}

      {canWrite && editor.draft === null && !editor.loading ? (
        <p className="page__hint">
          A new install comes with one, called <code>edge</code>. Any other has to be running with
          the same <code>GW_ID</code>; a configuration for an id nothing answers on is retained and
          waits.
        </p>
      ) : null}

      {editor.loading ? <p className="lines__empty">Reading what is retained…</p> : null}

      {editor.published ? (
        <Landing gateway={publishedRow} revision={editor.published.revision} />
      ) : null}

      {canWrite && editor.draft !== null ? (
        <section className="card">
          <h2 className="card__title">
            {editor.idLocked ? `Configure ${editor.draft.gateway_id}` : "Configure a new gateway"}
          </h2>
          <GatewayForm
            draft={editor.draft}
            onChange={editor.change}
            idLocked={editor.idLocked}
            onSubmit={editor.publish}
            onCancel={editor.close}
            sending={editor.sending}
            failure={editor.failure}
            warnings={editor.warnings}
            discovery={discovery}
          />
        </section>
      ) : null}
    </main>
  );
}
