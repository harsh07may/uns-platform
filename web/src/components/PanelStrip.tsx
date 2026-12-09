import type { GatewaySummary, Freshness } from "../types/api";
import { Lamp } from "./Lamp";

function ageOf(iso: string | null | undefined): string {
  if (!iso) return "—";
  const s = (Date.now() - new Date(iso).getTime()) / 1000;
  if (s < 60) return `${s.toFixed(1)}s`;
  if (s < 3600) return `${Math.round(s / 60)}m`;
  return `${Math.round(s / 3600)}h`;
}

/**
 * The cabinet face. Everything needed to answer "is it working" without
 * scrolling: each gateway's lamp, its configuration state, and how far behind
 * the stored history is.
 */
export function PanelStrip({
  site,
  gateways,
  freshness,
}: {
  site: string;
  gateways: GatewaySummary[];
  freshness: Freshness;
}) {
  return (
    <header className="strip">
      <div className="strip__id">
        <span className="strip__mark">Namespace</span>
        <span className="strip__site">{site}</span>
      </div>

      <div className="strip__lamps">
        {gateways.map((g) => {
          const online = g.health?.status === "online";
          const down = Object.values(g.health?.sources ?? {}).filter((s) => !s.connected).length;
          const quality = !online ? "bad" : down > 0 || g.config_mismatch ? "stale" : "good";
          return (
            <div className="strip__cell" key={g.gateway_id}>
              <span className="strip__cell-label">
                {g.sources.length} {g.sources.length === 1 ? "source" : "sources"}
                {down > 0 ? `, ${down} down` : ""}
              </span>
              <span className="strip__cell-value">
                <Lamp
                  quality={quality}
                  title={
                    !online
                      ? "gateway offline"
                      : g.config_mismatch
                        ? "configuration not adopted"
                        : down > 0
                          ? "a source is disconnected"
                          : "collecting"
                  }
                />
                {g.gateway_id}
              </span>
            </div>
          );
        })}

        <div className="strip__cell">
          <span className="strip__cell-label">History behind by</span>
          <span className="strip__cell-value">
            <Lamp quality={freshness.historian_lag_s < 2 ? "good" : "stale"} title="historian lag" />
            {freshness.historian_lag_s.toFixed(2)}s
          </span>
        </div>

        <div className="strip__cell">
          <span className="strip__cell-label">Answered</span>
          <span className="strip__cell-value">{ageOf(freshness.served_at)} ago</span>
        </div>
      </div>
    </header>
  );
}
