import { useState } from "react";
import type { ApiToken } from "../../data/admin";
import type { Role } from "../../data/session";
import { useTokens } from "../../data/useAdmin";
import { when } from "../../lib/when";
import { Dialog, DialogActions } from "../Dialog";
import { MAY, ROLES } from "./Users";

export function Tokens({ onUnauthorised }: { onUnauthorised: () => void }) {
  const { tokens, error, secret, dismissSecret, create, revoke } = useTokens(onUnauthorised);
  const [creating, setCreating] = useState(false);
  const [revoking, setRevoking] = useState<ApiToken | null>(null);

  return (
    <div className="stack">
      <div className="page__bar">
        <p className="page__hint">For scripts and other programs. People sign in instead.</p>
        <button type="button" className="form__publish" onClick={() => setCreating(true)}>
          Create token
        </button>
      </div>

      <section className="admin card">
        {error ? <p className="door__error">{error}</p> : null}
        {tokens && tokens.length === 0 ? <p className="lines__empty">No tokens yet.</p> : null}
        {tokens && tokens.length > 0 ? (
          <div className="card--table">
          <table className="table">
            <thead>
              <tr><th>Name</th><th>Role</th><th>Created by</th><th>Created</th><th>Last used</th><th /></tr>
            </thead>
            <tbody>
              {tokens.map((t) => (
                <tr key={t.id}>
                  <td data-label="Name" className="table__long">{t.name}</td>
                  <td data-label="Role">{t.role}</td>
                  <td data-label="Created by" className="table__long">{t.created_by}</td>
                  <td data-label="Created" title={t.created_at}>{when(t.created_at)}</td>
                  <td data-label="Last used" title={t.last_used ?? undefined}>{when(t.last_used)}</td>
                  <td>
                    {t.revoked ? "revoked" : (
                      <button type="button" className="form__add" onClick={() => setRevoking(t)}>Revoke</button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          </div>
        ) : tokens || error ? null : <p className="lines__empty">Reading…</p>}
      </section>

      {creating ? <CreateToken create={create} onClose={() => setCreating(false)} /> : null}
      {secret && !creating ? (
        <Dialog title={`Token ${secret.name} created`} onClose={dismissSecret} locked>
          <div className="dialog__form">
            <p className="door__lede">Copy it now. It is not shown again.</p>
            <input readOnly value={secret.secret} aria-label="new token secret" className="admin__secret"
              onFocus={(e) => e.currentTarget.select()} />
            <div className="dialog__actions">
              <button type="button" className="form__cancel"
                onClick={() => void navigator.clipboard?.writeText(secret.secret)}>Copy</button>
              <button type="button" className="door__submit" onClick={dismissSecret}>I have copied it</button>
            </div>
          </div>
        </Dialog>
      ) : null}
      {revoking ? <Revoke token={revoking} revoke={revoke} onClose={() => setRevoking(null)} /> : null}
    </div>
  );
}

function CreateToken({ create, onClose }: { create: ReturnType<typeof useTokens>["create"]; onClose: () => void }) {
  const [name, setName] = useState("");
  const [role, setRole] = useState<Role>("viewer");
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <Dialog title="Create a token" onClose={onClose}>
      <form
        className="dialog__form"
        onSubmit={async (e) => {
          e.preventDefault();
          if (busy) return;
          setBusy(true);
          const refused = await create(name, role);
          setBusy(false);
          if (refused === null) onClose();
          else setMessage(refused);
        }}
      >
        <label className="door__field">Name
          <input required value={name} onChange={(e) => setName(e.target.value)} />
          <span className="field__hint">What will use it. The audit trail shows this name.</span>
        </label>
        <label className="door__field">Role
          <select value={role} onChange={(e) => setRole(e.target.value as Role)}>
            {ROLES.map((r) => <option key={r} value={r}>{r}</option>)}
          </select>
          <span className="field__hint">{MAY[role]}</span>
        </label>
        {message ? <p className="door__error" role="alert">{message}</p> : null}
        <DialogActions submit="Create token" ready={!busy} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

function Revoke({
  token,
  revoke,
  onClose,
}: {
  token: ApiToken;
  revoke: ReturnType<typeof useTokens>["revoke"];
  onClose: () => void;
}) {
  const [message, setMessage] = useState<string | null>(null);
  return (
    <Dialog title={`Revoke ${token.name}?`} onClose={onClose}>
      <form
        className="dialog__form"
        onSubmit={async (e) => {
          e.preventDefault();
          const refused = await revoke(token.id);
          if (refused === null) onClose();
          else setMessage(refused);
        }}
      >
        <p className="door__lede">Whatever uses it stops working at once. This cannot be undone.</p>
        {message ? <p className="door__error" role="alert">{message}</p> : null}
        <DialogActions submit="Revoke" danger onCancel={onClose} />
      </form>
    </Dialog>
  );
}
