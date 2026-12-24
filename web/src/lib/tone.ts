import type { GatewaySummary, Quality } from "../types/api";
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

/** One gateway in the header: how it is doing, in a word. */
export function gatewayState(g: GatewaySummary): { tone: Tone; word: string } {
  if (g.health?.status !== "online") return { tone: "bad", word: "offline" };
  const total = g.sources.length;
  const down = Object.values(g.health.sources ?? {}).filter((s) => !s.connected).length;
  const wrong = [
    g.config_mismatch ? "configuration not adopted" : "",
    down > 0 ? `${down} of ${total} ${total === 1 ? "source" : "sources"} down` : "",
  ].filter(Boolean);
  if (wrong.length > 0) return { tone: "warn", word: wrong.join(", ") };
  return { tone: "ok", word: `${total} ${total === 1 ? "source" : "sources"}` };
}
