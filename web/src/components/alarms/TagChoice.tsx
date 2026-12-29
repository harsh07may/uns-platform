import { useState } from "react";
import { tagName } from "../../lib/alarms";
import type { Reading } from "../../types/api";
import { label } from "../trend-shape";

/** One tag, found by typing part of its name. */
export function TagChoice({
  readings,
  chosen,
  fixed,
  problem,
  onChoose,
}: {
  readings: Reading[];
  chosen: string | null;
  /** It is about this one and no other. */
  fixed: boolean;
  problem?: string;
  onChoose: (reading: Reading | null) => void;
}) {
  const [search, setSearch] = useState("");
  if (chosen !== null) {
    return (
      <div className="ruleform__tag">
        <span><b>{tagName(chosen)}</b><code>{chosen}</code></span>
        {fixed ? null : <button type="button" className="link" onClick={() => onChoose(null)}>Another tag</button>}
      </div>
    );
  }
  const words = search.toLowerCase().split(/\s+/).filter((w) => w !== "");
  const found = readings.filter((r) => words.every((w) => r.path.toLowerCase().includes(w)));
  return (
    <div className="field">
      <span className="field__label">Tag</span>
      <div className="picker">
        <input className="picker__filter" autoFocus placeholder="Find a tag…" aria-label="Find a tag" value={search} onChange={(e) => setSearch(e.target.value)} />
        <div className="picker__list ruleform__list">
          {found.slice(0, 100).map((r) => (
            <button type="button" className="picker__row" key={r.path} title={r.path} onClick={() => onChoose(r)}>
              <span className="picker__name">{tagName(r.path)}<code>{r.path}</code></span>
              <small>{label(r.value)} {r.unit}</small>
            </button>
          ))}
          {found.length === 0 ? (
            <p className="picker__say">{readings.length === 0 ? "There are no tags yet. They come from a line." : "No tag has that in its name."}</p>
          ) : found.length > 100 ? <p className="picker__say">And {found.length - 100} more. Type part of the name.</p> : null}
        </div>
      </div>
      {problem ? <span className="field__problem">{problem}</span> : null}
    </div>
  );
}
