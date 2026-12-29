import { useState } from "react";
import type { Alarms } from "../../data/useAlarms";
import { readCodes, writeCodes, type CodeTable } from "../../lib/alarms";
import { Dialog } from "../Dialog";

/** What the numbers a machine shows mean. */
export function Codes({ alarms, canWrite }: { alarms: Alarms; canWrite: boolean }) {
  const [editing, setEditing] = useState<CodeTable | "new" | null>(null);
  const { tables, error } = alarms;
  if (tables === null) return <p className="lines__empty">{error ? `The lists could not be read: ${error}` : "Reading…"}</p>;
  const add = canWrite ? <button type="button" className="form__publish" onClick={() => setEditing("new")}>Add a list</button> : null;
  return (
    <>
      {tables.length === 0 ? (
        <section className="card nothing">
          <h2>What do the codes of your machines mean?</h2>
          <p>
            Many machines say what is wrong as a number. Paste the list from the manual or a spreadsheet, and an alarm says “Motor too
            hot” and not “code 17”.
          </p>
          {add}
        </section>
      ) : (
        <>
          <div className="page__bar"><div className="facts"><span className="fact"><b>{tables.length}</b> {tables.length === 1 ? "list" : "lists"}</span></div>{add}</div>
          <div className="card card--table">
            <table className="table table--links">
              <thead><tr><th>Name</th><th>Codes</th><th>The value is</th><th>Used by</th></tr></thead>
              <tbody>
                {tables.map((t) => (
                  <tr key={t.id} onClick={() => setEditing(t)}>
                    <td data-label="Name"><button type="button" className="link" onClick={(e) => { e.stopPropagation(); setEditing(t); }}>{t.name}</button></td>
                    <td data-label="Codes">{t.entries.length}</td>
                    <td data-label="The value is">{t.reads === "bits" ? "bits, each a code" : "one code"}</td>
                    <td data-label="Used by">{t.rules === 0 ? "nothing yet" : t.rules === 1 ? "1 alarm" : `${t.rules} alarms`}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </>
      )}
      {editing ? <CodeForm alarms={alarms} table={editing === "new" ? null : editing} readOnly={!canWrite} onClose={() => setEditing(null)} /> : null}
    </>
  );
}

function CodeForm({ alarms, table, readOnly, onClose }: { alarms: Alarms; table: CodeTable | null; readOnly: boolean; onClose: () => void }) {
  const [name, setName] = useState(table?.name ?? "");
  const [reads, setReads] = useState<CodeTable["reads"]>(table?.reads ?? "number");
  const [typed, setTyped] = useState(() => (table ? writeCodes(table.entries) : ""));
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<string[]>([]);
  const { entries, wrong } = readCodes(typed);

  const work = async (what: () => Promise<string[]>) => {
    setBusy(true);
    const said = await what();
    setBusy(false);
    if (said.length === 0) onClose();
    else setRefused(said);
  };
  return (
    <Dialog title={table ? table.name : "Add a list of codes"} onClose={onClose}>
      <form className="dialog__form ruleform" onSubmit={(e) => {
        e.preventDefault();
        void work(() => alarms.saveTable({ name: name.trim(), reads, entries, ...(table ? { version: table.version } : {}) }, table?.id));
      }}>
        <fieldset className="ruleform__fields" disabled={readOnly || busy}>
          <label className="door__field">
            Name
            <input autoFocus={table === null} value={name} maxLength={100} placeholder="Press faults" onChange={(e) => setName(e.target.value)} />
          </label>
          <fieldset className="choice">
            <legend>What the machine shows</legend>
            <label>
              <input type="radio" name="reads" checked={reads === "number"} onChange={() => setReads("number")} />
              <span><b>One code</b><small>The value is the code, and 0 is none.</small></span>
            </label>
            <label>
              <input type="radio" name="reads" checked={reads === "bits"} onChange={() => setReads("bits")} />
              <span><b>Bits</b><small>Each bit is a fault of its own, counted from 0. Several can be on.</small></span>
            </label>
          </fieldset>
          <label className="door__field">
            Codes
            <textarea rows={10} spellCheck={false} value={typed} placeholder={"17; Motor too hot; critical\n18; Door open; warning\n19; Ready; none"} onChange={(e) => setTyped(e.target.value)} />
            <span className="field__hint">
              One on a line: the number, what it means and, if you like, critical, warning, info, or none when nothing is wrong. Paste
              it from a spreadsheet, or type it with ; or , between.
            </span>
          </label>
        </fieldset>
        <div className="wizard__sum" role="status">
          <b>{entries.length === 1 ? "1 code" : `${entries.length} codes`}</b>
          {wrong.length > 0 ? (
            <ul className="ruleform__wrong">
              {wrong.slice(0, 5).map((w) => <li key={w.line}>Line {w.line}, “{w.text.slice(0, 60)}”: {w.why}</li>)}
              {wrong.length > 5 ? <li>and {wrong.length - 5} more</li> : null}
            </ul>
          ) : null}
        </div>
        {refused.length > 0 ? <div className="door__error" role="alert">{refused.map((r) => <p key={r}>{r}</p>)}</div> : null}
        <div className="dialog__actions">
          {table && !readOnly ? (
            <>
              <button type="button" className="form__remove-source" disabled={busy} onClick={() => void work(() => alarms.removeTable(table.id))}>Delete</button>
              <span className="ruleform__gap" />
            </>
          ) : null}
          <button type="button" className="form__cancel" onClick={onClose}>{readOnly ? "Close" : "Cancel"}</button>
          {readOnly ? null : (
            <button type="submit" className="door__submit" disabled={busy || name.trim() === "" || entries.length === 0 || wrong.length > 0}>
              {busy ? "Saving…" : table ? "Save" : "Add"}
            </button>
          )}
        </div>
      </form>
    </Dialog>
  );
}
