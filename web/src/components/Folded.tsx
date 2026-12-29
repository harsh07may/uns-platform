import { useEffect, useState, type ReactNode } from "react";

/** Something most people never need, behind its name. `needed` opens it, for a
 *  problem inside that would otherwise be out of sight; it does not close
 *  again by itself, which would take the field away while it is being typed. */
export function Folded({ title, needed = false, children }: { title: ReactNode; needed?: boolean; children: ReactNode }) {
  const [open, setOpen] = useState(needed);
  useEffect(() => {
    if (needed) setOpen(true);
  }, [needed]);
  return (
    <details className="advanced" open={open} onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>{title}</summary>
      {children}
    </details>
  );
}
