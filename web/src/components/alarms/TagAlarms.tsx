import { useState } from "react";
import type { Alarms } from "../../data/useAlarms";
import { lasted, ruleSentence, severityWord, type Rule } from "../../lib/alarms";
import type { Reading } from "../../types/api";
import { Pill } from "../Pill";
import { RuleForm } from "./RuleForm";

/** What is an alarm on this tag, and whether it is one now. */
export function TagAlarms({ reading, readings, alarms, canWrite }: { reading: Reading; readings: Reading[]; alarms: Alarms; canWrite: boolean }) {
  const [form, setForm] = useState<Rule | "new" | null>(null);
  const rules = (alarms.rules ?? []).filter((r) => r.tag === reading.path);
  const open = (alarms.open?.alarms ?? []).filter((a) => a.about === "tag" && a.subject === reading.path && a.ended_at === null);
  if (rules.length === 0 && open.length === 0 && !canWrite) return null;
  return (
    <section className="card tagalarms" aria-label="Alarms on this tag">
      <h2>Alarms</h2>
      <ul>
        {open.map((a) => (
          <li key={`a${a.id}`}><Pill tone={severityWord(a.severity)[0]}>{a.message}</Pill> for {lasted(a.began_at, Date.now())}</li>
        ))}
        {rules.map((r) => (
          <li key={r.id}>
            <button type="button" className="link" onClick={() => setForm(r)}>
              {ruleSentence(r, alarms.tables?.find((t) => t.id === r.code_table_id)?.name, reading.unit)}
            </button>
            {r.enabled ? null : " (off)"}
          </li>
        ))}
        {rules.length === 0 && open.length === 0 ? <li className="field__hint">Nothing about this tag is an alarm.</li> : null}
      </ul>
      {canWrite ? <button type="button" className="form__add" onClick={() => setForm("new")}>Add an alarm</button> : null}
      {form ? (
        <RuleForm alarms={alarms} readings={readings} rule={form === "new" ? undefined : form} tag={reading.path} readOnly={!canWrite} onClose={() => setForm(null)} />
      ) : null}
    </section>
  );
}
