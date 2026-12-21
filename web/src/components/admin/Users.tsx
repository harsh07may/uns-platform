import { useState } from "react";
import type { Me } from "../../data/session";
import type { Role } from "../../data/session";
import { ChangePassword } from "../ChangePassword";
import { useUsers } from "../../data/useAdmin";

const ROLES: Role[] = ["admin", "editor", "viewer"];

export function Users({ me, onUnauthorised }: { me: Me; onUnauthorised: () => void }) {
  const { users, error, add, patch, resetPassword } = useUsers(onUnauthorised);
  const [message, setMessage] = useState<string | null>(null);
  const [form, setForm] = useState({ email: "", name: "", role: "viewer" as Role, password: "" });

  const [own, setOwn] = useState(false);
  const run = async (p: Promise<string | null>) => setMessage(await p);

  return (
    <section className="admin">
      <div className="head"><div className="head__path">People</div></div>
      {error ? <p className="door__error">{error}</p> : null}
      {message ? <p className="door__error" role="alert">{message}</p> : null}
      {users ? (
        <table className="lines__table">
          <thead>
            <tr><th>Name</th><th>Email</th><th>Role</th><th>Enabled</th><th>Last sign in</th><th /></tr>
          </thead>
          <tbody>
            {users.map((u) => (
              <tr key={u.id}>
                <td>{u.name}{u.id === me.id ? " (you)" : ""}</td>
                <td>{u.email}</td>
                <td>
                  <select
                    value={u.role}
                    aria-label={`role of ${u.name}`}
                    onChange={(e) => void run(patch(u.id, { role: e.target.value as Role }))}
                  >
                    {ROLES.map((r) => <option key={r} value={r}>{r}</option>)}
                  </select>
                </td>
                <td>
                  <input
                    type="checkbox"
                    checked={!u.disabled}
                    aria-label={`${u.name} enabled`}
                    onChange={(e) => void run(patch(u.id, { disabled: !e.target.checked }))}
                  />
                </td>
                <td>{u.last_sign_in ?? "never"}</td>
                <td>
                  {u.id === me.id ? (
                    <button type="button" className="form__add" onClick={() => setOwn((o) => !o)}>
                      Change password
                    </button>
                  ) : (
                  <button
                    type="button"
                    className="form__add"
                    onClick={() => {
                      const password = window.prompt(`New password for ${u.name} (at least 12 characters)`);
                      if (password) void run(resetPassword(u.id, password));
                    }}
                  >
                    Reset password
                  </button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : error ? null : <p className="lines__empty">Reading…</p>}

      {own && me.id !== undefined ? (
        <ChangePassword userId={me.id} onUnauthorised={onUnauthorised} onDone={() => setOwn(false)} />
      ) : null}

      <form
        className="door"
        style={{ margin: "16px 20px", maxWidth: 420 }}
        onSubmit={async (e) => {
          e.preventDefault();
          const out = await add(form.email, form.name, form.role, form.password);
          setMessage(out);
          if (out === null) setForm({ email: "", name: "", role: "viewer", password: "" });
        }}
      >
        <h2 className="door__title">Add person</h2>
        <label className="door__field">Email
          <input type="email" required value={form.email} onChange={(e) => setForm({ ...form, email: e.target.value })} />
        </label>
        <label className="door__field">Name
          <input required value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} />
        </label>
        <label className="door__field">Role
          <select value={form.role} onChange={(e) => setForm({ ...form, role: e.target.value as Role })}>
            {ROLES.map((r) => <option key={r} value={r}>{r}</option>)}
          </select>
        </label>
        <label className="door__field">Temporary password (at least 12 characters)
          <input type="password" required minLength={12} autoComplete="new-password" value={form.password}
            onChange={(e) => setForm({ ...form, password: e.target.value })} />
        </label>
        <button className="door__submit" type="submit">Add person</button>
      </form>
    </section>
  );
}
