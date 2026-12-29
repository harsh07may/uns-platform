// The arithmetic behind the history panel, with no React and no DOM, so it can
// be tested and mutated without a browser. Trend.tsx draws what these return.

import type { Point } from "../data/useHistory";
import type { Quality, Reading } from "../types/api";

export const W = 980;
export const H = 190;
export const PAD = { top: 14, right: 18, bottom: 26, left: 62 };

/** The band needs no value axis, so it is drawn on a shorter canvas rather
 *  than leaving a third of the panel empty under it. */
export const BAND = { top: PAD.top + 24, height: 54, axisGap: 10, tickGap: 26 };
export const BAND_H = BAND.top + BAND.height + BAND.axisGap + BAND.tickGap;

/** Roughly one glyph of the 13px monospace the labels are set in. Used only to
 *  decide whether a segment can hold its name without clipping it; being a few
 *  pixels pessimistic costs a label, being optimistic prints "fillin". */
export const GLYPH = 7.9;

/**
 * Categorical slots for enumerated states, assigned in first-seen order.
 *
 * Deliberately not the console's signal colours. Those are IEC 60073 status --
 * green normal, amber warning, red fault -- and `filling` is not a status; it
 * is an identity. Reusing a fault red for "the fourth state a tag happens to
 * have" would tell a controls engineer something untrue at a glance.
 *
 * Both modes validated against this console's own surfaces (#ffffff and
 * #070c2e) with the six checks: lightness band, chroma floor, CVD separation,
 * normal-vision floor, contrast. Colour is still never the only cue: every band
 * segment wide enough carries its state's name, the legend carries every state,
 * and so does the table view.
 */
export const STATE_SLOTS = 5;

export const clock = (iso: string) =>
  new Date(iso).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });

/** What a stored value is called on screen. */
export function label(v: Reading["value"]): string {
  if (v === null) return "no value";
  if (typeof v === "boolean") return v ? "true" : "false";
  return String(v);
}

/** A line is drawn only for a series that holds numbers. A boolean tag plotted
 *  between 0 and 1 invites the reader to see a slope where there is a switch. */
export function isNumeric(points: Point[]): boolean {
  return points.some((p) => typeof p.value === "number");
}

/** The units these were stored in, in the order they appear. More than one
 *  means the line joins numbers that do not measure the same. */
export function unitsOf(points: Point[]): string[] {
  return [...new Set(points.flatMap((p) => (p.unit === null ? [] : [p.unit])))];
}

/** A state's colour slot, stable for the life of the chart. */
export function slotsFor(points: Point[]): Map<string, number> {
  const order: string[] = [];
  for (const p of points) {
    const k = label(p.value);
    if (!order.includes(k)) order.push(k);
  }
  return new Map(order.map((k, i) => [k, i % STATE_SLOTS]));
}

/** Four or five ticks on a round number, so the axis reads as a scale. */
export function ticks(lo: number, hi: number): number[] {
  if (!(hi > lo)) return [lo];
  const raw = (hi - lo) / 4;
  const mag = Math.pow(10, Math.floor(Math.log10(raw)));
  const step = [1, 2, 2.5, 5, 10].map((m) => m * mag).find((s) => s >= raw) ?? mag * 10;
  const out: number[] = [];
  for (let t = Math.ceil(lo / step) * step; t <= hi + step / 1000; t += step) out.push(t);
  return out;
}

/** The value axis, padded so a flat series is not drawn sitting on the axis
 *  reading as zero rather than as unchanging. */
export function valueScale(values: number[]): { lo: number; hi: number } {
  const finite = values.filter((v) => Number.isFinite(v));
  if (finite.length === 0) return { lo: 0, hi: 1 };
  const lo = Math.min(...finite);
  const hi = Math.max(...finite);
  const pad = hi === lo ? Math.max(Math.abs(hi) * 0.05, 0.5) : (hi - lo) * 0.12;
  return { lo: lo - pad, hi: hi + pad };
}

/** Time to pixels across the plot area. */
export function timeScale(points: Point[]): (iso: string) => number {
  const t0 = points.length ? new Date(points[0].ts).getTime() : 0;
  const t1 = points.length ? new Date(points[points.length - 1].ts).getTime() : 1;
  const span = Math.max(t1 - t0, 1);
  return (iso) =>
    PAD.left + ((new Date(iso).getTime() - t0) / span) * (W - PAD.left - PAD.right);
}

export interface Segment {
  from: string;
  to: string;
  state: string;
  quality: Quality;
}

/**
 * Runs of one state, so a band is drawn as segments rather than per sample.
 *
 * A change of quality breaks a run even when the state is unchanged: `running`
 * that the historian could not vouch for is not the same fact as `running`.
 */
export function runs(points: Point[]): Segment[] {
  const out: Segment[] = [];
  for (const p of points) {
    const state = label(p.value);
    const open = out[out.length - 1];
    if (open && open.state === state && open.quality === p.quality) {
      open.to = p.ts;
      continue;
    }
    out.push({ from: open ? open.to : p.ts, to: p.ts, state, quality: p.quality });
  }
  return out;
}

/** A segment is labelled only if it can hold the whole word. A clipped state
 *  name is worse than none: "fillin" is not a state. */
export function fitsLabel(width: number, state: string): boolean {
  return width >= state.length * GLYPH + 16;
}

/** Legend positions, spaced by how wide each name actually is, so a long state
 *  name does not sit on top of the next swatch. */
export function legend(slots: Map<string, number>): { state: string; slot: number; at: number }[] {
  let at = PAD.left;
  return [...slots.entries()].map(([state, slot]) => {
    const here = at;
    at += 16 + state.length * GLYPH + 26;
    return { state, slot, at: here };
  });
}
