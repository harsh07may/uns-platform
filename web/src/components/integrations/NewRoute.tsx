import { useState } from "react";
import type { Integrations } from "../../data/useIntegrations";
import {
  ALARM_KINDS, blankDestination, blankRoute, DESTINATION_KINDS, destinationAddress, destinationPassword, destinationProblems,
  destinationSettings, filterOf, routeBody, routeProblems, sends, suggestDestination, suggestRoute, suited, takes, tells,
  type Carries, type Destination, type DestinationDraft, type KindOfDestination,
} from "../../lib/integration";
import type { Reading } from "../../types/api";
import { DestinationForm } from "./DestinationForm";
import { HowToSend } from "./HowToSend";
import { WhatToSend } from "./WhatToSend";
import { WhichAlarms } from "./WhichAlarms";

const STEPS = ["What to send", "Where to", "Name it"];

const WHAT: [Carries, string, string][] = [
  ["values", "Values", "Part of the data catalog, as it arrives."],
  ["alarms", "Alarms", "When something is wrong, and when it is over."],
];

/** Sending data somewhere: one question at a time, like adding a device. */
export function NewRoute({
  integrations,
  site,
  readings,
  alarmsOnly = false,
  onDone,
  onCancel,
}: {
  integrations: Integrations;
  /** From the Alarms page, where nothing else is meant. */
  alarmsOnly?: boolean;
  site: string;
  readings: Reading[];
  onDone: (id: number) => void;
  onCancel: () => void;
}) {
  const [step, setStep] = useState(0);
  const [draft, setDraft] = useState(() => ({ ...blankRoute(filterOf(site, false)), carries: alarmsOnly ? ("alarms" as const) : ("values" as const) }));
  /** A destination that is not there yet. */
  const [fresh, setFresh] = useState<DestinationDraft | null>(null);
  const [kind, setKind] = useState<KindOfDestination | undefined>();
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<string[]>([]);

  const alarms = draft.carries === "alarms";
  const there = (integrations.destinations ?? []).filter((d) => takes(d.kind, draft.carries));
  const chosen = there.find((d) => d.id === draft.destination);
  const to = fresh ? fresh.name.trim() || suggestDestination(fresh) : (chosen?.name ?? "");
  const problems = step === 1 ? (fresh ? destinationProblems(fresh) : {}) : step === 2 ? routeProblems(draft) : {};
  const shown = tried ? problems : {};
  const go = (at: number) => {
    setTried(false);
    setRefused([]);
    setStep(at);
  };

  /** On to the last question, with what follows from the first two filled in. */
  const named = (d: typeof draft, of: DestinationDraft["kind"], address: string, to: string) =>
    setDraft({ ...suited(d, of, address, kind?.chat), name: alarms ? `Alarms to ${to}` : suggestRoute(d.filter, to) });
  const choose = (d: Destination) => {
    setFresh(null);
    named({ ...draft, destination: d.id }, d.kind, destinationAddress(d), d.name);
    go(2);
  };

  const next = async () => {
    if (Object.keys(problems).length > 0) return setTried(true);
    if (step === 1 && fresh) named({ ...draft, destination: null }, fresh.kind, fresh.address, to);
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
          {step === 0 ? (alarmsOnly ? "Which alarms?" : "What do you want to send?")
            : step === 1 ? (fresh ? (kind?.kind === "email" ? "Who, and by which mail server?" : "Where is it?") : alarms ? "Where should alarms go?" : "Where do you want to send it?")
            : "What do you call it?"}
        </h2>

        {step === 0 && !alarmsOnly ? (
          <fieldset className="choice">
            <legend className="sr">What to send</legend>
            {WHAT.map(([carries, name, about]) => (
              <label key={carries}>
                <input type="radio" name="carries" checked={draft.carries === carries}
                  onChange={() => { setDraft({ ...draft, carries, destination: null }); setFresh(null); }} />
                <span><b>{name}</b><small>{about}</small></span>
              </label>
            ))}
          </fieldset>
        ) : null}
        {step === 0 ? (alarms ? <WhichAlarms draft={draft} change={setDraft} />
          : <WhatToSend site={site} readings={readings} filter={draft.filter} change={(filter) => setDraft({ ...draft, filter })} />) : null}

        {step === 1 && fresh === null ? (
          <div className="kinds">
            {there.map((d) => (
              <button key={d.id} type="button" className="kind" onClick={() => choose(d)}>
                <b>{d.name}</b>
                <span>{destinationAddress(d)}</span>
              </button>
            ))}
            {there.length > 0 ? <p className="field__hint">Or somewhere new:</p> : null}
            {(alarms ? ALARM_KINDS : DESTINATION_KINDS).map((k) => (
              <button key={k.name} type="button" className="kind" onClick={() => { setKind(k); setFresh(blankDestination(k.kind)); }}>
                <b>{k.name}</b>
                <span>{k.about}</span>
              </button>
            ))}
          </div>
        ) : null}
        {step === 1 && fresh ? <DestinationForm draft={fresh} change={setFresh} problems={shown} test={integrations.test} example={kind?.example} alarms={alarms} /> : null}
        {step === 2 ? (
          <div className="step">
            <label className="door__field">
              Name
              <input autoFocus value={draft.name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} />
            </label>
            <HowToSend draft={draft} change={setDraft} kind={fresh?.kind ?? chosen?.kind ?? "webhook"} problems={shown} />
            <p className="wizard__sum">
              {alarms ? (
                <><b>{tells(draft.least, draft.over)}</b>, to <b>{to}</b>. It starts with the next one; what is wrong already is not sent.</>
              ) : (
                <><b>{draft.filter}</b> to <b>{to}</b>. {sends(draft.filter, readings)}. It starts with the current value of each, and then sends every change.</>
              )}
            </p>
          </div>
        ) : null}

        {refused.length > 0 ? <div className="door__error" role="alert">{refused.map((r) => <p key={r}>{r}</p>)}</div> : null}

        <div className="wizard__actions">
          <button type="button" className="form__cancel" onClick={onCancel}>Cancel</button>
          <span />
          {step > 0 ? (
            <button type="button" className="form__cancel" onClick={() => (step === 1 && fresh ? (setFresh(null), setTried(false)) : go(step - 1))}>Back</button>
          ) : null}
          {step !== 1 || fresh ? (
            <button type="submit" className="form__publish" disabled={busy}>{step < 2 ? "Next" : busy ? "Saving…" : "Save and start"}</button>
          ) : null}
        </div>
      </form>
    </main>
  );
}
