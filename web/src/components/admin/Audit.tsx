import { useAudit } from "../../data/useAdmin";

export function Audit({ onUnauthorised }: { onUnauthorised: () => void }) {
  const { entries, error, more, older } = useAudit(onUnauthorised);
  return (
    <section className="admin card">
      <h2 className="card__title">Audit trail</h2>
      {error ? <p className="door__error">{error}</p> : null}
      {entries ? (
        <div className="card--table">
        <table className="table">
          <thead>
            <tr><th>When</th><th>Actor</th><th>Action</th><th>Subject</th><th>Outcome</th><th>Detail</th></tr>
          </thead>
          <tbody>
            {entries.map((e) => (
              <tr key={e.id}>
                <td>{e.at}</td><td>{e.actor}</td><td>{e.action}</td>
                <td>{e.subject}</td><td>{e.outcome}</td><td>{e.detail}</td>
              </tr>
            ))}
          </tbody>
        </table>
        </div>
      ) : error ? null : <p className="lines__empty">Reading…</p>}
      {more ? (
        <button type="button" className="form__add" onClick={() => void older()}>Load older</button>
      ) : null}
    </section>
  );
}
