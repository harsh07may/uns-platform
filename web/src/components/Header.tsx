import { gatewayState } from "../lib/tone";
import type { Freshness, GatewaySummary } from "../types/api";
import { Pill } from "./Pill";

function ageOf(iso: string | null | undefined): string {
  if (!iso) return "—";
  const s = (Date.now() - new Date(iso).getTime()) / 1000;
  if (s < 60) return `${s.toFixed(1)}s`;
  if (s < 3600) return `${Math.round(s / 60)}m`;
  return `${Math.round(s / 3600)}h`;
}

/**
 * The page's name, and everything needed to answer "is it working" without
 * scrolling: each gateway, how far behind the stored history is, and how old
 * this answer is.
 */
export function Header({
  title,
  gateways,
  freshness,
}: {
  title: string;
  gateways: GatewaySummary[];
  freshness: Freshness;
}) {
  return (
    <header className="header">
      <h1 className="header__title">{title}</h1>
      <div className="header__status">
        {gateways.map((g) => {
          const { tone, word } = gatewayState(g);
          return (
            <Pill key={g.gateway_id} tone={tone}>
              <code>{g.gateway_id}</code> {word}
            </Pill>
          );
        })}
        <Pill tone={freshness.historian_lag_s < 2 ? "ok" : "warn"}>
          History {freshness.historian_lag_s.toFixed(2)}s behind
        </Pill>
        <span className="header__age">Answered {ageOf(freshness.served_at)} ago</span>
      </div>
    </header>
  );
}
