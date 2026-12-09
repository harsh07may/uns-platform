import type { GatewaySummary } from "../types/api";
import { Lamp } from "./Lamp";

const PROTOCOL_NAMES: Record<string, string> = {
  opcua: "OPC UA",
  modbus_tcp: "Modbus TCP",
  mqtt: "MQTT",
};

function since(iso: string | null): string {
  if (!iso) return "—";
  const h = (Date.now() - new Date(iso).getTime()) / 3_600_000;
  if (h < 1) return `${Math.round(h * 60)}m`;
  if (h < 48) return `${Math.round(h)}h`;
  return `${Math.round(h / 24)}d`;
}

/** Where the data comes from: one block per gateway, its sources beneath. */
export function Sources({ gateways }: { gateways: GatewaySummary[] }) {
  return (
    <section className="sources">
      <h2 className="section-title">Collecting from</h2>
      {gateways.map((g) => (
        <div key={g.gateway_id}>
          {g.sources.map((s) => (
            <div className="source" key={`${g.gateway_id}/${s.source_id}`}>
              <div>
                <div className="source__name">
                  <Lamp
                    quality={s.connected === null ? "off" : s.connected ? "good" : "bad"}
                    title={s.connected ? "session up" : "session down"}
                  />
                  {g.gateway_id}/{s.source_id}
                  <span className="tag--proto">{PROTOCOL_NAMES[s.protocol] ?? s.protocol}</span>
                </div>
                <div className="source__addr">{s.address}</div>
              </div>
              <div className="source__meta">
                <span>
                  <b>{s.tag_count}</b> tags
                </span>
                <span>
                  up <b>{since(s.since)}</b>
                </span>
                <span>
                  config <b>{g.reported_revision ?? "—"}</b>
                  {g.config_mismatch ? ` of ${g.desired_revision}` : ""}
                </span>
              </div>
            </div>
          ))}
        </div>
      ))}
    </section>
  );
}
