// The offline fixture's stand-in history. No React, no DOM, no fetch: the
// console's one source of invented numbers, kept in one testable place.

import type { Point } from "./useHistory";
import type { Reading } from "../types/api";

/** How many samples a stand-in window holds. */
export const INVENTED_SAMPLES = 90;

/**
 * Invents a plausible series for one tag.
 *
 * Deterministic from the path, so the same tag looks the same across reloads
 * and a screenshot is reproducible. Every caller that renders this must say on
 * the page that it is example data -- a chart of invented numbers presented as
 * a plant's history is the worst thing this console could do.
 *
 * `states` is the set the tag's own model declares (`enum_to_text` /
 * `bit_to_state`). Inventing state names would put words on the screen that no
 * model knows; with none declared the band holds the one state showing now.
 */
export function invent(
  topic: string,
  current: Reading,
  seconds: number,
  states?: readonly string[],
): Point[] {
  let h = 2166136261;
  for (const c of topic) h = Math.imul(h ^ c.charCodeAt(0), 16777619) >>> 0;
  const random = () => {
    h = Math.imul(h ^ (h >>> 15), 2246822507) >>> 0;
    return h / 4294967296;
  };

  const n = INVENTED_SAMPLES;
  const step = (seconds * 1000) / n;
  const end = Date.now();
  const points: Point[] = [];

  if (typeof current.value === "number") {
    // A slow walk around the value showing now, so the last point of the
    // series agrees with the number in the table above it.
    const span = Math.max(Math.abs(current.value) * 0.12, 1);
    let v = current.value + (random() - 0.5) * span;
    for (let i = n; i >= 0; i--) {
      v += (random() - 0.5) * span * 0.35 + (current.value - v) * 0.08;
      const rounded = Number.isInteger(current.value) ? Math.round(v) : Number(v.toFixed(3));
      points.push({
        ts: new Date(end - i * step).toISOString(),
        value: i === 0 ? current.value : rounded,
        quality: "good",
        seq: null,
        unit: current.unit,
      });
    }
    return points;
  }

  // Booleans and enumerated states change rarely and stay put between
  // changes, which is what a state band has to show.
  const pool: (boolean | string)[] =
    typeof current.value === "boolean"
      ? [true, false]
      : states && states.length > 0
        ? [...states]
        : [current.value ?? "unknown"];
  let state = pool[Math.floor(random() * pool.length)];
  for (let i = n; i >= 0; i--) {
    if (random() < 0.12) state = pool[Math.floor(random() * pool.length)];
    points.push({
      ts: new Date(end - i * step).toISOString(),
      value: i === 0 ? current.value : state,
      quality: "good",
      seq: null,
      unit: current.unit,
    });
  }
  return points;
}
