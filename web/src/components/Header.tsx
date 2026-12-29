import { summary, type Connection } from "../lib/connection";
import { historyTone } from "../lib/tone";
import type { Freshness } from "../types/api";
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
 * scrolling: the devices, how far behind the stored history is, and how old
 * this answer is.
 */
export function Header({
  title,
  connections,
  freshness,
}: {
  title: string;
  connections: Connection[];
  freshness: Freshness;
}) {
  const devices = summary(connections);
  const history = historyTone(freshness.historian_lag_s);
  return (
    <header className="header">
      <h1 className="header__title">{title}</h1>
      <div className="header__status">
        {devices ? <Pill tone={devices.tone}>{devices.word}</Pill> : null}
        {/* Until something is collected there is nothing to be behind. */}
        {devices ? (
          <Pill tone={history.tone}>{history.word}</Pill>
        ) : null}
        <span className="header__age">Answered {ageOf(freshness.served_at)} ago</span>
      </div>
    </header>
  );
}
