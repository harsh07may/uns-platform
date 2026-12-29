import { useState } from "react";
import { asked, kept, size } from "../../data/storage";
import { useStorage } from "../../data/useStorage";
import { when } from "../../lib/when";
import { Dialog, DialogActions } from "../Dialog";

export function Storage({ onUnauthorised }: { onUnauthorised: () => void }) {
  const { storage, error, save } = useStorage(onUnauthorised);
  const [changing, setChanging] = useState(false);
  return (
    <div className="stack">
      <div className="page__bar">
        <p className="page__hint">
          Every reading is stored. Hourly summaries of the numbers are kept after the readings
          are deleted.
        </p>
        {storage ? (
          <button type="button" className="form__publish" onClick={() => setChanging(true)}>
            Change
          </button>
        ) : null}
      </div>
      <section className="admin card">
        {error ? <p className="door__error">{error}</p> : null}
        {storage ? (
          <div className="card--table">
            <table className="table">
              <thead>
                <tr><th>Readings are kept</th><th>Oldest reading</th><th>Space used</th></tr>
              </thead>
              <tbody>
                <tr>
                  <td data-label="Readings are kept">{kept(storage.keep_days)}</td>
                  <td data-label="Oldest reading">{storage.oldest ? when(storage.oldest) : "none yet"}</td>
                  <td data-label="Space used">{size(storage.bytes)}</td>
                </tr>
              </tbody>
            </table>
          </div>
        ) : error ? null : <p className="lines__empty">Reading…</p>}
      </section>
      {changing && storage ? (
        <Change now={storage.keep_days} save={save} onClose={() => setChanging(false)} />
      ) : null}
    </div>
  );
}

function Change({
  now,
  save,
  onClose,
}: {
  now: number | null;
  save: ReturnType<typeof useStorage>["save"];
  onClose: () => void;
}) {
  const [forGood, setForGood] = useState(now === null);
  const [days, setDays] = useState(String(now ?? 90));
  const [message, setMessage] = useState<string | null>(null);
  /** What saving this would delete, once the API has said so. */
  const [deletes, setDeletes] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // A yes is for what was asked about, and not for what is typed after it.
  const edit = (change: () => void) => {
    change();
    setDeletes(null);
    setMessage(null);
  };

  return (
    <Dialog title="How long readings are kept" onClose={onClose}>
      <form
        className="dialog__form"
        onSubmit={async (e) => {
          e.preventDefault();
          if (busy) return;
          const want = asked(forGood, days);
          if ("error" in want) return setMessage(want.error);
          setBusy(true);
          const r = await save(want.keep_days, deletes !== null);
          setBusy(false);
          if ("saved" in r) onClose();
          else if ("deletes" in r) setDeletes(r.deletes);
          else setMessage(r.refused);
        }}
      >
        <label className="door__field">Keep readings
          <select value={forGood ? "good" : "days"} onChange={(e) => edit(() => setForGood(e.target.value === "good"))}>
            <option value="days">for a number of days</option>
            <option value="good">for good</option>
          </select>
          <span className="field__hint">
            {forGood ? "Nothing is deleted. The disk fills up in the end." : "Older ones are deleted, a whole day at a time."}
          </span>
        </label>
        {forGood ? null : (
          <label className="door__field">Days
            <input required inputMode="numeric" value={days} onChange={(e) => edit(() => setDays(e.target.value))} />
            <span className="field__hint">At least 7.</span>
          </label>
        )}
        {message ? <p className="door__error" role="alert">{message}</p> : null}
        {deletes ? <p className="door__error" role="alert">{deletes}</p> : null}
        <DialogActions submit={deletes ? "Delete and save" : "Save"} danger={deletes !== null} ready={!busy} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
