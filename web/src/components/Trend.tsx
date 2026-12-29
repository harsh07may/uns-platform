import { useMemo, useState } from "react";
import { qualityTone } from "../lib/tone";
import { Pill } from "./Pill";
import type { Point } from "../data/useHistory";
import {
  BAND,
  BAND_H,
  H,
  PAD,
  W,
  clock,
  fitsLabel,
  isNumeric,
  label,
  legend,
  runs,
  slotsFor,
  ticks,
  timeScale,
  unitsOf,
  valueScale,
} from "./trend-shape";

/**
 * One tag's stored history.
 *
 * Two forms, because two kinds of data. A measurement over time is a line. A
 * state over time is a band of segments: drawing `running` as a line between 0
 * and 1 invites the reader to see a slope where there is only a switch, and
 * the moment a state changed is the thing they came to find.
 */
export function Trend({
  points,
  invented,
}: {
  points: Point[];
  invented: boolean;
}) {
  const [asTable, setAsTable] = useState(false);
  const x = timeScale(points);
  const numeric = isNumeric(points);
  const units = unitsOf(points);
  const slots = useMemo(() => slotsFor(points), [points]);

  if (points.length === 0) {
    return (
      <p className="empty">
        Nothing is stored for this tag in this window. A tag that has never changed has
        nothing to draw; a wider window may reach its last change.
      </p>
    );
  }

  return (
    <div className="trend">
      <div className="trend__bar">
        {invented ? (
          <span className="trend__invented">
            Example data — invented, not stored. Nothing here came from a plant.
          </span>
        ) : (
          <span className="trend__count">
            <b>{points.length}</b> stored {points.length === 1 ? "sample" : "samples"}
          </span>
        )}
        <button
          type="button"
          className="trend__toggle"
          aria-pressed={asTable}
          onClick={() => setAsTable((v) => !v)}
        >
          {asTable ? "Show chart" : "Show table"}
        </button>
      </div>

      {numeric && units.length > 1 ? (
        <p className="detail__clipped">
          The unit changed in this window: {units.join(", then ")}. The numbers are as they were
          stored; the table has the unit of each.
        </p>
      ) : null}

      {asTable ? (
        <PointTable points={points} />
      ) : numeric ? (
        <NumericTrace points={points} x={x} />
      ) : (
        <StateBand points={points} x={x} slots={slots} />
      )}
    </div>
  );
}

function NumericTrace({
  points,
  x,
}: {
  points: Point[];
  x: (iso: string) => number;
}) {
  const values = points.map((p) => (typeof p.value === "number" ? p.value : NaN));
  const { lo: yLo, hi: yHi } = valueScale(values);
  const y = (v: number) =>
    PAD.top + (1 - (v - yLo) / (yHi - yLo)) * (H - PAD.top - PAD.bottom);

  const d = points
    .map((p, i) => {
      const v = values[i];
      if (!Number.isFinite(v)) return "";
      return `${i === 0 ? "M" : "L"}${x(p.ts).toFixed(1)},${y(v).toFixed(1)}`;
    })
    .filter(Boolean)
    .join(" ");

  const last = points[points.length - 1];
  const lastValue = typeof last.value === "number" ? last.value : null;

  return (
    <svg
      className="trace"
      viewBox={`0 0 ${W} ${H}`}
      role="img"
      aria-label={`Trend over the selected window, ${points.length} samples`}
    >
      {ticks(yLo, yHi).map((t) => (
        <g key={t}>
          <line className="trace__grid" x1={PAD.left} x2={W - PAD.right} y1={y(t)} y2={y(t)} />
          <text className="trace__tick" x={PAD.left - 8} y={y(t) + 3.5} textAnchor="end">
            {Number(t.toPrecision(4))}
          </text>
        </g>
      ))}

      <line
        className="trace__axis"
        x1={PAD.left}
        x2={W - PAD.right}
        y1={H - PAD.bottom}
        y2={H - PAD.bottom}
      />
      <text className="trace__tick" x={PAD.left} y={H - 8}>
        {clock(points[0].ts)}
      </text>
      <text className="trace__tick" x={W - PAD.right} y={H - 8} textAnchor="end">
        {clock(last.ts)}
      </text>

      <path className="trace__line" d={d} />

      {/* Points the service could not vouch for, marked where they happened.
          A bad sample drawn as part of the line is the chart asserting a
          measurement that nothing stands behind. */}
      {points.map((p, i) =>
        p.quality === "good" || !Number.isFinite(values[i]) ? null : (
          <circle
            key={p.ts + i}
            className={`trace__flag trace__flag--${p.quality}`}
            cx={x(p.ts)}
            cy={y(values[i])}
            r={4}
          />
        ),
      )}

      {lastValue !== null ? (
        <>
          <circle className="trace__head" cx={x(last.ts)} cy={y(lastValue)} r={4.5} />
          <text
            className="trace__value"
            x={x(last.ts) - 10}
            y={y(lastValue) - 10}
            textAnchor="end"
          >
            {Number(lastValue.toPrecision(6))}
            {last.unit ? ` ${last.unit}` : ""}
          </text>
        </>
      ) : null}
    </svg>
  );
}

function StateBand({
  points,
  x,
  slots,
}: {
  points: Point[];
  x: (iso: string) => number;
  slots: Map<string, number>;
}) {
  const segments = runs(points);
  const { top, height } = BAND;

  return (
    <svg
      className="trace"
      viewBox={`0 0 ${W} ${BAND_H}`}
      role="img"
      aria-label={`State over the selected window, ${segments.length} changes`}
    >
      {segments.map((s, i) => {
        const x0 = x(s.from);
        // A 2px surface gap between adjacent fills, so two runs of different
        // states never read as one block.
        const x1 = Math.max(x(s.to) - 2, x0 + 1);
        return (
          <g key={`${s.from}-${i}`}>
            <rect
              className={`band band--slot${slots.get(s.state) ?? 0}${
                s.quality === "good" ? "" : ` band--${s.quality}`
              }`}
              x={x0}
              y={top}
              width={x1 - x0}
              height={height}
              rx={3}
            />
            {fitsLabel(x1 - x0, s.state) ? (
              <text className="band__label" x={x0 + 8} y={top + height / 2 + 4}>
                {s.state}
              </text>
            ) : null}
          </g>
        );
      })}

      <line
        className="trace__axis"
        x1={PAD.left}
        x2={W - PAD.right}
        y1={top + height + BAND.axisGap}
        y2={top + height + BAND.axisGap}
      />
      <text className="trace__tick" x={PAD.left} y={top + height + BAND.tickGap}>
        {clock(points[0].ts)}
      </text>
      <text
        className="trace__tick"
        x={W - PAD.right}
        y={top + height + BAND.tickGap}
        textAnchor="end"
      >
        {clock(points[points.length - 1].ts)}
      </text>

      {/* Every state named, so identity is never colour alone -- and the
          states that were too narrow to label in the band are named here. */}
      {legend(slots).map(({ state, slot, at }) => (
        <g key={state} transform={`translate(${at}, ${PAD.top})`}>
          <rect className={`band band--slot${slot}`} x={0} y={0} width={10} height={10} rx={2} />
          <text className="trace__tick" x={16} y={9}>
            {state}
          </text>
        </g>
      ))}
    </svg>
  );
}

function PointTable({ points }: { points: Point[] }) {
  // Newest first: a table is read from the top, and the newest sample is the
  // one the reader came for.
  const rows = [...points].reverse();
  return (
    <div className="trend__table-wrap">
      <table className="schedule trend__table">
        <thead>
          <tr>
            <th>Time</th>
            <th className="num">Value</th>
            <th>Unit</th>
            <th>Quality</th>
            <th className="num">Seq</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((p, i) => (
            <tr key={`${p.ts}-${i}`}>
              <td className="cell-tag">{new Date(p.ts).toLocaleString()}</td>
              <td className={`num${p.value === null ? " bad-value" : ""}`}>{label(p.value)}</td>
              <td className="cell-unit">{p.unit ?? ""}</td>
              <td className="cell-q"><Pill tone={qualityTone(p.quality)}>{p.quality}</Pill></td>
              <td className="num">{p.seq ?? ""}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
