import { TONE_ICON, qualityTone } from "../lib/tone";
import type { Quality } from "../types/api";
import { Icon } from "./Icon";

/**
 * A status with no room for its word: a branch of the tree, a heading. The
 * colour follows IEC 60073 so a controls engineer reads it without a key, the
 * shape differs too, and the title says it for anyone who can use neither.
 * Where there is room for the word, use a Pill.
 */
export function Lamp({ quality, title }: { quality: Quality | "off"; title?: string }) {
  const tone = qualityTone(quality);
  return (
    <span className={`lamp lamp--${tone}`} role="img" aria-label={title ?? quality} title={title ?? quality}>
      <Icon name={TONE_ICON[tone]} size={14} />
    </span>
  );
}
