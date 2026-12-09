import type { Quality } from "../types/api";

/**
 * A panel indicator. One of three states, coloured per IEC 60073 so a controls
 * engineer reads it without a key: green running, amber warning, red fault.
 * The title carries the same information for anyone who cannot use colour,
 * and the schedule prints the word in its own column.
 */
export function Lamp({ quality, title }: { quality: Quality | "off"; title?: string }) {
  return <span className={`lamp lamp--${quality}`} role="img" aria-label={title ?? quality} title={title ?? quality} />;
}
