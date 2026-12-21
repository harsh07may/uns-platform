import { useState } from "react";
import type { Role } from "../../data/session";
import { useTokens } from "../../data/useAdmin";

const ROLES: Role[] = ["admin", "editor", "viewer"];

export function Tokens({ onUnauthorised }: { onUnauthorised: () => void }) {
  const { tokens, error, secret, dismissSecret, create, revoke } = useTokens(onUnauthorised);
  const [name, setName] = useState("");
  const [role, setRole] = useState<Role>("viewer");
  const [message, setMessage] = useState<string | null>(null);

  return (
    <section className="admin">
      <div className="head"><div className="head__path">API tokens</div></div>
      {error ? <p className="door__error">{error}</p> : null}
      {message ? <p className="door__error" role="alert">{message}</p> : null}

      {secret ? (
        <div className="notice">
          <span className="notice__bar" aria-hidden="true" />
          <span>
            <b>Token {secret.name} created.</b> Copy it now; you will not see this again.
            <span className="notice__detail">
              <input readOnly value={secret.secret} aria-label="new token secret" style={{ width: "100%", fontFamily: "var(--mono)" }}
                onFocus={(e) => e.currentTarget.select()} />
            </span>
            <span className="notice__detail">
              <button type="button" className="form__add"
                onClick={() => void navigator.clipboard?.writeText(secret.secret)}>Copy</button>{" "}
              <button type="button" className="form__cancel" onClick={dismissSecret}>I have copied it</button>
            </span>
          </span>
        </div>
      ) : null}

      {tokens ? (
        <table className="lines__table">
          <thead>
            <tr><th>Name</th><th>Role</th><th>Created by</th><th>Created</th><th>Last used</th><th /></tr>
          </thead>
          <tbody>
            {tokens.map((t) => (
              <tr key={t.id}>
                <td>{t.name}</td>
                <td>{t.role}</td>
                <td>{t.created_by}</td>
                <td>{t.created_at}</td>
                <td>{t.last_used ?? "never"}</td>
                <td>
                  {t.revoked ? "revoked" : (
                    <button type="button" className="form__add"
                      onClick={async () => setMessage(await revoke(t.id))}>Revoke</button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : error ? null : <p className="lines__empty">Reading…</p>}

      <form
        className="door"
        style={{ margin: "16px 20px", maxWidth: 420 }}
        onSubmit={async (e) => {
          e.preventDefault();
          const out = await create(name, role);
          setMessage(out);
          if (out === null) setName("");
        }}
      >
        <h2 className="door__title">Create a token</h2>
        <label className="door__field">Name
          <input required value={name} onChange={(e) => setName(e.target.value)} />
        </label>
        <label className="door__field">Role
          <select value={role} onChange={(e) => setRole(e.target.value as Role)}>
            {ROLES.map((r) => <option key={r} value={r}>{r}</option>)}
          </select>
        </label>
        <button className="door__submit" type="submit">Create token</button>
      </form>
    </section>
  );
}
