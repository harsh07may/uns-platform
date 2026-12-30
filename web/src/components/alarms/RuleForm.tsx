import { useState } from "react";
import type { Alarms } from "../../data/useAlarms";
import {
  blankRule, kindsFor, ruleBody, ruleDraft, ruleProblems, sentence, SEVERITIES, wouldBe, type Kind, type Rule, type RuleDraft,
} from "../../lib/alarms";
import { qualityTone } from "../../lib/tone";
import type { Reading } from "../../types/api";
import { Dialog } from "../Dialog";
import { Folded } from "../Folded";
import { Pill } from "../Pill";
import { label } from "../trend-shape";
import { TagChoice } from "./TagChoice";

/** What is an alarm: which tag, when, and how serious. */
export function RuleForm({
  alarms,
  readings,
  rule,
  tag,
  readOnly = false,
  onClose,
}: {
  alarms: Alarms;
  readings: Reading[];
  /** The one to change. A new one without. */
  rule?: Rule;
  /** Already chosen, when somebody came from its page. */
  tag: string | null;
  readOnly?: boolean;
  onClose: () => void;
}) {
  const reading = (path: string | null) => readings.find((r) => r.path === path);
  const [d, setDraft] = useState<RuleDraft>(() => (rule ? ruleDraft(rule) : blankRule(tag, reading(tag)?.value)));
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<string[]>([]);
  const set = (over: Partial<RuleDraft>) => setDraft({ ...d, ...over });

  const now = reading(d.tag);
  const all = ruleProblems(d);
  const problems = tried ? all : {};
  const list = alarms.tables?.find((t) => t.id === d.codes);
  const offered = kindsFor(now?.value);
  // What a rule is stays on offer, also when the tag has changed under it.
  const kinds = offered.some(([k]) => k === d.kind) ? offered : [...kindsFor(undefined).filter(([k]) => k === d.kind), ...offered];
  const nothingFits = d.tag !== null && offered.length === 0;
  const would = wouldBe(d, now, list);

  const work = async (what: () => Promise<string[]>) => {
    setBusy(true);
    const said = await what();
    setBusy(false);
    if (said.length === 0) onClose();
    else setRefused(said);
  };
  const save = () => {
    if (Object.keys(all).length > 0) return setTried(true);
    void work(() => alarms.saveRule(rule ? { ...ruleBody(d), version: rule.version } : ruleBody(d), rule?.id));
  };
  const field = (key: "limit" | "bit" | "deadband" | "delay" | "message", title: string, hint: string, over: React.InputHTMLAttributes<HTMLInputElement> = {}) => (
    <label className="door__field">
      {title}
      <input value={d[key]} aria-invalid={problems[key] !== undefined} onChange={(e) => set({ [key]: e.target.value })} {...over} />
      {problems[key] ? <span className="field__problem">{problems[key]}</span> : hint ? <span className="field__hint">{hint}</span> : null}
    </label>
  );

  return (
    <Dialog title={rule ? "Alarm" : "Add an alarm"} onClose={onClose}>
      <form className="dialog__form ruleform" onSubmit={(e) => { e.preventDefault(); save(); }}>
        <fieldset className="ruleform__fields" disabled={readOnly || busy}>
          <TagChoice
            readings={readings}
            chosen={d.tag}
            fixed={rule !== undefined || tag !== null}
            problem={problems.tag}
            onChoose={(r) => setDraft(r === null ? { ...d, tag: null } : { ...blankRule(r.path, r.value), severity: d.severity })}
          />
          {nothingFits && rule === undefined ? (
            <p className="field__problem">It holds text, and an alarm needs a number or something that is on or off.</p>
          ) : (
            <>
              <div className="step__pair">
                <label className="door__field">
                  When it
                  <select value={d.kind} onChange={(e) => set({ kind: e.target.value as Kind })}>
                    {kinds.map(([k, words]) => <option key={k} value={k}>{words}</option>)}
                  </select>
                </label>
                {d.kind === "above" || d.kind === "below" ? field("limit", now?.unit ? `Limit (${now.unit})` : "Limit", "", { inputMode: "decimal" }) : null}
                {d.kind === "bit" ? field("bit", "Bit", "Counted from 0.", { inputMode: "numeric" }) : null}
                {d.kind === "codes" ? (
                  <label className="door__field">
                    List of codes
                    <select value={d.codes ?? ""} onChange={(e) => set({ codes: e.target.value === "" ? null : Number(e.target.value) })}>
                      <option value="">Choose…</option>
                      {(alarms.tables ?? []).map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}
                    </select>
                    {problems.codes ? <span className="field__problem">{problems.codes}</span> : (alarms.tables ?? []).length === 0 ? (
                      <span className="field__hint">There are none yet. Make one under Codes first.</span>
                    ) : null}
                  </label>
                ) : null}
              </div>
              <fieldset className="choice">
                <legend>{d.kind === "codes" ? "How serious, when the list does not say" : "How serious"}</legend>
                {SEVERITIES.map((s) => (
                  <label key={s.severity}>
                    <input type="radio" name="severity" checked={d.severity === s.severity} onChange={() => set({ severity: s.severity })} />
                    <span><b>{s.name}</b><small>{s.about}</small></span>
                  </label>
                ))}
              </fieldset>
              <Folded title="Advanced" needed={["deadband", "delay", "message"].some((k) => problems[k] !== undefined)}>
                <div className="step__pair">
                  {field("delay", "Only after it has lasted (seconds)", "Empty is at once.", { inputMode: "numeric", placeholder: "0" })}
                  {d.kind === "above" || d.kind === "below"
                    ? field("deadband", "Over only when it is back by", "So that a value just at the limit is one alarm and not many.", { inputMode: "decimal", placeholder: "0" })
                    : null}
                </div>
                {field("message", "What it should say", "Empty says which tag and why.", { maxLength: 200 })}
              </Folded>
            </>
          )}
        </fieldset>

        {nothingFits ? null : (
          <p className="wizard__sum" role="status">
            <b>{sentence(d, list?.name, now?.unit)}</b>
            {now ? (
              <>
                <br />Now it is {label(now.value)}{now.unit ? ` ${now.unit}` : ""}{" "}
                {now.quality !== "good" ? <Pill tone={qualityTone(now.quality)}>{now.quality}</Pill>
                  : would === null ? null
                  : would ? <Pill tone="warn">That is an alarm at once</Pill>
                  : <Pill tone="ok">That is no alarm</Pill>}
              </>
            ) : null}
          </p>
        )}
        {rule && !rule.tag_exists ? <p className="field__problem">No line that runs has this tag any more, so nothing is watched.</p> : null}
        {refused.length > 0 ? <div className="door__error" role="alert">{refused.map((r) => <p key={r}>{r}</p>)}</div> : null}

        <div className="dialog__actions">
          {rule && !readOnly ? (
            <>
              <button type="button" className="form__remove-source" disabled={busy} onClick={() => void work(() => alarms.removeRule(rule.id))}>Delete</button>
              <button type="button" className="form__cancel" disabled={busy}
                onClick={() => void work(() => alarms.saveRule({ version: rule.version, enabled: !rule.enabled }, rule.id))}>
                {rule.enabled ? "Turn off" : "Turn on"}
              </button>
              <span className="ruleform__gap" />
            </>
          ) : null}
          <button type="button" className="form__cancel" onClick={onClose}>{readOnly ? "Close" : "Cancel"}</button>
          {readOnly ? null : (
            <button type="submit" className="door__submit" disabled={busy || (nothingFits && rule === undefined)}>{busy ? "Saving…" : rule ? "Save" : "Add"}</button>
          )}
        </div>
      </form>
    </Dialog>
  );
}
