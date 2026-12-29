import type { Connections } from "../../data/useConnections";
import { addressOf, kindOf, plainly, statusWord } from "../../lib/connection";
import { when } from "../../lib/when";
import { Pill } from "../Pill";

/** Every device the platform reads, and how it is doing. */
export function ConnectionList({
  connections: { list, failure },
  canWrite,
  onAdd,
  onOpen,
}: {
  connections: Connections;
  canWrite: boolean;
  onAdd: () => void;
  onOpen: (id: number) => void;
}) {
  if (list === null) {
    return (
      <main className="page">
        <p className="lines__empty">{failure ? `The devices could not be read: ${failure.error}` : "Reading…"}</p>
      </main>
    );
  }
  if (list.length === 0) {
    return (
      <main className="page">
        <section className="card nothing">
          <h2>No devices yet</h2>
          <p>
            Connect a PLC, a meter or an MQTT broker, and choose what to collect from it.
            {canWrite ? " It takes four short steps." : " Somebody with the editor role can do that."}
          </p>
          {canWrite ? <button type="button" className="form__publish" onClick={onAdd}>Add a device</button> : null}
        </section>
      </main>
    );
  }
  return (
    <main className="page">
      <div className="page__bar">
        <div className="facts"><span className="fact"><b>{list.length}</b> {list.length === 1 ? "device" : "devices"}</span></div>
        {canWrite ? <button type="button" className="form__publish" onClick={onAdd}>Add a device</button> : null}
      </div>
      <div className="card card--table">
        <table className="table table--links">
          <thead>
            <tr><th>Name</th><th>Kind</th><th>Address</th><th>Signals</th><th>Status</th></tr>
          </thead>
          <tbody>
            {list.map((c) => {
              const [tone, word] = statusWord(c.status.state);
              return (
                <tr key={c.id} onClick={() => onOpen(c.id)}>
                  <td data-label="Name" className="table__long">
                    <button type="button" className="link" onClick={(e) => { e.stopPropagation(); onOpen(c.id); }}>{c.name}</button>
                  </td>
                  <td data-label="Kind">{kindOf(c.protocol).name}</td>
                  <td data-label="Address" className="table__long"><code>{addressOf(c)}</code></td>
                  <td data-label="Signals">{c.protocol === "mqtt" && c.signal_count === 0 ? "whatever arrives" : c.signal_count}</td>
                  <td data-label="Status" className="table__long">
                    <Pill tone={tone}>{word}</Pill>
                    {c.status.detail || c.status.since ? (
                      <div className="lines__detail">{c.status.detail ? plainly(c.status.detail) : `since ${when(c.status.since)}`}</div>
                    ) : null}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </main>
  );
}
