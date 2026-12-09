import { useEffect, useRef, useState } from "react";
import type { Reading } from "../types/api";
import { Lamp } from "./Lamp";

function show(value: Reading["value"]): string {
  if (value === null) return "no value";
  if (typeof value === "boolean") return value ? "true" : "false";
  if (typeof value === "number") return String(value);
  return value;
}

/**
 * The tag schedule: the console's centre.
 *
 * Every row carries its own age and quality, because the values come from
 * stored history rather than the broker — they are newest stored, not now, and
 * a console that hid that would be lying about the one thing this platform
 * exists to get right.
 */
export function Schedule({ readings, root }: { readings: Reading[]; root: string }) {
  // Re-render on a timer so the ages count up rather than freezing at whatever
  // they were when the page loaded.
  const [, setTick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => setTick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);

  // Which rows changed since the last payload, so an arriving value is visible.
  //
  // Keyed on the value and its publication counter, never on the timestamp: a
  // poll that returns the same reading restamps nothing a person cares about,
  // and keying on `ts` made every row flash on every poll — a strobing table
  // that signalled nothing.
  const previous = useRef<Map<string, string>>(new Map());
  const changed = new Set<string>();
  for (const r of readings) {
    const serialized = `${show(r.value)}|${r.seq ?? ""}`;
    if (previous.current.has(r.path) && previous.current.get(r.path) !== serialized) {
      changed.add(r.path);
    }
    previous.current.set(r.path, serialized);
  }

  if (readings.length === 0) {
    return (
      <p className="empty">
        Nothing is published under this branch yet. Pick a branch with a lamp beside it, or check
        that the gateway feeding it is collecting.
      </p>
    );
  }

  return (
    <div className="schedule-wrap">
    <table className="schedule">
      <thead>
        <tr>
          <th>Tag</th>
          <th className="num">Value</th>
          <th>Unit</th>
          <th className="num">Age</th>
          <th>Quality</th>
          <th className="num col-seq">Seq</th>
          <th className="col-lineage">Derived from</th>
        </tr>
      </thead>
      <tbody>
        {readings.map((r) => {
          const relative = r.path.startsWith(`${root}/`) ? r.path.slice(root.length + 1) : r.path;
          // The API measured this. Subtracting the reading's timestamp from
          // this browser's clock would make a laptop a minute out show every
          // tag a minute stale, on a page whose whole job is saying how
          // current the data is.
          const seconds = r.age_s;
          const asset = relative.split("/state/")[0];
          const name = relative.split("/state/")[1] ?? relative;
          return (
            <tr key={r.path} className={changed.has(r.path) ? "changed" : undefined}>
              <td className="cell-tag" title={r.path}>
                <span>{asset}/</span>
                {name}
              </td>
              <td className={`num${r.value === null ? " bad-value" : ""}`}>{show(r.value)}</td>
              <td className="cell-unit">{r.unit ?? ""}</td>
              <td className={`num${r.quality === "stale" ? " stale-age" : ""}`}>
                {seconds < 60 ? `${seconds.toFixed(1)}s` : `${Math.round(seconds / 60)}m`}
              </td>
              <td className="cell-q">
                <Lamp quality={r.quality} title={r.quality} /> {r.quality}
              </td>
              <td className="num cell-seq">{r.seq ?? ""}</td>
              <td className="cell-lineage col-lineage" title={r.source}>
                {r.source}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
    </div>
  );
}
