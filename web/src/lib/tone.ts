import type { Quality } from "../types/api";
import type { Verdict as GatewayVerdict } from "./gateways";
import type { Verdict as LineVerdict } from "./lines";

/**
 * What a status looks like, decided once.
 *
 * The console says every status three ways -- an icon, a word and a colour --
 * so nobody has to tell red from green to read it. The colours are IEC 60073's:
 * green normal, amber warning, red fault.
 */
export type Tone = "ok" | "warn" | "bad" | "info" | "neutral";

export type ToneIcon = "check" | "triangle" | "cross" | "question" | "dashed";

export const TONE_ICON: Record<Tone, ToneIcon> = {
  ok: "check",
  warn: "triangle",
  bad: "cross",
  info: "question",
  neutral: "dashed",
};

const QUALITY: Record<Quality | "off", Tone> = {
  good: "ok",
  stale: "warn",
  bad: "bad",
  off: "neutral",
};

export const qualityTone = (quality: Quality | "off"): Tone => QUALITY[quality];

const VERDICT: Record<LineVerdict | GatewayVerdict, Tone> = {
  running: "ok",
  retired: "neutral",
  "not started": "neutral",
  offline: "neutral",
  behind: "warn",
  "not running": "warn",
  unclaimed: "warn",
  silent: "warn",
  unconfigured: "warn",
  conflict: "bad",
  rejected: "bad",
  failed: "bad",
  unknown: "info",
};

export const verdictTone = (verdict: LineVerdict | GatewayVerdict): Tone => VERDICT[verdict];

/**
 * How far behind the stored history is.
 *
 * Judged by the health every service publishes each ten seconds, so an age of
 * up to ten is what it looks like when nothing is wrong. Two missed is not.
 */
export function historyTone(lagS: number): { tone: Tone; word: string } {
  if (lagS < 0) return { tone: "warn", word: "No history yet" };
  if (lagS <= 25) return { tone: "ok", word: "History up to date" };
  return { tone: "warn", word: `History ${lagS < 120 ? `${Math.round(lagS)}s` : `${Math.round(lagS / 60)}m`} behind` };
}
