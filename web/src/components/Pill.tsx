import type { ReactNode } from "react";
import { TONE_ICON, type Tone } from "../lib/tone";
import { Icon } from "./Icon";

/** A status, said with an icon, a word and a colour. */
export function Pill({ tone, title, children }: { tone: Tone; title?: string; children: ReactNode }) {
  return (
    <span className={`pill pill--${tone}`} title={title}>
      <Icon name={TONE_ICON[tone]} size={13} />
      {children}
    </span>
  );
}
