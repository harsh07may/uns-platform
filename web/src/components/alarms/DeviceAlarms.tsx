import { useMemo, useState } from "react";
import { useAlarmHistory, type Alarms } from "../../data/useAlarms";
import { lasted, readMinutes, severityWord } from "../../lib/alarms";
import { when } from "../../lib/when";
import { Pill } from "../Pill";

const DAYS = 30;

/** When a device was away, and whether somebody should hear when it is silent. */
export function DeviceAlarms({ id, alarms, canWrite, onUnauthorised }: { id: number; alarms: Alarms; canWrite: boolean; onUnauthorised: () => void }) {
  // Asked again when something about it begins or ends.
  const on = (alarms.open?.alarms ?? []).filter((a) => a.device_id === id).map((a) => `${a.id}${a.ended_at ?? ""}`).join();
  const query = useMemo(() => `device=${id}&from=${encodeURIComponent(new Date(Date.now() - DAYS * 86_400_000).toISOString())}`, [id]);
  const { alarms: was, more, error, older } = useAlarmHistory(onUnauthorised, query, on);
  const rule = alarms.rules?.find((r) => r.connection_id === id);
  return (
    <section className="card">
      <h2 className="card__title">Alarms</h2>
      <div className="step">
        {alarms.rules === null ? null : <Silent key={rule?.version ?? 0} id={id} rule={rule} alarms={alarms} canWrite={canWrite} />}
        {error ? <p className="field__problem">What happened before could not be read: {error}</p> : null}
        {was?.length === 0 ? <p className="field__hint">No time away is recorded in the last {DAYS} days.</p> : null}
      </div>
      {was && was.length > 0 ? (
        <div className="card--table">
          <table className="table alarms">
            <thead><tr><th>In the last {DAYS} days</th><th>Began</th><th>Lasted</th></tr></thead>
            <tbody>
              {was.map((a) => (
                <tr key={a.id}>
                  <td data-label="What" className="table__long"><Pill tone={severityWord(a.severity)[0]}>{a.message}</Pill></td>
                  <td data-label="Began" title={a.began_at}>{when(a.began_at)}</td>
                  <td data-label="Lasted">
                    {a.ended_at === null ? "Still on" : lasted(a.began_at, a.ended_at)}
                    {a.end_reason ? <div className="lines__detail">ended because {a.end_reason}</div> : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          {more ? <p className="lines__empty"><button type="button" className="link" onClick={() => void older()}>Load older</button></p> : null}
        </div>
      ) : null}
    </section>
  );
}

/** Connected and silent is not always wrong, so it is asked for. */
function Silent({ id, rule, alarms, canWrite }: { id: number; rule: NonNullable<Alarms["rules"]>[number] | undefined; alarms: Alarms; canWrite: boolean }) {
  const [minutes, setMinutes] = useState(rule ? String(rule.delay_s / 60) : "");
  const [wrong, setWrong] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const stored = rule ? String(rule.delay_s / 60) : "";
  const save = async () => {
    const empty = minutes.trim() === "";
    const seconds = readMinutes(minutes);
    if (!empty && seconds === null) return setWrong(["A number of minutes from 1 to 10080, which is a week"]);
    setBusy(true);
    const said = !empty
      ? await alarms.saveRule(
          rule
            ? { version: rule.version, delay_s: seconds, enabled: true }
            : { kind: "no_data", connection_id: id, delay_s: seconds, severity: "warning" },
          rule?.id,
        )
      : rule ? await alarms.removeRule(rule.id) : [];
    setBusy(false);
    setWrong(said);
  };
  return (
    <form className="silent" onSubmit={(e) => { e.preventDefault(); void save(); }}>
      <label>
        Alarm when nothing arrives for{" "}
        <input inputMode="numeric" value={minutes} disabled={!canWrite || busy} placeholder="off" aria-invalid={wrong.length > 0} onChange={(e) => setMinutes(e.target.value)} />{" "}
        minutes
      </label>
      {canWrite && minutes.trim() !== stored ? <button type="submit" className="form__add" disabled={busy}>{minutes.trim() === "" ? "Turn off" : "Save"}</button> : null}
      <p className={wrong.length > 0 ? "field__problem" : "field__hint"} role="status">
        {wrong.length > 0 ? wrong.join(". ") : "For a device that is connected and sends nothing. Losing the connection is an alarm by itself, after a minute."}
      </p>
    </form>
  );
}
