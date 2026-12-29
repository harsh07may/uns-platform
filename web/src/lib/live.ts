import type { Quality, Reading } from "../types/api";
import { STATE_SLOTS } from "../components/trend-shape.ts";

// The decisions behind the Live Data page, with no React and no DOM.

/** What a numeric tag did in one step, as `GET /v1/history/chart` serves it. */
export interface Average {
  ts: string;
  unit: string | null;
  /** Good readings behind it. None means the rest is `null`: a gap. */
  readings: number;
  min: number | null;
  max: number | null;
  average: number | null;
}

/** How long a tag that is not a number stayed as it was. */
export interface Span {
  from: string;
  to: string;
  value: Reading["value"];
  quality: Quality;
}

export interface Chart {
  from: string;
  to: string;
  step_s: number;
  averages: Average[];
  spans: Span[];
  /** There was more stored than is looked through; the newest part is here. */
  truncated: boolean;
}

/** One for each colour that can be told from the others. */
export const MOST_TAGS = 8;

/** A tag on the page. The colour is the tag's for as long as it is there. */
export interface Pick {
  path: string;
  slot: number;
}

export function add(picks: Pick[], path: string): Pick[] {
  if (picks.length >= MOST_TAGS || picks.some((p) => p.path === path)) return picks;
  let slot = 0;
  while (picks.some((p) => p.slot === slot)) slot++;
  return [...picks, { path, slot }];
}

export const remove = (picks: Pick[], path: string) => picks.filter((p) => p.path !== path);

export type Range = { kind: "last"; seconds: number } | { kind: "between"; from: number; to: number };

export const RANGES: { label: string; seconds: number }[] = [
  { label: "5 min", seconds: 300 },
  { label: "15 min", seconds: 900 },
  { label: "1 h", seconds: 3_600 },
  { label: "6 h", seconds: 21_600 },
  { label: "24 h", seconds: 86_400 },
  { label: "7 days", seconds: 604_800 },
  { label: "30 days", seconds: 2_592_000 },
  { label: "1 year", seconds: 31_536_000 },
];

export const windowOf = (range: Range, now: number) =>
  range.kind === "last" ? { from: now - range.seconds * 1000, to: now } : { from: range.from, to: range.to };

/** How often to ask again, in ms. A chosen window is over and does not change. */
export function refreshEvery(range: Range): number | null {
  if (range.kind === "between") return null;
  return range.seconds <= 3_600 ? 5_000 : 60_000;
}

/** A tag that was bad throughout has no number, and nothing to draw. */
export const numeric = (chart: Chart) => chart.averages.some((a) => a.average !== null);

export interface Piece {
  state: string;
  quality: Quality;
  from: number;
  to: number;
}

export interface Series {
  pick: Pick;
  points: Average[];
  pieces: Piece[];
  step_s: number;
  truncated: boolean;
  /** Part of the window was stored in another unit and is not drawn. Without
   *  one it is: nothing was, before units were stored. */
  otherUnits: boolean;
}

export interface Panel {
  kind: "line" | "state";
  unit: string | null;
  series: Series[];
}

/** A state is drawn until the next one begins: nothing says it ended sooner. */
export function spanPieces(spans: Span[]): Piece[] {
  return spans.map((s, i) => ({
    state: s.value === null ? "no value" : String(s.value),
    quality: s.quality,
    from: Date.parse(s.from),
    to: Date.parse(spans[i + 1]?.from ?? s.to),
  }));
}

/**
 * The charts, in the order their first tag was picked.
 *
 * Tags share one only when they share a unit: two units on one scale flatten
 * one of the lines, and two scales on one chart invent a crossing. Without a
 * unit nothing says that two tags compare, so each has its own.
 */
export function panelsOf(picks: Pick[], charts: Map<string, Chart>): Panel[] {
  const panels: Panel[] = [];
  for (const pick of picks) {
    const chart = charts.get(pick.path);
    if (!chart) continue;
    const common = { pick, step_s: chart.step_s, truncated: chart.truncated };
    if (numeric(chart)) {
      const good = chart.averages.filter((a) => a.average !== null);
      const unit = [...good].reverse().find((a) => a.unit !== null)?.unit ?? null;
      const fits = (a: Average) => a.unit === null || a.unit === unit;
      const points = chart.averages.filter((a) => a.average === null || fits(a));
      const series = { ...common, points, pieces: [], otherUnits: !good.every(fits) };
      const shared = unit === null ? undefined : panels.find((p) => p.kind === "line" && p.unit === unit);
      if (shared) shared.series.push(series);
      else panels.push({ kind: "line", unit, series: [series] });
    } else if (chart.spans.some((s) => s.value !== null)) {
      const series = { ...common, points: [], pieces: spanPieces(chart.spans), otherUnits: false };
      panels.push({ kind: "state", unit: null, series: [series] });
    }
  }
  return panels;
}

/** The average as a line, and lowest to highest as a shade behind it, so that
 *  a second at 90 in an hour at 20 can be seen. */
export function linePaths(points: Average[], x: (t: number) => number, y: (v: number) => number) {
  const pieces: Average[][] = [[]];
  for (const p of points) {
    if (p.average === null) pieces.push([]);
    else pieces[pieces.length - 1].push(p);
  }
  const dot = (p: Average, v: number | null) => `${x(Date.parse(p.ts)).toFixed(1)},${y(v ?? 0).toFixed(1)}`;
  const line = pieces.filter((p) => p.length > 0).map((p) => `M${p.map((q) => dot(q, q.average)).join("L")}`);
  const shade = pieces
    .filter((p) => p.length > 1)
    .map((p) => `M${[...p.map((q) => dot(q, q.max)), ...[...p].reverse().map((q) => dot(q, q.min))].join("L")}Z`);
  return { line: line.join(""), shade: shade.join("") };
}

/**
 * The step nearest to a moment, or null where nothing was read.
 *
 * A tag may be read less often than the chart has steps, so what counts as
 * near is the usual distance between its own readings.
 */
export function at(series: { points: Average[] }, moment: number, step_s: number): Average | null {
  const { points } = series;
  if (points.length === 0) return null;
  const times = points.map((p) => Date.parse(p.ts));
  const gaps = times.slice(1).map((t, i) => t - times[i]).sort((a, b) => a - b);
  const usual = Math.max(step_s * 1000, gaps[Math.floor(gaps.length / 2)] ?? 0);
  let best = 0;
  times.forEach((t, i) => {
    if (Math.abs(t - moment) < Math.abs(times[best] - moment)) best = i;
  });
  return Math.abs(times[best] - moment) <= usual ? points[best] : null;
}

const MINUTE = 60_000;
const DAY = 86_400_000;
const EVERY = [1, 2, 5, 10, 15, 30, 60, 120, 180, 360, 720].map((m) => m * MINUTE)
  .concat([1, 2, 5, 7, 14, 30, 61, 91].map((d) => d * DAY));

/** Round moments in the viewer's own time: at most one more than asked. */
export function axisTimes(from: number, to: number, most = 8): number[] {
  const every = EVERY.find((e) => (to - from) / e <= most) ?? EVERY[EVERY.length - 1];
  const offset = new Date(to).getTimezoneOffset() * MINUTE;
  const out: number[] = [];
  for (let t = Math.ceil((from - offset) / every) * every + offset; t <= to; t += every) out.push(t);
  return out;
}

/** A moment on the axis, as precise as the window needs. */
export function axisLabel(t: number, window: number): string {
  const day = { day: "numeric", month: "short" } as const;
  const time = { hour: "2-digit", minute: "2-digit" } as const;
  const date = new Date(t);
  if (window <= DAY) return date.toLocaleTimeString([], time);
  if (window <= 3 * DAY) return date.toLocaleString([], { ...day, ...time });
  return date.toLocaleDateString([], day);
}

/** What is on the page: a line, and tags of it. */
export interface View {
  line: string;
  picks: Pick[];
}

const inside = (line: string, path: string) => path.startsWith(`${line}/`);

export const tagsOf = (line: string, readings: Reading[]) => readings.filter((r) => inside(line, r.path));

/** How many tags a line opens with: enough to see something, few enough to
 *  read. */
const FIRST = 4;

/** A line with its first numbers, or without any its first tags. */
export function ofLine(line: string, readings: Reading[]): View {
  const tags = tagsOf(line, readings);
  const numbers = tags.filter((r) => typeof r.value === "number");
  const first = (numbers.length > 0 ? numbers : tags).slice(0, FIRST);
  return { line, picks: first.reduce<Pick[]>((picks, r) => add(picks, r.path), []) };
}

export const opened = (lines: string[], readings: Reading[]) => ofLine(lines[0] ?? "", readings);

/** The view with a tag from the catalog in it. */
export function brought(view: View, lines: string[], path: string): View {
  const line = lines.find((l) => inside(l, path)) ?? view.line;
  const room = line === view.line && view.picks.length < MOST_TAGS;
  const there = view.picks.some((p) => p.path === path);
  return { line, picks: add(room || there ? view.picks : [], path) };
}

/** The dates somebody typed as a window, or what is wrong with them. */
export function chosen(from: string, to: string, now: number): Range | string {
  const [a, b] = [from, to].map((s) => new Date(s).getTime());
  if (Number.isNaN(a) || Number.isNaN(b)) return "Choose both a start and an end.";
  if (b <= a) return "The end has to be after the start.";
  if (a > now) return "That has not happened yet.";
  return { kind: "between", from: a, to: b };
}

/** A tag's name within its line. `state` is in every one of them. */
export function nameIn(line: string, path: string): string {
  return inside(line, path) ? path.slice(line.length + 1).replace("/state/", "/") : path;
}

/** Colours by name, not by which state came first: that changes as a live
 *  window moves on, and every colour with it. */
export function stateSlots(pieces: Piece[]): Map<string, number> {
  const states = [...new Set(pieces.map((p) => p.state))].sort();
  return new Map(states.map((state, i) => [state, i % STATE_SLOTS]));
}
