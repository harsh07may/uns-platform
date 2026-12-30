import { useState } from "react";
import type { Integrations } from "../../data/useIntegrations";
import {
  blankDestination, blankRoute, DESTINATION_KINDS, destinationAddress, destinationPassword, destinationProblems, destinationSettings,
  filterOf, routeBody, routeProblems, sends, suggestDestination, suggestRoute, type DestinationDraft,
} from "../../lib/integration";
import type { Reading } from "../../types/api";
import { DestinationForm } from "./DestinationForm";
import { HowToSend } from "./HowToSend";
import { WhatToSend } from "./WhatToSend";

const STEPS = ["Where to", "What to send", "Name it"];

/** Sending data somewhere: one question at a time, like adding a device. */
export function NewRoute({
  integrations,
  site,
  readings,
  onDone,
  onCancel,
}: {
  integrations: Integrations;
  site: string;
  readings: Reading[];
  onDone: (id: number) => void;
  onCancel: () => void;
}) {
  const [step, setStep] = useState(0);
  const [draft, setDraft] = useState(() => blankRoute(filterOf(site, false)));
  /** A destination that is not there yet. */
  const [fresh, setFresh] = useState<DestinationDraft | null>(null);
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<string[]>([]);

  const there = integrations.destinations ?? [];
  const chosen = there.find((d) => d.id === draft.destination);
  const to = fresh ? fresh.name.trim() || suggestDestination(fresh) : (chosen?.name ?? "");
  const problems = step === 0 ? (fresh ? destinationProblems(fresh) : {}) : step === 2 ? routeProblems(draft) : {};
  const shown = tried ? problems : {};
  const go = (at: number) => {
    setTried(false);
    setRefused([]);
    setStep(at);
  };

  const next = async () => {
    if (Object.keys(problems).length > 0) return setTried(true);
    if (step === 1) setDraft({ ...draft, name: draft.name || suggestRoute(draft.filter, to) });
    if (step < 2) return go(step + 1);
    if (draft.name.trim() === "") return setRefused(["Give it a name"]);
    setBusy(true);
    setRefused([]);
    let destination = draft.destination;
    if (fresh !== null) {
      const d = await integrations.saveDestination({
        name: to, kind: fresh.kind, settings: destinationSettings(fresh), password: destinationPassword(fresh, false),
      });
      if (!d.ok) {
        setBusy(false);
        return setRefused(d.problems);
      }
      // It is there now, also if the route is refused and saved again.
      destination = d.data.id;
      setDraft({ ...draft, destination });
      setFresh(null);
    }
    const r = await integrations.saveRoute(routeBody({ ...draft, destination }));
    setBusy(false);
    if (r.ok) onDone(r.data.id);
    else setRefused(r.problems);
  };

  return (
    <main className="page wizard">
      <ol className="steps">
        {STEPS.map((label, i) => (
          <li key={label} aria-current={i === step ? "step" : undefined} className={i < step ? "is-done" : undefined}>
            {i < step ? <button type="button" className="link" onClick={() => go(i)}>{label}</button> : label}
          </li>
        ))}
      </ol>
      <form className="card wizard__card" onSubmit={(e) => { e.preventDefault(); void next(); }}>
        <h2>
          {step === 0 ? (fresh ? "Where is it?" : "Where do you want to send data?") : step === 1 ? "What do you want to send?" : "What do you call it?"}
        </h2>

        {step === 0 && fresh === null ? (
          <div className="kinds">
            {there.map((d) => (
              <button key={d.id} type="button" className="kind" onClick={() => { setDraft({ ...draft, destination: d.id }); go(1); }}>
                <b>{d.name}</b>
                <span>{destinationAddress(d)}</span>
              </button>
            ))}
            {there.length > 0 ? <p className="field__hint">Or somewhere new:</p> : null}
            {DESTINATION_KINDS.map((k) => (
              <button key={k.kind} type="button" className="kind" onClick={() => { setDraft({ ...draft, destination: null }); setFresh(blankDestination(k.kind)); }}>
                <b>{k.name}</b>
                <span>{k.about}</span>
              </button>
            ))}
          </div>
        ) : null}
        {step === 0 && fresh ? <DestinationForm draft={fresh} change={setFresh} problems={shown} test={integrations.test} /> : null}
        {step === 1 ? <WhatToSend site={site} readings={readings} filter={draft.filter} change={(filter) => setDraft({ ...draft, filter, name: "" })} /> : null}
        {step === 2 ? (
          <div className="step">
            <label className="door__field">
              Name
              <input autoFocus value={draft.name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} />
            </label>
            <HowToSend draft={draft} change={setDraft} kind={fresh?.kind ?? chosen?.kind ?? "webhook"} problems={shown} />
            <p className="wizard__sum">
              <b>{draft.filter}</b> to <b>{to}</b>. {sends(draft.filter, readings)}. It starts with the current value of each, and then sends every change.
            </p>
          </div>
        ) : null}

        {refused.length > 0 ? <div className="door__error" role="alert">{refused.map((r) => <p key={r}>{r}</p>)}</div> : null}

        <div className="wizard__actions">
          <button type="button" className="form__cancel" onClick={onCancel}>Cancel</button>
          <span />
          {step > 0 || fresh ? (
            <button type="button" className="form__cancel" onClick={() => (step > 0 ? go(step - 1) : (setFresh(null), setTried(false)))}>Back</button>
          ) : null}
          {step > 0 || fresh ? (
            <button type="submit" className="form__publish" disabled={busy}>{step < 2 ? "Next" : busy ? "Saving…" : "Save and start"}</button>
          ) : null}
        </div>
      </form>
    </main>
  );
}
