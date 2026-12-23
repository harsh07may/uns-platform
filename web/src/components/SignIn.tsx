import { useState } from "react";

/** The door. Shows the API's own sentence when it refuses or throttles. */
export function SignIn({
  onSignIn,
}: {
  onSignIn: (email: string, password: string) => Promise<string | null>;
}) {
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  return (
    <main className="welcome">
    <div className="welcome__mark">Namespace</div>
    <form
      className="card door"
      onSubmit={async (e) => {
        e.preventDefault();
        setBusy(true);
        setMessage(await onSignIn(email, password));
        setBusy(false);
      }}
    >
      <h1 className="door__title">Sign in</h1>
      <label className="door__field">
        Email
        <input type="email" value={email} autoComplete="username" required
          onChange={(e) => setEmail(e.target.value)} />
      </label>
      <label className="door__field">
        Password
        <input type="password" value={password} autoComplete="current-password" required
          onChange={(e) => setPassword(e.target.value)} />
      </label>
      {message ? <p className="door__error" role="alert">{message}</p> : null}
      <button className="door__submit" type="submit" disabled={busy}>
        Sign in
      </button>
    </form>
    </main>
  );
}
