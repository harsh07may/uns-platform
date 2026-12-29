import { useRef, useState } from "react";
import { MOST_TAGS, add, nameIn, remove, type Pick } from "../../lib/live";
import type { Reading } from "../../types/api";
import { Icon } from "../Icon";
import { label } from "../trend-shape";
import { useDismiss } from "../useDismiss";

/** The tags on the page, and the rest of the line's to choose from. */
export function TagPicker({
  line,
  tags,
  picks,
  onPick,
}: {
  line: string;
  tags: Reading[];
  picks: Pick[];
  onPick: (picks: Pick[]) => void;
}) {
  const [open, setOpen] = useState(false);
  const [search, setSearch] = useState("");
  const whole = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLInputElement>(null);
  useDismiss(whole, open, (escaped) => {
    if (escaped) field.current?.focus();
    setOpen(false);
  });

  const wanted = search.trim().toLowerCase();
  const found = tags.filter((r) => nameIn(line, r.path).toLowerCase().includes(wanted));
  const full = picks.length >= MOST_TAGS;

  return (
    <div className="tagpick" ref={whole}>
      <label className="field__label" htmlFor="live-tags">
        Tags ({picks.length} of {MOST_TAGS})
      </label>
      <div className="tagpick__box">
        {picks.map((p) => (
          <span className="tagpick__chip" key={p.path} title={p.path}>
            <span className={`swatch swatch--${p.slot}`} aria-hidden="true" />
            {nameIn(line, p.path)}
            <button type="button" aria-label={`Remove ${nameIn(line, p.path)}`} onClick={() => onPick(remove(picks, p.path))}>
              <Icon name="close" size={12} />
            </button>
          </span>
        ))}
        <input
          id="live-tags"
          ref={field}
          autoComplete="off"
          placeholder="Add a tag…"
          aria-expanded={open}
          aria-controls="live-tags-list"
          value={search}
          onClick={() => setOpen(true)}
          onChange={(e) => {
            setSearch(e.target.value);
            setOpen(true);
          }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") setOpen(true);
          }}
        />
      </div>
      {open ? (
        <div className="tagpick__list" id="live-tags-list" role="group" aria-label="Tags of this line">
          <div className="tagpick__bar">
            <span>{full ? `${MOST_TAGS} tags is the most. Remove one to add another.` : `${picks.length} of ${MOST_TAGS} selected`}</span>
            <button type="button" className="link" onClick={() => onPick([])}>Clear all</button>
          </div>
          {found.map((r) => {
            const on = picks.some((p) => p.path === r.path);
            return (
              <label className="tagpick__row" key={r.path} title={r.path}>
                <input
                  type="checkbox"
                  checked={on}
                  disabled={full && !on}
                  onChange={() => onPick(on ? remove(picks, r.path) : add(picks, r.path))}
                />
                <span className="tagpick__name">{nameIn(line, r.path)}</span>
                <span className="tagpick__value">{label(r.value)} {r.unit}</span>
              </label>
            );
          })}
          {found.length === 0 ? <p className="tagpick__none">No tag of this line has that in its name.</p> : null}
        </div>
      ) : null}
    </div>
  );
}
