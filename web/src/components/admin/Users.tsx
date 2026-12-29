import { useState } from "react";
import type { User } from "../../data/admin";
import type { Me, Role } from "../../data/session";
import { useUsers } from "../../data/useAdmin";
import { when } from "../../lib/when";
import { ChangePassword } from "../ChangePassword";
import { Dialog, DialogActions } from "../Dialog";
import { MIN_PASSWORD } from "../Setup";

export const ROLES: Role[] = ["admin", "editor", "viewer"];

type Open = { what: "add" } | { what: "own"; id: number } | { what: "reset"; user: User };

export function Users({ me, onUnauthorised }: { me: Me; onUnauthorised: () => void }) {
  const { users, error, add, patch, resetPassword } = useUsers(onUnauthorised);
  const [message, setMessage] = useState<string | null>(null);
  const [open, setOpen] = useState<Open | null>(null);
  const close = () => setOpen(null);
  const run = async (p: Promise<string | null>) => setMessage(await p);

  return (
    <div className="stack">
      <div className="page__bar">
        <div className="facts">
          {users ? (
            <span className="fact"><b>{users.length}</b> {users.length === 1 ? "person" : "people"}</span>
          ) : null}
        </div>
        <button type="button" className="form__publish" onClick={() => setOpen({ what: "add" })}>
          Add person
        </button>
      </div>

      <section className="admin card">
        {error ? <p className="door__error">{error}</p> : null}
        {message ? <p className="door__error" role="alert">{message}</p> : null}
        {users ? (
          <div className="card--table">
          <table className="table">
            <thead>
              <tr><th>Name</th><th>Email</th><th>Role</th><th>Enabled</th><th>Last sign in</th><th /></tr>
            </thead>
            <tbody>
              {users.map((u) => (
                <tr key={u.id}>
                  <td data-label="Name" className="table__long">{u.name}{u.id === me.id ? " (you)" : ""}</td>
                  <td data-label="Email" className="table__long">{u.email}</td>
                  <td data-label="Role">
                    <select
                      value={u.role}
                      aria-label={`role of ${u.name}`}
                      onChange={(e) => void run(patch(u.id, { role: e.target.value as Role }))}
                    >
                      {ROLES.map((r) => <option key={r} value={r}>{r}</option>)}
                    </select>
                  </td>
                  <td data-label="Enabled">
                    <input
                      type="checkbox"
                      checked={!u.disabled}
                      aria-label={`${u.name} enabled`}
                      onChange={(e) => void run(patch(u.id, { disabled: !e.target.checked }))}
                    />
                  </td>
                  <td data-label="Last sign in" title={u.last_sign_in ?? undefined}>{when(u.last_sign_in)}</td>
                  <td>
                    <button
                      type="button"
                      className="form__add"
                      onClick={() => setOpen(u.id === me.id ? { what: "own", id: u.id } : { what: "reset", user: u })}
                    >
                      {u.id === me.id ? "Change password" : "Reset password"}
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          </div>
        ) : error ? null : <p className="lines__empty">Reading…</p>}
      </section>

      {open?.what === "add" ? <AddPerson add={add} onClose={close} /> : null}
      {open?.what === "own" ? (
        <ChangePassword userId={open.id} onUnauthorised={onUnauthorised} onClose={close} />
      ) : null}
      {open?.what === "reset" ? (
        <ResetPassword user={open.user} reset={resetPassword} onClose={close} />
      ) : null}
    </div>
  );
}

function AddPerson({ add, onClose }: { add: ReturnType<typeof useUsers>["add"]; onClose: () => void }) {
  const [form, setForm] = useState({ email: "", name: "", role: "viewer" as Role, password: "" });
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <Dialog title="Add person" onClose={onClose}>
      <form
        className="dialog__form"
        onSubmit={async (e) => {
          e.preventDefault();
          if (busy) return;
          setBusy(true);
          const refused = await add(form.email, form.name, form.role, form.password);
          setBusy(false);
          if (refused === null) onClose();
          else setMessage(refused);
        }}
      >
        <label className="door__field">Name
          <input required value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} />
        </label>
        <label className="door__field">Email
          <input type="email" required value={form.email} onChange={(e) => setForm({ ...form, email: e.target.value })} />
        </label>
        <label className="door__field">Role
          <select value={form.role} onChange={(e) => setForm({ ...form, role: e.target.value as Role })}>
            {ROLES.map((r) => <option key={r} value={r}>{r}</option>)}
          </select>
          <span className="field__hint">{MAY[form.role]}</span>
        </label>
        <label className="door__field">Temporary password
          <input type="password" required minLength={MIN_PASSWORD} autoComplete="new-password" value={form.password}
            onChange={(e) => setForm({ ...form, password: e.target.value })} />
          <span className="field__hint">
            At least {MIN_PASSWORD} characters. Tell them what it is; they can change it once they are signed in.
          </span>
        </label>
        {message ? <p className="door__error" role="alert">{message}</p> : null}
        <DialogActions submit="Add person" ready={!busy} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/** What each role may do, for whoever is choosing one. */
export const MAY: Record<Role, string> = {
  admin: "Everything, including people and API tokens",
  editor: "Changes devices and lines",
  viewer: "Looks, and changes nothing",
};

function ResetPassword({
  user,
  reset,
  onClose,
}: {
  user: User;
  reset: ReturnType<typeof useUsers>["resetPassword"];
  onClose: () => void;
}) {
  const [password, setPassword] = useState("");
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <Dialog title={`Reset ${user.name}'s password`} onClose={onClose}>
      <form
        className="dialog__form"
        onSubmit={async (e) => {
          e.preventDefault();
          if (busy) return;
          setBusy(true);
          const refused = await reset(user.id, password);
          setBusy(false);
          if (refused === null) onClose();
          else setMessage(refused);
        }}
      >
        <label className="door__field">New password
          <input type="password" required minLength={MIN_PASSWORD} autoComplete="new-password" value={password}
            onChange={(e) => setPassword(e.target.value)} />
          <span className="field__hint">At least {MIN_PASSWORD} characters. Tell them what it is.</span>
        </label>
        {message ? <p className="door__error" role="alert">{message}</p> : null}
        <DialogActions submit="Reset password" ready={!busy} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
