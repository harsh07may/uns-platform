import { useState } from "react";
import type { Alarms } from "../../data/useAlarms";
import { inOrder, lasted, needsSomebody, nothing, severityWord, valueOf, whoSaw, type Alarm } from "../../lib/alarms";
import { when } from "../../lib/when";
import type { Reading } from "../../types/api";
import { Pill } from "../Pill";
import { Acknowledge } from "./Acknowledge";
import { Subject } from "./Subject";

/** What is wrong now, and what nobody has said they saw. */
export function Now({
  alarms,
  readings,
  canAcknowledge,
  onAdd,
  untold,
  onTag,
  onDevice,
}: {
  alarms: Alarms;
  readings: Reading[];
  canAcknowledge: boolean;
  /** `null` for somebody who may not. */
  onAdd: (() => void) | null;
  /** Set when nobody is notified: what to do about it, or that somebody else can. */
  untold: (() => void) | "somebody else" | null;
  onTag: (path: string) => void;
  onDevice: (id: number) => void;
}) {
  const [seen, setSeen] = useState<Alarm[] | null>(null);
  const { open, rules, error } = alarms;
  if (open === null || rules === null) return <p className="lines__empty">{error ? `The alarms could not be read: ${error}` : "Reading…"}</p>;

  const list = inOrder(open.alarms);
  const waiting = list.filter(needsSomebody);
  const why = nothing(list, open.watching, rules.length);
  const watched = rules.filter((r) => r.enabled && r.tag_exists).length;
  const groups: [string, Alarm[]][] = [
    ["Machines", list.filter((a) => a.about === "tag")],
    ["Platform", list.filter((a) => a.about !== "tag")],
  ];

  return (
    <>
      {error ? <p className="door__error" role="alert">This may be out of date: {error}</p> : null}
      {why === "no rules" ? (
        <section className="card nothing">
          <h2>Nothing on your machines is watched yet</h2>
          <p>
            Say what is an alarm: a temperature above a limit, a fault bit that comes on, or a code from a list. Devices that lose
            their connection are here by themselves.
            {onAdd ? "" : " Somebody with the editor role can set that up."}
          </p>
          {onAdd ? <button type="button" className="form__publish" onClick={onAdd}>Add an alarm</button> : null}
        </section>
      ) : null}
      {why === "all is well" ? (
        <section className="card nothing">
          <Pill tone="ok">Nothing is wrong</Pill>
          <p>
            {watched === 1 ? "One rule is" : `${watched} rules are`} being watched, and so are all
            devices.
          </p>
        </section>
      ) : null}
      {why === "away" ? <p className="lines__empty">Nothing was wrong when it was last watching.</p> : null}

      {list.length > 0 ? (
        <div className="page__bar">
          <div className="facts">
            <span className="fact"><b>{open.total}</b> {open.total === 1 ? "alarm" : "alarms"}</span>
            <span className="fact"><b>{waiting.length}</b> not acknowledged</span>
            {open.total > list.length ? <span className="fact">the newest {list.length} are shown</span> : null}
          </div>
          {canAcknowledge && waiting.length > 1 ? (
            <button type="button" className="form__cancel" onClick={() => setSeen(waiting)}>Acknowledge all {waiting.length}</button>
          ) : null}
        </div>
      ) : null}

      {groups.map(([title, group]) => group.length === 0 ? null : (
        <div className="card card--table" key={title}>
          <h2 className="card__title">{title}</h2>
          <table className="table alarms">
            <thead><tr><th>Severity</th><th>What</th><th>Value</th><th>Since</th><th>Acknowledged</th></tr></thead>
            <tbody>
              {group.map((a) => {
                const [tone, word] = severityWord(a.severity);
                const now = a.about === "tag" ? readings.find((r) => r.path === a.subject) : undefined;
                return (
                  <tr key={a.id} className={needsSomebody(a) ? "table__row--attention" : undefined}>
                    <td data-label="Severity">
                      {a.ended_at === null ? <Pill tone={tone}>{word}</Pill>
                        : <><Pill tone="ok">Over</Pill><div className="lines__detail">was {word.toLowerCase()}</div></>}
                    </td>
                    <td data-label="What" className="table__long">
                      <b>{a.message}</b>
                      <Subject alarm={a} onTag={onTag} onDevice={onDevice} />
                      {now !== undefined && now.quality !== "good" && a.ended_at === null ? (
                        <div className="lines__detail">Its value is not known since {when(now.ts)}, so this may be over.</div>
                      ) : null}
                    </td>
                    <td data-label="Value" className="alarms__value">{valueOf(a)}</td>
                    <td data-label="Since" title={a.began_at}>
                      {when(a.began_at)}
                      <div className="lines__detail">
                        {a.ended_at === null ? `for ${lasted(a.began_at, Date.now())}` : `over after ${lasted(a.began_at, a.ended_at)}`}
                        {a.late ? ", arrived late" : ""}
                      </div>
                    </td>
                    <td data-label="Acknowledged" className="table__long">
                      {a.acked_at !== null ? (
                        <>
                          {whoSaw(a.acked_by ?? "")}
                          <div className="lines__detail">{when(a.acked_at)}{a.comment ? `: ${a.comment}` : ""}</div>
                        </>
                      ) : needsSomebody(a) && canAcknowledge ? (
                        <button type="button" className="form__cancel" onClick={() => setSeen([a])}>Acknowledge</button>
                      ) : needsSomebody(a) ? "Nobody yet" : <span className="lines__unknown">not needed</span>}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      ))}

      {untold !== null ? (
        <p className="page__hint">
          Nobody is told when something goes wrong; it is only shown here.{" "}
          {untold === "somebody else" ? "Somebody with the editor role can change that." : (
            <button type="button" className="link" onClick={untold}>Notify somebody</button>
          )}
        </p>
      ) : null}

      {seen !== null ? <Acknowledge alarms={seen} acknowledge={alarms.acknowledge} onClose={() => setSeen(null)} /> : null}
    </>
  );
}
