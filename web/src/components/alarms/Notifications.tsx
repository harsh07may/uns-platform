import type { Integrations } from "../../data/useIntegrations";
import { chatAt, destinationAddress, kindNamed, mailAddresses, destinationDraft, plainlySent, routeWord, tells, waits, type Destination } from "../../lib/integration";
import { Pill } from "../Pill";

function how(d: Destination | undefined): [string, string] {
  if (d === undefined) return ["", ""];
  if (d.kind === "email") return ["Email", mailAddresses(destinationDraft(d).to).join(", ") || destinationAddress(d)];
  const chat = d.kind === "webhook" ? chatAt(destinationAddress(d)) : null;
  return [chat === "slack" ? "Slack" : chat === "teams" ? "Microsoft Teams" : kindNamed(d.kind).name, chat ? "" : destinationAddress(d)];
}

/** Who is told, and whether it is getting through. */
export function Notifications({
  integrations: { routes, destinations, failure },
  canWrite,
  onAdd,
  onOpen,
}: {
  integrations: Integrations;
  canWrite: boolean;
  onAdd: () => void;
  onOpen: (id: number) => void;
}) {
  if (routes === null || destinations === null) {
    return <p className="lines__empty">{failure ? `This could not be read: ${failure.error}` : "Reading…"}</p>;
  }
  const told = routes.filter((r) => r.carries === "alarms");
  const add = canWrite ? <button type="button" className="form__publish" onClick={onAdd}>Notify somebody</button> : null;
  if (told.length === 0) {
    return (
      <section className="card nothing">
        <h2>Nobody is told yet</h2>
        <p>
          Alarms are shown here. Have them sent as well: by email, to a Slack or Teams channel, or to another system.
          {canWrite ? "" : " Somebody with the editor role can set that up."}
        </p>
        {add}
      </section>
    );
  }
  return (
    <>
      <div className="page__bar">
        <div className="facts"><span className="fact">Alarms go to <b>{told.length}</b> {told.length === 1 ? "place" : "places"}</span></div>
        {add}
      </div>
      <div className="card card--table">
        <table className="table table--links">
          <thead><tr><th>Name</th><th>How</th><th>What</th><th>Status</th></tr></thead>
          <tbody>
            {told.map((r) => {
              const [tone, word] = routeWord(r.status.state);
              const [name, where] = how(destinations.find((d) => d.id === r.destination_id));
              return (
                <tr key={r.id} onClick={() => onOpen(r.id)}>
                  <td data-label="Name"><button type="button" className="link" onClick={(e) => { e.stopPropagation(); onOpen(r.id); }}>{r.name}</button></td>
                  <td data-label="How" className="table__long">{name}<div className="lines__detail">{where}</div></td>
                  <td data-label="What" className="table__long">{tells(r.least_severity, !r.began_only)}</td>
                  <td data-label="Status" className="table__long">
                    <Pill tone={tone}>{word}</Pill>
                    <div className="lines__detail">
                      {r.status.detail ? `${plainlySent(r.status.detail)} ` : ""}
                      {r.waiting > 0 ? waits(r) : ""}
                    </div>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </>
  );
}
