import { useState } from "react";
import { Restore } from "./Restore";

/** The shortest password the API accepts. Shown here so it is not learned by refusal. */
export const MIN_PASSWORD = 12;

/** First run: create the first administrator. */
export function Setup({
  onSetup,
}: {
  onSetup: (email: string, name: string, password: string) => Promise<string | null>;
}) {
  const [email, setEmail] = useState("");
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [restoring, setRestoring] = useState(false);

  const short = password.length > 0 && password.length < MIN_PASSWORD;
  const mismatch = confirm.length > 0 && confirm !== password;
  const ready = email !== "" && name !== "" && password.length >= MIN_PASSWORD && confirm === password;

  if (restoring) {
    return (
      <main className="welcome">
        <div className="welcome__mark">Namespace</div>
        <Restore onBack={() => setRestoring(false)} />
      </main>
    );
  }
  return (
    <main className="welcome">
    <div className="welcome__mark">Namespace</div>
    <form
      className="card door"
      onSubmit={async (e) => {
        e.preventDefault();
        if (!ready) return;
        setBusy(true);
        setMessage(await onSetup(email, name, password));
        setBusy(false);
      }}
    >
      <h1 className="door__title">Set up this platform</h1>
      <p className="door__lede">
        There are no users yet. Create the first administrator; you can add everyone else afterwards.
      </p>
      <label className="door__field">
        Email
        <input type="email" value={email} autoComplete="username" required
          onChange={(e) => setEmail(e.target.value)} />
      </label>
      <label className="door__field">
        Name
        <input value={name} autoComplete="name" required onChange={(e) => setName(e.target.value)} />
      </label>
      <label className="door__field">
        Password
        <input type="password" value={password} autoComplete="new-password" required
          onChange={(e) => setPassword(e.target.value)} />
      </label>
      {short ? (
        <p className="door__error">At least {MIN_PASSWORD} characters ({password.length} so far).</p>
      ) : null}
      <label className="door__field">
        Confirm password
        <input type="password" value={confirm} autoComplete="new-password" required
          onChange={(e) => setConfirm(e.target.value)} />
      </label>
      {mismatch ? <p className="door__error">The two passwords differ.</p> : null}
      {message ? <p className="door__error" role="alert">{message}</p> : null}
      <button className="door__submit" type="submit" disabled={busy || !ready}>
        Create administrator
      </button>
      <button type="button" className="door__other" onClick={() => setRestoring(true)}>
        Restore from a backup
      </button>
    </form>
    </main>
  );
}
