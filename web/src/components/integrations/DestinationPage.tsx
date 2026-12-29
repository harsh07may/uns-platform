import { useState } from "react";
import type { Integrations } from "../../data/useIntegrations";
import {
  destinationAddress, destinationDraft, destinationPassword, destinationProblems, destinationSettings, kindNamed, routeWord,
  type Destination,
} from "../../lib/integration";
import { Dialog } from "../Dialog";
import { Pill } from "../Pill";
import { DestinationForm } from "./DestinationForm";
import { SaveBar } from "./SaveBar";

/** One destination: what is sent to it, and how to reach it. */
export function DestinationPage({
  destination,
  integrations,
  canWrite,
  onRoute,
  onGone,
}: {
  destination: Destination;
  integrations: Integrations;
  canWrite: boolean;
  onRoute: (id: number) => void;
  onGone: () => void;
}) {
  const [stored, setStored] = useState(destination);
  const [draft, setDraft] = useState(() => destinationDraft(destination));
  const [message, setMessage] = useState<string[]>([]);
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState(false);
  const [deleting, setDeleting] = useState(false);

  const routes = (integrations.routes ?? []).filter((r) => r.destination_id === stored.id);
  const problems = destinationProblems(draft, stored.has_password);
  if (draft.name.trim() === "") problems.name = "Give it a name";
  const dirty = JSON.stringify(draft) !== JSON.stringify(destinationDraft(stored));

  const save = async () => {
    if (Object.keys(problems).length > 0) return setTried(true);
    setBusy(true);
    const r = await integrations.saveDestination(
      {
        version: stored.version, name: draft.name, settings: destinationSettings(draft),
        password: destinationPassword(draft, stored.has_password),
      },
      stored.id,
    );
    setBusy(false);
    setMessage(r.ok ? [] : r.problems);
    if (!r.ok) return;
    setStored(r.data);
    setDraft(destinationDraft(r.data));
    setTried(false);
  };

  return (
    <main className="page connection">
      <div className="page__bar">
        <div className="connection__is">
          <button type="button" className="link" onClick={onGone}>All integrations</button>
          <h2>{stored.name}</h2>
          <span className="facts"><span className="fact">{kindNamed(stored.kind).name} at <b>{destinationAddress(stored)}</b></span></span>
        </div>
        {canWrite ? (
          <div className="connection__do">
            <button type="button" className="form__remove-source" disabled={busy} onClick={() => setDeleting(true)}>Delete</button>
          </div>
        ) : null}
      </div>
      <fieldset className="connection__form" disabled={!canWrite || busy}>
        <section className="card">
          <h2 className="card__title">Where it is</h2>
          <DestinationForm draft={draft} change={setDraft} problems={tried ? problems : {}} test={integrations.test} id={stored.id} hasPassword={stored.has_password} />
        </section>
      </fieldset>
      <section className="card card--table">
        <h2 className="card__title">What is sent there</h2>
        {routes.length === 0 ? <p className="lines__empty">Nothing yet.</p> : (
          <table className="table table--links">
            <tbody>
              {routes.map((r) => {
                const [tone, word] = routeWord(r.status.state);
                return (
                  <tr key={r.id} onClick={() => onRoute(r.id)}>
                    <td data-label="Route"><button type="button" className="link" onClick={() => onRoute(r.id)}>{r.name}</button></td>
                    <td data-label="Sends"><code>{r.filter}</code></td>
                    <td data-label="Status"><Pill tone={tone}>{word}</Pill></td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </section>
      {canWrite && (dirty || message.length > 0) ? (
        <SaveBar
          wrong={message.length > 0 ? message : tried ? Object.values(problems) : []}
          busy={busy}
          onUndo={() => { setDraft(destinationDraft(stored)); setMessage([]); setTried(false); }}
          onSave={() => void save()}
        />
      ) : null}
      {deleting ? (
        <Dialog title={`Delete ${stored.name}?`} onClose={() => setDeleting(false)}>
          <p className="door__lede">
            {routes.length === 0
              ? "Nothing is sent there."
              : `This also deletes what is sent there: ${routes.map((r) => r.name).join(", ")}. Values still waiting are not sent.`}
          </p>
          <div className="dialog__actions">
            <button type="button" className="form__cancel" onClick={() => setDeleting(false)}>Cancel</button>
            <button type="button" className="door__submit is-danger" disabled={busy} onClick={async () => {
              setDeleting(false);
              setBusy(true);
              const r = await integrations.removeDestination(stored.id, routes.length > 0);
              setBusy(false);
              if (r.ok) onGone();
              else setMessage(r.routes.length > 0 ? [`${r.routes.join(", ")} now sends there too. Delete it again if that is right`] : r.problems);
            }}>Delete</button>
          </div>
        </Dialog>
      ) : null}
    </main>
  );
}
