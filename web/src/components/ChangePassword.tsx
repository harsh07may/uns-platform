import { useState } from "react";
import { readPasswordSet } from "../data/admin";
import { send, shouldRaiseGate } from "../data/client";
import { MIN_PASSWORD } from "./Setup";

/** Change your own password. Needs the current one, admins included. */
export function ChangePassword({
  userId,
  onUnauthorised,
  onDone,
}: {
  userId: number;
  onUnauthorised: () => void;
  onDone?: () => void;
}) {
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [confirm, setConfirm] = useState("");
  const [message, setMessage] = useState<string | null>(null);
  const [done, setDone] = useState(false);

  const short = next.length > 0 && next.length < MIN_PASSWORD;
  const mismatch = confirm.length > 0 && confirm !== next;
  const ready = current !== "" && next.length >= MIN_PASSWORD && next === confirm;

  return (
    <form
      className="door"
      style={{ margin: "12px 20px", maxWidth: 360 }}
      onSubmit={async (e) => {
        e.preventDefault();
        if (!ready) return;
        const r = await send<unknown>({
          method: "POST",
          path: `/v1/users/${userId}/password`,
          body: { password: next, current },
        });
        if (!r.ok && shouldRaiseGate(r.failure)) return onUnauthorised();
        const read = readPasswordSet(r.ok ? 204 : r.failure.status, r.ok ? null : r.failure.body);
        if ("ok" in read) {
          setDone(true);
          setCurrent("");
          setNext("");
          setConfirm("");
          setMessage(null);
          onDone?.();
        } else {
          setDone(false);
          setMessage("wrongCurrent" in read ? read.wrongCurrent : "invalid" in read ? read.invalid : read.error);
        }
      }}
    >
      <h2 className="door__title">Change password</h2>
      <label className="door__field">Current password
        <input type="password" autoComplete="current-password" value={current}
          onChange={(e) => setCurrent(e.target.value)} />
      </label>
      <label className="door__field">New password
        <input type="password" autoComplete="new-password" value={next}
          onChange={(e) => setNext(e.target.value)} />
      </label>
      {short ? <p className="door__error">At least {MIN_PASSWORD} characters.</p> : null}
      <label className="door__field">Confirm new password
        <input type="password" autoComplete="new-password" value={confirm}
          onChange={(e) => setConfirm(e.target.value)} />
      </label>
      {mismatch ? <p className="door__error">The two passwords differ.</p> : null}
      {message ? <p className="door__error" role="alert">{message}</p> : null}
      {done ? <p className="door__lede">Password changed. Other sessions were ended.</p> : null}
      <button className="door__submit" type="submit" disabled={!ready}>Change password</button>
    </form>
  );
}
