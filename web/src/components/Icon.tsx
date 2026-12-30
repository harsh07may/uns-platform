import type { ReactNode } from "react";
import type { ToneIcon } from "../lib/tone";

export type IconName = ToneIcon | "devices" | "lines" | "integrations" | "monitor" | "live" | "alarms" | "admin" | "chevron" | "close";

const PATHS: Record<IconName, ReactNode> = {
  check: <><circle cx="12" cy="12" r="9" /><path d="m8.5 12.2 2.4 2.4 4.6-5" /></>,
  triangle: <><path d="M12 4 2.8 20h18.4L12 4Z" /><path d="M12 10.5v4M12 17.2v.1" /></>,
  cross: <><circle cx="12" cy="12" r="9" /><path d="m9 9 6 6M15 9l-6 6" /></>,
  question: <><circle cx="12" cy="12" r="9" /><path d="M9.6 9.6a2.5 2.5 0 1 1 3.4 2.3c-.7.3-1 .8-1 1.6M12 16.6v.1" /></>,
  dashed: <circle cx="12" cy="12" r="9" strokeDasharray="3.4 3.67" />,
  monitor: <><path d="M5 4v14h5M5 10h5" /><rect x="11" y="7.5" width="9" height="5" rx="1" /><rect x="11" y="15.5" width="9" height="5" rx="1" /></>,
  live: <path d="M4 4v16h16M7.5 14.5l3.5-4 3 2.5 5-6" />,
  alarms: <><path d="M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15L6 16Z" /><path d="M10 20.5a2.2 2.2 0 0 0 4 0" /></>,
  lines: <><path d="m12 3 9 4.8-9 4.8-9-4.8L12 3Z" /><path d="m3 12.4 9 4.8 9-4.8M3 16.6l9 4.8 9-4.8" /></>,
  integrations: <><path d="M4 12h11M11 7.5l4.5 4.5L11 16.5" /><path d="M14 4h4.5A1.5 1.5 0 0 1 20 5.5v13a1.5 1.5 0 0 1-1.5 1.5H14" /></>,
  devices: <><rect x="3" y="13" width="18" height="7" rx="1.5" /><path d="M7 16.5h.1M11 16.5h.1M12 13V9M8.5 7.5a5 5 0 0 1 7 0M6 5a8.5 8.5 0 0 1 12 0" /></>,
  admin: <path d="M12 3 4.5 6v5.5c0 4.5 3 7.8 7.5 9.5 4.5-1.7 7.5-5 7.5-9.5V6L12 3Z" />,
  chevron: <path d="m9 6 6 6-6 6" />,
  close: <path d="M6 6l12 12M18 6 6 18" />,
};

/** Drawn, not fetched. Always decoration: the word beside it says the same. */
export function Icon({ name, size = 16 }: { name: IconName; size?: number }) {
  return (
    <svg className={`icon icon--${name}`} width={size} height={size} viewBox="0 0 24 24" fill="none"
      stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {PATHS[name]}
    </svg>
  );
}
