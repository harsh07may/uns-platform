import { useState } from "react";
import { useTransfer } from "../../data/useTransfer";
import { choosable, groupsOf, notes, outcome, words, type Checked } from "../../lib/bundle";

const WHAT = [
  { key: "connections", title: "Devices" },
  { key: "lines", title: "Lines" },
  { key: "integrations", title: "Integrations" },
  { key: "alarms", title: "Alarm rules" },
];

/** The setup out as one file, and back in. */
export function Transfer({ onUnauthorised }: { onUnauthorised: () => void }) {
  return (
    <div className="stack">
      <Export />
      <Import onUnauthorised={onUnauthorised} />
    </div>
  );
}

function Export() {
  const [left, setLeft] = useState<Set<string>>(new Set());
  const what = WHAT.filter((w) => !left.has(w.key)).map((w) => w.key).join(",");
  return (
    <section className="admin card transfer">
      <h2 className="transfer__title">Export</h2>
      <p className="page__hint">
        The setup of this install as one file, to set up another one with. No password is in it, and
        of a webhook's address only the host. Of a line, the version that runs.
      </p>
      <div className="transfer__what">
        {WHAT.map((w) => (
          <label key={w.key}>
            <input
              type="checkbox"
              checked={!left.has(w.key)}
              onChange={(e) =>
                setLeft((now) => {
                  const next = new Set(now);
                  if (e.target.checked) next.delete(w.key);
                  else next.add(w.key);
                  return next;
                })
              }
            />
            {w.title}
          </label>
        ))}
      </div>
      {what ? (
        <a className="form__publish transfer__go" href={`/v1/bundle?what=${what}`} download="setup.json">
          Download
        </a>
      ) : (
        <p className="page__hint">Tick something to export.</p>
      )}
    </section>
  );
}

function Import({ onUnauthorised }: { onUnauthorised: () => void }) {
  const { checked, chosen, problems, busy, open, tick, bringIn } = useTransfer(onUnauthorised);
  return (
    <section className="admin card transfer">
      <h2 className="transfer__title">Import</h2>
      <p className="page__hint">
        Choose a file to see what it would change here. Nothing is changed until you say so, and
        nothing is ever deleted.
      </p>
      <input
        type="file"
        accept="application/json,.json"
        aria-label="A file of a setup"
        onChange={async (e) => {
          const picked = e.target.files?.[0];
          // So that choosing the same file again reads it again.
          const input = e.target;
          if (picked) await open(await picked.text());
          input.value = "";
        }}
      />
      {problems.map((p) => (
        <p key={p} className="door__error" role="alert">{p}</p>
      ))}
      {busy ? <p className="lines__empty">Reading…</p> : null}
      {checked?.imported ? <Done checked={checked} chosen={chosen} /> : null}
      {checked && !checked.imported ? (
        <>
          {groupsOf(checked.items).map((group) => (
            <div key={group.title} className="card--table">
              <table className="table">
                <thead>
                  <tr><th>{group.title}</th><th>Here it is</th></tr>
                </thead>
                <tbody>
                  {group.items.map((item) => (
                    <tr key={item.id} className={item.status === "refused" ? "table__row--attention" : undefined}>
                      <td data-label={group.title} className="table__long">
                        <label className="transfer__pick">
                          <input
                            type="checkbox"
                            disabled={!choosable(item)}
                            checked={chosen.has(item.id)}
                            onChange={(e) => tick(item.id, e.target.checked)}
                          />
                          {item.name}
                        </label>
                      </td>
                      <td data-label="Here it is" className="table__long">
                        {words(item)}
                        {notes(item).map((n) => (
                          <div key={n} className="lines__detail">{n}</div>
                        ))}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ))}
          {checked.items.length === 0 ? <p className="lines__empty">The file holds nothing.</p> : null}
          <button type="button" className="form__publish transfer__go" disabled={busy || chosen.size === 0} onClick={bringIn}>
            Import {chosen.size}
          </button>
        </>
      ) : null}
    </section>
  );
}

function Done({ checked, chosen }: { checked: Checked; chosen: Set<string> }) {
  const done = outcome(checked, chosen);
  return (
    <div role="status">
      <p>Imported {done.brought}.</p>
      {done.failed.map((item) => (
        <p key={item.id} className="door__error">{item.name}: {words(item)}</p>
      ))}
      {done.todo.length > 0 ? (
        <>
          <p>Left to do by hand:</p>
          <ul>
            {done.todo.map((t, i) => (
              <li key={i}>{t}</li>
            ))}
          </ul>
        </>
      ) : null}
    </div>
  );
}
