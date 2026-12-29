import type { Integrations as All } from "../../data/useIntegrations";
import type { Route as Address } from "../../lib/route";
import type { Reading } from "../../types/api";
import { DestinationPage } from "./DestinationPage";
import { Integrations } from "./Integrations";
import { NewRoute } from "./NewRoute";
import { RoutePage } from "./RoutePage";

/** The part of the console that is about other systems. */
export function Sending({
  route: at,
  go,
  integrations,
  site,
  readings,
  canWrite,
}: {
  route: Extract<Address, { page: "integrations" }>;
  go: (to: Address) => void;
  integrations: All;
  site: string;
  readings: Reading[];
  canWrite: boolean;
}) {
  const list = () => go({ page: "integrations", at: "list" });
  const toRoute = (id: number) => go({ page: "integrations", at: "route", id });
  const toDestination = (id: number) => go({ page: "integrations", at: "destination", id });

  if (at.at === "new" && canWrite && integrations.destinations !== null) {
    return <NewRoute integrations={integrations} site={site} readings={readings} onDone={toRoute} onCancel={list} />;
  }
  if ((at.at === "route" || at.at === "destination") && integrations.routes !== null) {
    const route = at.at === "route" ? integrations.routes.find((r) => r.id === at.id) : undefined;
    if (route) {
      return (
        <RoutePage key={route.id} route={route} integrations={integrations} site={site} readings={readings} canWrite={canWrite}
          onDestination={toDestination} onGone={list} />
      );
    }
    const destination = at.at === "destination" ? integrations.destinations?.find((d) => d.id === at.id) : undefined;
    if (destination) {
      return <DestinationPage key={destination.id} destination={destination} integrations={integrations} canWrite={canWrite} onRoute={toRoute} onGone={list} />;
    }
    return (
      <main className="page">
        <p className="lines__empty">
          There is no such {at.at}. It may have been deleted. <button type="button" className="link" onClick={list}>All integrations</button>
        </p>
      </main>
    );
  }
  return (
    <Integrations integrations={integrations} readings={readings} canWrite={canWrite}
      onAdd={() => go({ page: "integrations", at: "new" })} onRoute={toRoute} onDestination={toDestination} />
  );
}
