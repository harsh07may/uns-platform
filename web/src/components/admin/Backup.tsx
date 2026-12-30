import { useEffect, useState } from "react";
import { lines, send, shouldRaiseGate } from "../../data/client";
import { fileName, passphraseProblem } from "../../lib/backup";
import { when } from "../../lib/when";

/** The whole install as one encrypted file. */
export function Backup({ onUnauthorised }: { onUnauthorised: () => void }) {
  const [last, setLast] = useState<string | null | undefined>(undefined);
  const [one, setOne] = useState("");
  const [again, setAgain] = useState("");
  const [message, setMessage] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [made, setMade] = useState(0);

  useEffect(() => {
    void send<{ last: string | null }>({ path: "/v1/backup" }).then((r) => {
      if (r.ok) setLast(r.data.last);
      else if (shouldRaiseGate(r.failure)) onUnauthorised();
    });
  }, [made, onUnauthorised]);

  const problem = passphraseProblem(one, again);
  return (
    <section className="admin card transfer">
      <h2 className="transfer__title">Backup</h2>
      <p className="page__hint">
        Devices and their passwords, lines, integrations, alarms, people, API tokens and the audit
        trail (its newest 20,000 entries), encrypted with a passphrase. Not the stored values: those are backed up with the
        database. To restore, start an empty install and choose the file on its first screen.
      </p>
      {last === undefined ? null : (
        <p className="page__hint">{last ? `The last backup was made ${when(last)}.` : "No backup has been made yet."}</p>
      )}
      <form
        className="transfer__form"
        onSubmit={async (e) => {
          e.preventDefault();
          if (problem || busy) return;
          setBusy(true);
          setMessage([]);
          const r = await send<{ made_at: string }>({ method: "POST", path: "/v1/backup", body: { passphrase: one } });
          setBusy(false);
          if (!r.ok) {
            if (shouldRaiseGate(r.failure)) onUnauthorised();
            return setMessage(lines(r.failure));
          }
          const url = URL.createObjectURL(new Blob([JSON.stringify(r.data)], { type: "application/json" }));
          const link = document.createElement("a");
          link.href = url;
          link.download = fileName(r.data.made_at);
          link.click();
          URL.revokeObjectURL(url);
          setOne("");
          setAgain("");
          setMade((n) => n + 1);
        }}
      >
        <label className="door__field">Passphrase
          <input type="password" autoComplete="new-password" value={one} onChange={(e) => setOne(e.target.value)} />
          <span className="field__hint">Without it the file cannot be opened, and nobody can reset it.</span>
        </label>
        <label className="door__field">The same again
          <input type="password" autoComplete="new-password" value={again} onChange={(e) => setAgain(e.target.value)} />
        </label>
        {one && problem ? <p className="door__error">{problem}</p> : null}
        {message.map((m) => (
          <p key={m} className="door__error" role="alert">{m}</p>
        ))}
        <button type="submit" className="form__publish transfer__go" disabled={busy || problem !== null}>
          {busy ? "Making it…" : "Make a backup"}
        </button>
      </form>
    </section>
  );
}
