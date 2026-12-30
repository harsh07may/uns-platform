import { useMemo, useState } from "react";
import { useAlarmHistory } from "../../data/useAlarms";
import { lasted, severityWord, tagName, valueOf, whoSaw, type Rule } from "../../lib/alarms";
import type { Connection } from "../../lib/connection";
import { when } from "../../lib/when";
import { Pill } from "../Pill";
import { Subject } from "./Subject";

const DAYS: [number, string][] = [[1, "Day"], [7, "Week"], [30, "Month"], [365, "Year"]];

/** What was wrong, for how long, and who took it on. */
export function History({
  rules,
  devices,
  onTag,
  onDevice,
  onUnauthorised,
}: {
  rules: Rule[];
  devices: Connection[];
  onTag: (path: string) => void;
  onDevice: (id: number) => void;
  onUnauthorised: () => void;
}) {
  const [days, setDays] = useState(7);
  /** A filter of the API and its value, as one choice. */
  const [about, setAbout] = useState("");
  // Fixed when it is chosen: a time that moved would ask again on every look.
  const query = useMemo(() => {
    const from = `from=${encodeURIComponent(new Date(Date.now() - days * 86_400_000).toISOString())}`;
    return about === "" ? from : `${from}&${about}`;
  }, [days, about]);
  const { alarms, more, error, older } = useAlarmHistory(onUnauthorised, query);
  const tags = [...new Set(rules.flatMap((r) => (r.tag === null ? [] : [r.tag])))].sort();

  return (
    <>
      <div className="page__bar">
        <label className="alarms__about">
          <span className="field__label">About</span>
          <select className="field__input" value={about} onChange={(e) => setAbout(e.target.value)}>
            <option value="">Everything</option>
            <option value="about=machines">Machines</option>
            <option value="about=platform">Platform</option>
            {devices.length > 0 ? (
              <optgroup label="Devices">
                {devices.map((d) => <option key={d.id} value={`device=${d.id}`}>{d.name}</option>)}
              </optgroup>
            ) : null}
            {tags.length > 0 ? (
              <optgroup label="Tags">
                {tags.map((t) => <option key={t} value={`subject=${encodeURIComponent(t)}`}>{tagName(t)} ({t})</option>)}
              </optgroup>
            ) : null}
          </select>
        </label>
        <div className="windows" role="group" aria-label="How far back">
          {DAYS.map(([n, label]) => (
            <button key={n} type="button" className={`windows__btn${n === days ? " is-on" : ""}`} aria-pressed={n === days} onClick={() => setDays(n)}>
              {label}
            </button>
          ))}
        </div>
      </div>
      <div className="card card--table">
        {error ? <p className="lines__empty" role="alert">The history could not be read: {error}</p> : null}
        {alarms === null ? (error ? null : <p className="lines__empty">Reading…</p>) : alarms.length === 0 ? (
          <p className="lines__empty">Nothing was wrong in this time.</p>
        ) : (
          <table className="table alarms">
            <thead><tr><th>Severity</th><th>What</th><th>Value</th><th>Began</th><th>Lasted</th><th>Acknowledged</th></tr></thead>
            <tbody>
              {alarms.map((a) => {
                const [tone, word] = severityWord(a.severity);
                return (
                  <tr key={a.id}>
                    <td data-label="Severity"><Pill tone={tone}>{word}</Pill></td>
                    <td data-label="What" className="table__long">{a.message}<Subject alarm={a} onTag={onTag} onDevice={onDevice} /></td>
                    <td data-label="Value" className="alarms__value">{valueOf(a)}</td>
                    <td data-label="Began" title={a.began_at}>
                      {when(a.began_at)}
                      {a.late ? <div className="lines__detail">arrived late</div> : null}
                    </td>
                    <td data-label="Lasted" title={a.ended_at ?? undefined}>
                      {a.ended_at === null ? "Still on" : lasted(a.began_at, a.ended_at)}
                      {a.end_reason ? <div className="lines__detail">ended because {a.end_reason}</div> : null}
                    </td>
                    <td data-label="Acknowledged" className="table__long">
                      {a.acked_by ? whoSaw(a.acked_by) : <span className="lines__unknown">{a.severity === "info" ? "not needed" : "nobody"}</span>}
                      {a.acked_at ? <div className="lines__detail">{when(a.acked_at)}{a.comment ? `: ${a.comment}` : ""}</div> : null}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>
      {more ? <button type="button" className="form__add" onClick={() => void older()}>Load older</button> : null}
    </>
  );
}
