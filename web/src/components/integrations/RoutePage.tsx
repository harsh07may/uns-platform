import { useState } from "react";
import type { Integrations } from "../../data/useIntegrations";
import {
  destinationAddress, plainlySent, routeBody, routeDraft, routeProblems, routeWord, suited, takes, waits, type Route,
} from "../../lib/integration";
import { when } from "../../lib/when";
import type { Reading } from "../../types/api";
import { Reason } from "../connections/Reason";
import { Dialog } from "../Dialog";
import { Pill } from "../Pill";
import { HowToSend } from "./HowToSend";
import { SaveBar } from "./SaveBar";
import { WhatToSend } from "./WhatToSend";
import { WhichAlarms } from "./WhichAlarms";

/** One route: how it is doing, and everything about it that can be changed. */
export function RoutePage({
  route: live,
  integrations,
  site,
  readings,
  canWrite,
  onDestination,
  onGone,
}: {
  /** As it was last read, which goes on while the form is being filled in. */
  route: Route;
  integrations: Integrations;
  site: string;
  readings: Reading[];
  canWrite: boolean;
  onDestination: (id: number) => void;
  onGone: () => void;
}) {
  const [stored, setStored] = useState(live);
  const [draft, setDraft] = useState(() => routeDraft(live));
  const [message, setMessage] = useState<string[]>([]);
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState(false);
  const [deleting, setDeleting] = useState(false);

  const alarms = live.carries === "alarms";
  const one = alarms ? "alarm" : "value";
  const destinations = (integrations.destinations ?? []).filter((d) => takes(d.kind, live.carries));
  const to = destinations.find((d) => d.id === live.destination_id);
  const [tone, word] = routeWord(live.status.state);
  const problems = routeProblems(draft);
  const dirty = JSON.stringify(draft) !== JSON.stringify(routeDraft(stored));

  const save = async (over: object, keep: boolean) => {
    setBusy(true);
    const r = await integrations.saveRoute({ version: stored.version, ...over }, stored.id);
    setBusy(false);
    setMessage(r.ok ? [] : r.problems);
    if (!r.ok) return;
    setStored(r.data);
    if (!keep) setDraft(routeDraft(r.data));
    setTried(false);
  };

  return (
    <main className="page connection">
      <div className="page__bar">
        <div className="connection__is">
          <button type="button" className="link" onClick={onGone}>All integrations</button>
          <h2>{live.name}</h2>
          <Pill tone={tone}>{word}</Pill>
          <span className="facts">
            <span className="fact">to <button type="button" className="link" onClick={() => onDestination(live.destination_id)}>{to?.name}</button></span>
            <span className="fact"><b>{live.waiting === 0 && live.delivered_at === null ? "Nothing sent yet" : waits(live)}</b></span>
            {live.delivered_at ? <span className="fact">last sent <b>{when(live.delivered_at)}</b></span> : null}
          </span>
        </div>
        {canWrite ? (
          <div className="connection__do">
            <button type="button" className="form__cancel" disabled={busy} onClick={() => void save({ enabled: !live.enabled }, true)}>
              {live.enabled ? "Turn off" : "Turn on"}
            </button>
            <button type="button" className="form__remove-source" disabled={busy} onClick={() => setDeleting(true)}>Delete</button>
          </div>
        ) : null}
      </div>

      {live.status.detail ? (
        <div className="notice">
          <span className="notice__bar" aria-hidden="true" />
          <span>
            <Reason text={live.status.detail} plain={plainlySent} />
            {live.status.state === "failing" ? (
              <> {live.status.since ? `Since ${when(live.status.since)}. ` : ""}It is tried again by itself, and what comes meanwhile waits here.</>
            ) : null}
          </span>
        </div>
      ) : null}
      {live.set_aside > 0 ? (
        <p className="notice"><span className="notice__bar" aria-hidden="true" /><span>
          <b>{live.set_aside.toLocaleString("en")} {live.set_aside === 1 ? `${one} was` : `${one}s were`} left out.</b> The other system refused{" "}
          {live.set_aside === 1 ? "it" : "them"} while it accepted others, so the rest went on. The service's log says why.
        </span></p>
      ) : null}
      {live.dropped > 0 ? (
        <p className="notice"><span className="notice__bar" aria-hidden="true" /><span>
          <b>{live.dropped.toLocaleString("en")} {live.dropped === 1 ? `${one} was` : `${one}s were`} dropped.</b> The other system was away for so long
          that there was no room for more, and the oldest made way. {live.dropped === 1 ? "It is" : "They are"} still in the history here.
        </span></p>
      ) : null}
      {!live.enabled ? (
        <p className="page__hint">
          {alarms ? "An alarm while it is off is not sent later." : "What changes while it is off is not sent later. Turned on again, it starts with the current values."}
          {live.waiting > 0 ? ` The ${live.waiting.toLocaleString("en")} already waiting are sent then too.` : ""}
        </p>
      ) : null}

      <fieldset className="connection__form" disabled={!canWrite || busy}>
        <section className="card">
          <h2 className="card__title">What to send</h2>
          {alarms ? <WhichAlarms draft={draft} change={setDraft} />
            : <WhatToSend site={site} readings={readings} filter={draft.filter} change={(filter) => setDraft({ ...draft, filter })} />}
        </section>
        <section className="card">
          <h2 className="card__title">Name and destination</h2>
          <div className="step">
            <label className="door__field">
              Name
              <input value={draft.name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} />
            </label>
            <label className="door__field">
              Send to
              <select value={draft.destination ?? ""} onChange={(e) => {
                const d = destinations.find((d) => d.id === Number(e.target.value));
                if (d) setDraft(suited({ ...draft, destination: d.id }, d.kind, destinationAddress(d)));
              }}>
                {destinations.map((d) => <option key={d.id} value={d.id}>{d.name}</option>)}
              </select>
            </label>
            <HowToSend draft={draft} change={setDraft} kind={destinations.find((d) => d.id === draft.destination)?.kind ?? "webhook"} problems={tried ? problems : {}} />
            {alarms ? null : <p className="field__hint">Values are sent. Events are not, for now.</p>}
          </div>
        </section>
      </fieldset>

      {canWrite && (dirty || message.length > 0) ? (
        <SaveBar
          wrong={message.length > 0 ? message : tried ? Object.values(problems) : []}
          busy={busy}
          onUndo={() => { setDraft(routeDraft(stored)); setMessage([]); setTried(false); }}
          onSave={() => (Object.keys(problems).length > 0 ? setTried(true) : void save(routeBody(draft), false))}
        />
      ) : null}
      {deleting ? (
        <Dialog title={`Delete ${live.name}?`} onClose={() => setDeleting(false)}>
          <p className="door__lede">
            Nothing more is sent. What was sent stays at the other system{live.waiting > 0 ? `, and the ${live.waiting.toLocaleString("en")} ${one}s still waiting are not sent` : ""}.
          </p>
          <div className="dialog__actions">
            <button type="button" className="form__cancel" onClick={() => setDeleting(false)}>Cancel</button>
            <button type="button" className="door__submit is-danger" disabled={busy} onClick={async () => {
              setDeleting(false);
              setBusy(true);
              const r = await integrations.removeRoute(live.id);
              setBusy(false);
              if (r.ok) onGone();
              else setMessage(r.problems);
            }}>Delete</button>
          </div>
        </Dialog>
      ) : null}
    </main>
  );
}
