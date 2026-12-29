import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { at, axisLabel, axisTimes, linePaths, nameIn, stateSlots, type Panel, type Series } from "../../lib/live";
import type { Reading } from "../../types/api";
import { fitsLabel, label, ticks, valueScale } from "../trend-shape";

const LEFT = 58;
const RIGHT = 14;
const TOP = 12;
const AXIS = 24;
const HEIGHT = { line: 220, state: 78 };

const short = (v: number) => String(Number(v.toPrecision(5)));

/** One chart: the tags that share a unit, or one tag that has states. */
export function PanelChart({
  panel,
  line,
  from,
  to,
  current,
  moment,
  onMoment,
  onOpen,
}: {
  panel: Panel;
  line: string;
  from: number;
  to: number;
  /** What the tags read now, for the legend while nobody is pointing. */
  current: Map<string, Reading>;
  /** The moment pointed at, on this chart or another: they share the axis. */
  moment: number | null;
  onMoment: (moment: number | null) => void;
  onOpen: (path: string) => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  // Drawn at the size it is shown, so the writing stays as large on a phone.
  useEffect(() => {
    const seen = new ResizeObserver(([entry]) => setWidth(entry.contentRect.width));
    if (box.current) seen.observe(box.current);
    return () => seen.disconnect();
  }, []);

  const height = HEIGHT[panel.kind];
  const floor = height - AXIS;
  const plot = Math.max(width - LEFT - RIGHT, 1);
  const x = (t: number) => LEFT + ((Math.min(Math.max(t, from), to) - from) / (to - from)) * plot;
  const step = panel.series[0].step_s;

  const point = (e: PointerEvent<SVGSVGElement>) => {
    const share = (e.clientX - e.currentTarget.getBoundingClientRect().left - LEFT) / plot;
    onMoment(share < 0 || share > 1 ? null : from + share * (to - from));
  };
  const move = (e: KeyboardEvent) => {
    const by = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
    if (e.key === "Escape") onMoment(null);
    if (!by) return;
    e.preventDefault();
    const next = (moment ?? to) + by * Math.max(step * 1000, (to - from) / 100);
    onMoment(Math.min(Math.max(next, from), to));
  };

  const names = panel.series.map((s) => nameIn(line, s.pick.path)).join(", ");
  return (
    <section className="card live__panel" aria-label={names}>
      <ul className="live__legend">
        {panel.series.map((s) => (
          <li key={s.pick.path}>
            {panel.kind === "line" ? <span className={`swatch swatch--${s.pick.slot}`} aria-hidden="true" /> : null}
            <button type="button" className="live__name" title={`${s.pick.path}, open in the Data Catalog`} onClick={() => onOpen(s.pick.path)}>
              {nameIn(line, s.pick.path)}
            </button>
            <Value series={s} current={current.get(s.pick.path)} moment={moment} />
          </li>
        ))}
      </ul>

      <div ref={box} className="live__plot">
        <svg
          width={width}
          height={height}
          role="group"
          tabIndex={0}
          aria-label={`${names} over time. Left and right move through the values.`}
          onPointerMove={point}
          onPointerDown={point}
          onPointerLeave={() => onMoment(null)}
          onKeyDown={move}
          onBlur={() => onMoment(null)}
        >
          {axisTimes(from, to, Math.max(2, Math.min(8, Math.floor(plot / 72)))).map((t) => (
            <text key={t} className="trace__tick" x={x(t)} y={height - 6}
              textAnchor={x(t) < LEFT + 20 ? "start" : x(t) > width - RIGHT - 20 ? "end" : "middle"}>
              {axisLabel(t, to - from)}
            </text>
          ))}
          {panel.kind === "line" ? (
            <Lines panel={panel} x={x} right={width - RIGHT} floor={floor} moment={moment} />
          ) : (
            <States series={panel.series[0]} x={x} floor={floor} />
          )}
          <line className="trace__axis" x1={LEFT} x2={width - RIGHT} y1={floor} y2={floor} />
          {moment !== null ? <line className="live__moment" x1={x(moment)} x2={x(moment)} y1={TOP - 4} y2={floor} /> : null}
        </svg>
      </div>

      {panel.series.some((s) => s.otherUnits) ? (
        <p className="live__note">Part of this time was stored in another unit, and is not drawn.</p>
      ) : null}
      {panel.series.some((s) => s.truncated) ? (
        <p className="live__note">More is stored for this time than can be drawn. Only the newest part is here; choose a shorter time to see the rest.</p>
      ) : null}
    </section>
  );
}

function Lines({ panel, x, right, floor, moment }: {
  panel: Panel;
  x: (t: number) => number;
  right: number;
  floor: number;
  moment: number | null;
}) {
  const scale = valueScale(panel.series.flatMap((s) => s.points.flatMap((p) => (p.min === null || p.max === null ? [] : [p.min, p.max]))));
  const y = (v: number) => TOP + (1 - (v - scale.lo) / (scale.hi - scale.lo)) * (floor - TOP);
  return (
    <>
      {ticks(scale.lo, scale.hi).map((t) => (
        <g key={t}>
          <line className="trace__grid" x1={LEFT} x2={right} y1={y(t)} y2={y(t)} />
          <text className="trace__tick" x={LEFT - 8} y={y(t) + 3.5} textAnchor="end">{short(t)}</text>
        </g>
      ))}
      {panel.unit ? <text className="trace__tick" x={LEFT + 6} y={TOP + 2}>{panel.unit}</text> : null}
      {panel.series.map((s) => {
        const { line, shade } = linePaths(s.points, x, y);
        const here = moment === null ? null : at(s, moment, s.step_s);
        return (
          <g key={s.pick.path} className={`live__series live__series--${s.pick.slot}`}>
            <path className="live__shade" d={shade} />
            <path className="live__line" d={line} />
            {here !== null && here.average !== null ? (
              <circle cx={x(Date.parse(here.ts))} cy={y(here.average)} r={4} />
            ) : null}
          </g>
        );
      })}
    </>
  );
}

function States({ series, x, floor }: { series: Series; x: (t: number) => number; floor: number }) {
  const slots = stateSlots(series.pieces);
  return (
    <>
      {series.pieces.map((p) => {
        const left = x(p.from);
        // A gap between two states, and never so narrow that one disappears.
        const wide = Math.max(x(p.to) - left - 2, 2);
        return (
          <g key={p.from}>
            <rect className={`band band--slot${slots.get(p.state)}${p.quality === "good" ? "" : ` band--${p.quality}`}`}
              x={left} y={TOP} width={wide} height={floor - TOP - 8} rx={3} />
            {fitsLabel(wide, p.state) ? <text className="band__label" x={left + 8} y={TOP + (floor - TOP - 8) / 2 + 4}>{p.state}</text> : null}
          </g>
        );
      })}
    </>
  );
}

/** What a tag reads now, or read at the moment pointed at. */
function Value({ series, current, moment }: { series: Series; current: Reading | undefined; moment: number | null }) {
  if (moment === null) {
    if (!current) return null;
    const value = typeof current.value === "number" ? short(current.value) : label(current.value);
    return (
      <span className="live__value">
        <b>{value}</b> {current.unit}
        {current.quality === "good" ? null : ` (${current.quality})`}
      </span>
    );
  }
  const piece = series.pieces.find((p) => moment >= p.from && moment <= p.to);
  if (piece) return <span className="live__value"><b>{piece.state}</b></span>;
  const there = at(series, moment, series.step_s);
  if (there === null || there.average === null) return <span className="live__value">nothing good was read then</span>;
  return (
    <span className="live__value">
      <b>{short(there.average)}</b> {there.unit}
      {there.min !== there.max ? ` (${short(there.min ?? 0)} to ${short(there.max ?? 0)})` : null}
    </span>
  );
}
