import { useAudit } from "../../data/useAdmin";
import { when } from "../../lib/when";

export function Audit({ onUnauthorised }: { onUnauthorised: () => void }) {
  const { entries, error, more, older } = useAudit(onUnauthorised);
  return (
    <section className="admin card">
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
                <td data-label="When" title={e.at}>{when(e.at)}</td>
                <td data-label="Actor" className="table__long">{e.actor}</td>
                <td data-label="Action">{e.action}</td>
                <td data-label="Subject" className="table__long">{e.subject}</td>
                <td data-label="Outcome">{e.outcome}</td>
                <td data-label="Detail" className="table__long">{e.detail}</td>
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
