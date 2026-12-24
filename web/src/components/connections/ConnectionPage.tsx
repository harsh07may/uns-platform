import { useEffect, useMemo, useState } from "react";
import type { Connections, Saved } from "../../data/useConnections";
import { deviceOf } from "../../data/useDevice";
import {
  addressOf, draftOf, kindOf, losses, passwordOf, settingsOf, signalProblems, statusWord, whereProblems,
  type Connection, type Draft, type Loss,
} from "../../lib/connection";
import { when } from "../../lib/when";
import { Dialog } from "../Dialog";
import { Pill } from "../Pill";
import { Reason } from "./Reason";
import { What } from "./What";
import { Where } from "./Where";

type Asking = { loses: Loss[]; again: () => Promise<Saved>; what: string };

/** One device: how it is doing, and everything about it that can be changed. */
export function ConnectionPage({
  id,
  connections,
  canWrite,
  onUnauthorised,
  onGone,
}: {
  id: number;
  connections: Connections;
  canWrite: boolean;
  onUnauthorised: () => void;
  onGone: () => void;
}) {
  const [stored, setStored] = useState<Connection | null>(null);
  const [missing, setMissing] = useState(false);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [tried, setTried] = useState(false);
  const [message, setMessage] = useState<string[]>([]);
  const [asking, setAsking] = useState<Asking | null>(null);
  const [deleting, setDeleting] = useState(false);
  const device = useMemo(() => deviceOf(onUnauthorised, id, stored?.settings), [onUnauthorised, id, stored]);
  const { get } = connections;

  const show = (c: Connection) => {
    setStored(c);
    setDraft(draftOf(c));
    setTried(false);
  };
  useEffect(() => {
    let live = true;
    void get(id).then((c) => {
      if (!live) return;
      if (c === null) setMissing(true);
      else show(c);
    });
    return () => {
      live = false;
    };
  }, [get, id]);

  if (missing) return <main className="page"><p className="lines__empty">There is no such device. It may have been deleted.</p></main>;
  if (stored === null || draft === null) return <main className="page"><p className="lines__empty">Reading…</p></main>;

  // The list is asked again every few seconds; the page is not, or it would
  // overwrite what somebody is typing.
  const live = connections.list?.find((c) => c.id === id) ?? stored;
  const [tone, word] = statusWord(live.status.state);
  const problems = { ...whereProblems(draft, stored.has_password), ...signalProblems(draft) };
  const before = draftOf(stored);
  const dirty = JSON.stringify(draft) !== JSON.stringify(before);

  const finish = (r: Saved, what: string, again: () => Promise<Saved>) => {
    setMessage([]);
    if (r.ok) {
      setAsking(null);
      if (r.connection) show(r.connection);
      else onGone();
    } else if (r.loses.length > 0) setAsking({ loses: r.loses, again, what });
    else {
      setAsking(null);
      setMessage(r.problems.length > 0 ? r.problems : [r.error]);
    }
  };
  const update = async (over: object, what: string) => {
    const send = (confirm: boolean) => connections.update(id, { version: stored.version, ...over }, confirm);
    finish(await send(false), what, () => send(true));
  };
  const save = () => {
    if (Object.keys(problems).length > 0 || draft.name.trim() === "") return setTried(true);
    return update(
      {
        name: draft.name,
        settings: settingsOf(draft, stored.settings),
        signals: draft.signals,
        password: passwordOf(draft, stored.has_password),
      },
      "Save",
    );
  };

  return (
    <main className="page connection">
      <div className="page__bar">
        <div className="connection__is">
          <h2>{stored.name}</h2>
          <Pill tone={tone}>{word}</Pill>
          <span className="facts">
            <span className="fact">{kindOf(stored.protocol).name} at <b>{addressOf(stored)}</b></span>
            {live.status.since ? <span className="fact">since <b>{when(live.status.since)}</b></span> : null}
          </span>
        </div>
        {canWrite ? (
          <div className="connection__do">
            <button type="button" className="form__cancel" onClick={() => void update({ enabled: !stored.enabled }, stored.enabled ? "Turn off" : "Turn on")}>
              {stored.enabled ? "Turn off" : "Turn on"}
            </button>
            <button type="button" className="form__remove-source" onClick={() => setDeleting(true)}>Delete</button>
          </div>
        ) : null}
      </div>
      {live.status.detail ? <div className="notice"><span className="notice__bar" aria-hidden="true" /><Reason text={live.status.detail} /></div> : null}

      {live.status.state === "not_connected" && canWrite ? (
        <p className="page__hint">It is tried again every few seconds. <b>Test connection</b> says what is in the way.</p>
      ) : null}

      <fieldset className="connection__form" disabled={!canWrite}>
        <section className="card">
          <h2 className="card__title">What to collect</h2>
          <What draft={draft} change={setDraft} problems={tried ? problems : {}} device={device} hasPassword={stored.has_password} />
        </section>
        <section className="card">
          <h2 className="card__title">Name and address</h2>
          <div className="step step--name">
            <label className="door__field">
              Name
              <input value={draft.name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} />
              <span className="field__hint">
                Raw topics keep calling it <code>{stored.key}</code>, so lines that use it are not affected.
              </span>
            </label>
          </div>
          <Where draft={draft} change={setDraft} problems={tried ? problems : {}} device={device} hasPassword={stored.has_password} />
        </section>
      </fieldset>

      {canWrite && (dirty || message.length > 0) ? (
        <div className="savebar" role="region" aria-label="Unsaved changes">
          <span className={message.length > 0 || (tried && Object.keys(problems).length > 0) ? "door__error" : undefined} role="status">
            {message.length > 0
              ? message.join(". ")
              : tried && Object.keys(problems).length > 0
                ? Object.values(problems)[0]
                : "Not saved yet"}
          </span>
          <button type="button" className="form__cancel" onClick={() => { setDraft(before); setMessage([]); setTried(false); }}>Undo</button>
          <button type="button" className="form__publish" onClick={() => void save()}>Save changes</button>
        </div>
      ) : null}

      {deleting ? (
        <Dialog title={`Delete ${stored.name}?`} onClose={() => setDeleting(false)}>
          <p className="door__lede">It is no longer read. What it has sent so far stays in the history.</p>
          <div className="dialog__actions">
            <button type="button" className="form__cancel" onClick={() => setDeleting(false)}>Cancel</button>
            <button type="button" className="door__submit is-danger"
              onClick={async () => {
                setDeleting(false);
                const send = (confirm: boolean) => connections.remove(id, confirm);
                finish(await send(false), "Delete", () => send(true));
              }}>
              Delete
            </button>
          </div>
        </Dialog>
      ) : null}
      {asking ? (
        <Dialog title="A running line uses this" onClose={() => setAsking(null)}>
          <p className="door__lede">These would stop getting values:</p>
          <ul className="losses">
            {losses(asking.loses, stored).map((l) => <li key={l.root}><b>{l.root}</b><span>{l.signals.join(", ")}</span></li>)}
          </ul>
          <div className="dialog__actions">
            <button type="button" className="form__cancel" onClick={() => setAsking(null)}>Keep it as it is</button>
            <button type="button" className="door__submit is-danger"
              onClick={async () => finish(await asking.again(), asking.what, asking.again)}>
              {asking.what} anyway
            </button>
          </div>
        </Dialog>
      ) : null}
    </main>
  );
}
