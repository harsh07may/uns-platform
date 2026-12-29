import { useState } from "react";
import { readPasswordSet } from "../data/admin";
import { send, shouldRaiseGate } from "../data/client";
import { Dialog, DialogActions } from "./Dialog";
import { MIN_PASSWORD } from "./Setup";

/** Change your own password. Needs the current one, admins included. */
export function ChangePassword({
  userId,
  onUnauthorised,
  onClose,
}: {
  userId: number;
  onUnauthorised: () => void;
  onClose: () => void;
}) {
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [confirm, setConfirm] = useState("");
  const [message, setMessage] = useState<string | null>(null);
  const [done, setDone] = useState(false);
  const [busy, setBusy] = useState(false);

  const short = next.length > 0 && next.length < MIN_PASSWORD;
  const mismatch = confirm.length > 0 && confirm !== next;
  const ready = current !== "" && next.length >= MIN_PASSWORD && next === confirm;

  const change = async () => {
    const r = await send<unknown>({
      method: "POST",
      path: `/v1/users/${userId}/password`,
      body: { password: next, current },
    });
    if (!r.ok && shouldRaiseGate(r.failure)) return onUnauthorised();
    const read = readPasswordSet(r.ok ? 204 : r.failure.status, r.ok ? null : r.failure.body);
    if ("ok" in read) setDone(true);
    else setMessage("wrongCurrent" in read ? read.wrongCurrent : "invalid" in read ? read.invalid : read.error);
  };

  if (done) {
    return (
      <Dialog title="Password changed" onClose={onClose}>
        <p className="door__lede">You are signed out everywhere else.</p>
        <div className="dialog__actions">
          <button type="button" className="door__submit" onClick={onClose}>Done</button>
        </div>
      </Dialog>
    );
  }

  return (
    <Dialog title="Change password" onClose={onClose}>
      <form
        className="dialog__form"
        onSubmit={async (e) => {
          e.preventDefault();
          if (!ready || busy) return;
          setBusy(true);
          await change();
          setBusy(false);
        }}
      >
        <label className="door__field">Current password
          <input type="password" autoComplete="current-password" value={current}
            onChange={(e) => setCurrent(e.target.value)} />
        </label>
        <label className="door__field">New password
          <input type="password" autoComplete="new-password" value={next}
            onChange={(e) => setNext(e.target.value)} />
          <span className={short ? "field__problem" : "field__hint"}>At least {MIN_PASSWORD} characters</span>
        </label>
        <label className="door__field">Confirm new password
          <input type="password" autoComplete="new-password" value={confirm}
            onChange={(e) => setConfirm(e.target.value)} />
          {mismatch ? <span className="field__problem">The two passwords differ</span> : null}
        </label>
        {message ? <p className="door__error" role="alert">{message}</p> : null}
        <DialogActions submit="Change password" ready={ready && !busy} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
