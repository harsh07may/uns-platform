import type { Integrations as All } from "../../data/useIntegrations";
import { destinationAddress, kindNamed, plainlySent, routeWord, sends, tells, waits } from "../../lib/integration";
import type { Reading } from "../../types/api";
import { Pill } from "../Pill";

/** What is sent to other systems, and how that is going. */
export function Integrations({
  integrations: { routes, destinations, failure },
  readings,
  canWrite,
  onAdd,
  onRoute,
  onDestination,
}: {
  integrations: All;
  readings: Reading[];
  canWrite: boolean;
  onAdd: () => void;
  onRoute: (id: number) => void;
  onDestination: (id: number) => void;
}) {
  if (routes === null || destinations === null) {
    return (
      <main className="page">
        <p className="lines__empty">{failure ? `The integrations could not be read: ${failure.error}` : "Reading…"}</p>
      </main>
    );
  }
  const add = canWrite ? <button type="button" className="form__publish" onClick={onAdd}>Send data somewhere</button> : null;
  if (routes.length === 0 && destinations.length === 0) {
    return (
      <main className="page">
        <section className="card nothing">
          <h2>Nothing is sent anywhere yet</h2>
          <p>
            Send part of the data catalog to a web address, a PostgreSQL database or another MQTT broker, as it arrives, or have
            alarms sent to people. While the other system is away, what is for it waits here.
            {canWrite ? "" : " Somebody with the editor role can set that up."}
          </p>
          {add}
        </section>
      </main>
    );
  }
  const to = (id: number) => destinations.find((d) => d.id === id);
  return (
    <main className="page">
      <div className="page__bar">
        <div className="facts">
          <span className="fact"><b>{routes.length}</b> {routes.length === 1 ? "route" : "routes"}</span>
          <span className="fact"><b>{destinations.length}</b> {destinations.length === 1 ? "destination" : "destinations"}</span>
        </div>
        {add}
      </div>
      {routes.length > 0 ? (
        <div className="card card--table">
          <table className="table table--links">
            <thead><tr><th>Route</th><th>Sends</th><th>To</th><th>Status</th></tr></thead>
            <tbody>
              {routes.map((r) => {
                const [tone, word] = routeWord(r.status.state);
                return (
                  <tr key={r.id} onClick={() => onRoute(r.id)}>
                    <td data-label="Route"><button type="button" className="link" onClick={() => onRoute(r.id)}>{r.name}</button></td>
                    <td data-label="Sends" className="table__long">
                      {r.carries === "alarms" ? "Alarms" : <code>{r.filter}</code>}
                      <div className="lines__detail">{r.carries === "alarms" ? tells(r.least_severity, !r.began_only) : sends(r.filter, readings)}</div>
                    </td>
                    <td data-label="To">{to(r.destination_id)?.name}</td>
                    <td data-label="Status" className="table__long">
                      <Pill tone={tone}>{word}</Pill>
                      <div className="lines__detail">
                        {r.status.detail ? `${plainlySent(r.status.detail)} ` : ""}
                        {r.waiting > 0 || r.status.state === "sending" ? waits(r) : ""}
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      ) : null}
      <div className="card card--table">
        <h2 className="card__title">Destinations</h2>
        <table className="table table--links">
          <thead><tr><th>Name</th><th>Kind</th><th>Address</th><th>Routes</th></tr></thead>
          <tbody>
            {destinations.map((d) => (
              <tr key={d.id} onClick={() => onDestination(d.id)}>
                <td data-label="Name"><button type="button" className="link" onClick={() => onDestination(d.id)}>{d.name}</button></td>
                <td data-label="Kind">{kindNamed(d.kind).name}</td>
                <td data-label="Address" className="table__long"><code>{destinationAddress(d)}</code></td>
                <td data-label="Routes">{routes.filter((r) => r.destination_id === d.id).length}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </main>
  );
}
