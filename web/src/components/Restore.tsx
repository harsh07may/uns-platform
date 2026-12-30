import { useState } from "react";
import { lines, send } from "../data/client";
import { backupOf, restoredOf } from "../lib/backup";

/** The other way to begin: what another install was, from its backup. */
export function Restore({ onBack }: { onBack: () => void }) {
  const [backup, setBackup] = useState<unknown>(null);
  const [passphrase, setPassphrase] = useState("");
  const [message, setMessage] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<ReturnType<typeof restoredOf>>(null);

  if (done) {
    return (
      <div className="card door">
        <h1 className="door__title">Restored</h1>
        <p className="door__lede">{done.words}. Sign in with an email and password from before.</p>
        {done.todo.map((t) => (
          <p key={t} className="door__error">Still to do: {t}.</p>
        ))}
        <button type="button" className="door__submit" onClick={() => window.location.reload()}>
          Sign in
        </button>
      </div>
    );
  }
  return (
    <form
      className="card door"
      onSubmit={async (e) => {
        e.preventDefault();
        if (!backup || busy) return;
        setBusy(true);
        setMessage([]);
        const r = await send<unknown>({ method: "POST", path: "/v1/backup:restore", body: { passphrase, backup } });
        setBusy(false);
        if (!r.ok) return setMessage(lines(r.failure));
        const read = restoredOf(r.data);
        if (read) setDone(read);
        else setMessage(["The answer could not be read. Reload to see what is here."]);
      }}
    >
      <h1 className="door__title">Restore from a backup</h1>
      <p className="door__lede">This install is empty. It becomes what the backup was made from.</p>
      <label className="door__field">
        Backup file
        <input type="file" accept=".unsbackup,application/json" required
          onChange={async (e) => {
            const file = e.target.files?.[0];
            setBackup(null);
            setMessage([]);
            if (!file) return;
            const read = backupOf(await file.text());
            if ("error" in read) setMessage([read.error]);
            else setBackup(read.backup);
          }} />
      </label>
      <label className="door__field">
        Passphrase
        <input type="password" autoComplete="off" value={passphrase} required
          onChange={(e) => setPassphrase(e.target.value)} />
      </label>
      {message.map((m) => (
        <p key={m} className="door__error" role="alert">{m}</p>
      ))}
      <button className="door__submit" type="submit" disabled={busy || !backup || passphrase === ""}>
        {busy ? "Restoring…" : "Restore"}
      </button>
      <button type="button" className="door__other" onClick={onBack}>
        Set up a new platform instead
      </button>
    </form>
  );
}
