import { useState } from "react";
import type { Alarms } from "../../data/useAlarms";
import { ruleSentence, severityWord, type Rule } from "../../lib/alarms";
import type { Reading } from "../../types/api";
import { Pill } from "../Pill";
import { RuleForm } from "./RuleForm";

/** What counts as wrong. */
export function Rules({
  alarms,
  readings,
  canWrite,
  onAdd,
  onDevice,
}: {
  alarms: Alarms;
  readings: Reading[];
  canWrite: boolean;
  onAdd: () => void;
  onDevice: (id: number) => void;
}) {
  const [editing, setEditing] = useState<Rule | null>(null);
  const { rules, tables, error } = alarms;
  if (rules === null) return <p className="lines__empty">{error ? `The rules could not be read: ${error}` : "Reading…"}</p>;
  // One about nothing arriving belongs to its device, and is changed there.
  const open = (r: Rule) => (r.connection_id !== null ? onDevice(r.connection_id) : setEditing(r));
  return (
    <>
      <div className="page__bar">
        <div className="facts">
          <span className="fact"><b>{rules.length}</b> {rules.length === 1 ? "rule" : "rules"}</span>
          <span className="fact">devices that lose their connection need none</span>
        </div>
        {canWrite ? <button type="button" className="form__publish" onClick={onAdd}>Add an alarm</button> : null}
      </div>
      {rules.length === 0 ? (
        <p className="lines__empty">There are none yet. A rule says when a tag is an alarm, and how serious that is.</p>
      ) : (
        <div className="card card--table">
          <table className="table table--links">
            <thead><tr><th>Severity</th><th>Alarm</th><th>About</th><th>State</th></tr></thead>
            <tbody>
              {rules.map((r) => {
                const [tone, word] = severityWord(r.severity);
                const list = tables?.find((t) => t.id === r.code_table_id)?.name;
                const says = ruleSentence(r, list, readings.find((x) => x.path === r.tag)?.unit);
                return (
                  <tr key={r.id} onClick={() => open(r)}>
                    <td data-label="Severity"><Pill tone={tone}>{word}</Pill></td>
                    <td data-label="Alarm" className="table__long">
                      <button type="button" className="link" onClick={(e) => { e.stopPropagation(); open(r); }}>{says}</button>
                      {r.message ? <div className="lines__detail">It says “{r.message}”</div> : null}
                    </td>
                    <td data-label="About" className="table__long">{r.tag ? <code>{r.tag}</code> : r.device}</td>
                    <td data-label="State">
                      {!r.enabled ? <Pill tone="neutral">Off</Pill> : r.tag_exists ? <Pill tone="ok">Watched</Pill> : <Pill tone="warn">Its tag is gone</Pill>}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
      {editing ? <RuleForm key={editing.id} alarms={alarms} readings={readings} rule={editing} tag={editing.tag} readOnly={!canWrite} onClose={() => setEditing(null)} /> : null}
    </>
  );
}
