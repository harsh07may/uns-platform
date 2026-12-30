import { useState } from "react";
import type { Alarms } from "../../data/useAlarms";
import type { Alarm } from "../../lib/alarms";
import { Dialog, DialogActions } from "../Dialog";

/** Saying that somebody has seen it, and perhaps what is being done. */
export function Acknowledge({ alarms, acknowledge, onClose }: { alarms: Alarm[]; acknowledge: Alarms["acknowledge"]; onClose: () => void }) {
  const [comment, setComment] = useState("");
  const [busy, setBusy] = useState(false);
  const [wrong, setWrong] = useState<string[]>([]);
  const one = alarms.length === 1;
  return (
    <Dialog title={one ? "Acknowledge this alarm" : `Acknowledge ${alarms.length} alarms`} onClose={onClose}>
      <form className="dialog__form" onSubmit={async (e) => {
        e.preventDefault();
        setBusy(true);
        const said = await acknowledge(alarms.map((a) => a.id), comment);
        setBusy(false);
        if (said.length === 0) onClose();
        else setWrong(said);
      }}>
        <p className="door__lede">{one ? <b>{alarms[0].message}</b> : "This says that you have seen them."}{" "}
          {alarms.every((a) => a.ended_at !== null) ? "What is over goes to the history." : "What is still wrong stays here until it is over."}</p>
        <label className="door__field">
          Comment
          <input autoFocus maxLength={500} value={comment} onChange={(e) => setComment(e.target.value)} />
          <span className="field__hint">If you like: what is being done about it.</span>
        </label>
        {wrong.length > 0 ? <p className="door__error" role="alert">{wrong.join(". ")}</p> : null}
        <DialogActions submit="Acknowledge" ready={!busy} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
