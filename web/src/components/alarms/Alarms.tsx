import { useState } from "react";
import type { Alarms as All } from "../../data/useAlarms";
import type { Integrations } from "../../data/useIntegrations";
import type { Connection } from "../../lib/connection";
import type { AlarmSection, Route } from "../../lib/route";
import { when } from "../../lib/when";
import type { Reading } from "../../types/api";
import { NewRoute } from "../integrations/NewRoute";
import { Codes } from "./Codes";
import { History } from "./History";
import { Notifications } from "./Notifications";
import { Now } from "./Now";
import { RuleForm } from "./RuleForm";
import { Rules } from "./Rules";

const TABS: [AlarmSection, string][] = [
  ["now", "Now"],
  ["history", "History"],
  ["rules", "Rules"],
  ["codes", "Codes"],
  ["notifications", "Notifications"],
];

/** What is wrong, what was, what counts as wrong, and who is told. */
export function Alarms({
  section,
  go,
  alarms,
  integrations,
  site,
  readings,
  devices,
  may,
  onUnauthorised,
}: {
  section: AlarmSection;
  go: (to: Route) => void;
  alarms: All;
  integrations: Integrations;
  site: string;
  readings: Reading[];
  devices: Connection[];
  may: { acknowledge: boolean; rules: boolean; notify: boolean };
  onUnauthorised: () => void;
}) {
  const [adding, setAdding] = useState(false);
  const to = (section: AlarmSection) => go({ page: "alarms", section });
  if (section === "notify" && may.notify && integrations.destinations !== null) {
    return (
      <NewRoute alarmsOnly integrations={integrations} site={site} readings={readings}
        onDone={() => to("notifications")} onCancel={() => to("notifications")} />
    );
  }
  const open = alarms.open;
  const at = section === "notify" ? "notifications" : section;
  const openTag = (path: string) => go({ page: "monitor", path });
  const openDevice = (id: number) => go({ page: "devices", at: id });
  const told = (integrations.routes ?? []).filter((r) => r.carries === "alarms");

  return (
    <main className="page">
      <nav className="tabs" aria-label="Alarms">
        {TABS.map(([id, label]) => (
          <button key={id} type="button" className="tabs__tab" aria-current={id === at ? "page" : undefined} onClick={() => to(id)}>
            {label}
          </button>
        ))}
      </nav>

      {open !== null && !open.watching.ok ? (
        <div className="notice" role="status">
          <span className="notice__bar" aria-hidden="true" />
          <span>
            <b>Nobody is watching right now.</b> The service that watches for alarms has not answered
            {open.watching.since ? ` since ${when(open.watching.since)}` : ""}. Something that goes wrong now is not shown here, and nobody
            is told. When it is back, it looks at what happened meanwhile.
          </span>
        </div>
      ) : null}

      {at === "now" ? (
        <Now
          alarms={alarms}
          readings={readings}
          canAcknowledge={may.acknowledge}
          onAdd={may.rules ? () => setAdding(true) : null}
          untold={integrations.routes !== null && !told.some((r) => r.enabled) ? (may.notify ? () => to("notify") : "somebody else") : null}
          onTag={openTag}
          onDevice={openDevice}
        />
      ) : null}
      {at === "history" ? (
        <History rules={alarms.rules ?? []} devices={devices} onTag={openTag} onDevice={openDevice} onUnauthorised={onUnauthorised} />
      ) : null}
      {at === "rules" ? (
        <Rules alarms={alarms} readings={readings} canWrite={may.rules} onAdd={() => setAdding(true)} onDevice={openDevice} />
      ) : null}
      {at === "codes" ? <Codes alarms={alarms} canWrite={may.rules} /> : null}
      {at === "notifications" ? (
        <Notifications integrations={integrations} canWrite={may.notify} onAdd={() => to("notify")}
          onOpen={(id) => go({ page: "integrations", at: "route", id })} />
      ) : null}

      {adding ? <RuleForm alarms={alarms} readings={readings} tag={null} onClose={() => setAdding(false)} /> : null}
    </main>
  );
}
