import { useState } from "react";
import type { Connections } from "../../data/useConnections";
import type { Device } from "../../data/useDevice";
import {
  KINDS, blank, kindOf, passwordOf, settingsOf, signalProblems, suggestName, whereProblems,
  type Draft, type Problems,
} from "../../lib/connection";
import { What } from "./What";
import { Where } from "./Where";

const STEPS = ["What kind", "Where it is", "What to collect", "Name it"];

/** Adding a device: one question at a time, and nothing asked that has a
 *  sensible answer already. */
export function NewConnection({
  device,
  create,
  onDone,
  onCancel,
}: {
  device: Device;
  create: Connections["create"];
  onDone: (id: number) => void;
  onCancel: () => void;
}) {
  const [step, setStep] = useState(0);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<string[]>([]);

  const go = (to: number) => {
    setTried(false);
    setRefused([]);
    setStep(to);
  };
  const problems: Problems =
    draft === null ? {} : step === 1 ? whereProblems(draft) : step === 2 ? signalProblems(draft) : {};
  const shown = tried ? problems : {};

  const next = async () => {
    if (draft === null) return;
    if (Object.keys(problems).length > 0) return setTried(true);
    if (step < 3) {
      if (step === 2 && draft.name === "") setDraft({ ...draft, name: suggestName(draft) });
      return go(step + 1);
    }
    if (draft.name.trim().length === 0) return setRefused(["Give it a name"]);
    setBusy(true);
    const r = await create({
      name: draft.name,
      protocol: draft.protocol,
      settings: settingsOf(draft),
      signals: draft.signals,
      password: passwordOf(draft, false),
    });
    setBusy(false);
    if (r.ok && r.connection) onDone(r.connection.id);
    else if (!r.ok) setRefused(r.problems.length > 0 ? r.problems : [r.error]);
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

      <form
        className="card wizard__card"
        onSubmit={(e) => {
          e.preventDefault();
          void next();
        }}
      >
        <h2>
          {step === 0 ? "What do you want to connect?" : null}
          {step === 1 && draft ? `Where is the ${draft.protocol === "mqtt" ? "broker" : "device"}?` : null}
          {step === 2 ? "What do you want to collect?" : null}
          {step === 3 ? "What do you call it?" : null}
        </h2>

        {step === 0 ? (
          <div className="kinds">
            {KINDS.map((k) => (
              <button
                key={k.protocol}
                type="button"
                className="kind"
                onClick={() => {
                  // Coming back to look does not lose what was filled in.
                  if (draft?.protocol !== k.protocol) setDraft(blank(k.protocol));
                  go(1);
                }}
              >
                <b>{k.name}</b>
                <span>{k.about}</span>
              </button>
            ))}
          </div>
        ) : null}
        {step === 1 && draft ? <Where draft={draft} change={setDraft} problems={shown} device={device} first /> : null}
        {step === 2 && draft ? <What draft={draft} change={setDraft} problems={shown} device={device} /> : null}
        {step === 3 && draft ? (
          <div className="step">
            <label className="door__field">
              Name
              <input autoFocus value={draft.name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} />
              <span className="field__hint">What people here call it. You can change it later.</span>
            </label>
            <p className="wizard__sum">
              {kindOf(draft.protocol).name} at <b>{draft.address}</b>,{" "}
              {draft.protocol === "mqtt" ? <>listening to <b>{draft.topics}</b></> : <><b>{draft.signals.length}</b> {draft.signals.length === 1 ? "signal" : "signals"}</>}
              {draft.protocol !== "modbus_tcp" && !draft.encrypted ? ", not encrypted" : ""}. It starts as soon as you save.
            </p>
          </div>
        ) : null}

        {refused.length > 0 ? (
          <div className="door__error" role="alert">{refused.map((r) => <p key={r}>{r}</p>)}</div>
        ) : null}

        <div className="wizard__actions">
          <button type="button" className="form__cancel" onClick={onCancel}>Cancel</button>
          <span />
          {step > 0 ? <button type="button" className="form__cancel" onClick={() => go(step - 1)}>Back</button> : null}
          {step > 0 ? (
            <button type="submit" className="form__publish" disabled={busy}>
              {step < 3 ? "Next" : busy ? "Saving…" : "Save and start"}
            </button>
          ) : null}
        </div>
      </form>
    </main>
  );
}
