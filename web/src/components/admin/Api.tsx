import { useApi } from "../../data/useApi";
import type { Endpoint } from "../../lib/api";

/** What scripts and other systems can call, under the same words the console uses. */
export function Api({ onUnauthorised }: { onUnauthorised: () => void }) {
  const { groups, error } = useApi(onUnauthorised);
  if (groups === null) return <p className="lines__empty">{error ?? "Reading…"}</p>;
  return (
    <div className="stack">
      <p className="page__hint">
        Everything this console does, a script can do too. Make an API token, then send it with each
        call. For other tools, the same list is an <a href="/v1/openapi.json">OpenAPI file</a>.
      </p>
      <pre className="code">{`curl -H "Authorization: Bearer <token>" ${window.location.origin}/v1/lines`}</pre>
      {groups.map((group) => (
        <section className="card" key={group.name}>
          <h2 className="card__title">{group.name}</h2>
          <p className="page__hint api__about">{group.about}</p>
          <div className="card--table">
            <table className="table">
              <thead>
                <tr><th className="api__call">Call</th><th>What it does</th><th>Role</th></tr>
              </thead>
              <tbody>
                {group.endpoints.map((e) => (
                  <tr key={`${e.method} ${e.path}`}>
                    <td data-label="Call" className="api__call"><b>{e.method}</b> {e.path}</td>
                    <td data-label="What it does" className="table__long">{e.summary}<More endpoint={e} /></td>
                    <td data-label="Role">{e.who}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>
      ))}
    </div>
  );
}

function More({ endpoint: { query, example } }: { endpoint: Endpoint }) {
  if (query.length === 0 && example === null) return null;
  return (
    <details className="reason">
      <summary>What to send</summary>
      {query.map((q) => <div key={q.name}><code>?{q.name}=</code> {q.about}</div>)}
      {example ? <pre className="code">{example}</pre> : null}
    </details>
  );
}
