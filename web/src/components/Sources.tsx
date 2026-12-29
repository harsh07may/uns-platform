import { addressOf, kindOf, statusWord } from "../lib/connection";
import type { Cause } from "../lib/cause";
import { Pill } from "./Pill";

/** The devices behind the tags above, or behind the `single` one. */
export function Sources({ sources, single, onOpen }: { sources: Cause[]; single: boolean; onOpen: (id: number) => void }) {
  if (sources.length === 0) return null;
  return (
    <section className="card">
      <h2 className="card__title">{single ? "Where this comes from" : "Where these come from"}</h2>
      {sources.map(({ connection: c, tags }) => {
        const [tone, word] = statusWord(c.status.state);
        return (
          <div className="source" key={c.id}>
            <div>
              <button type="button" className="link source__name" onClick={() => onOpen(c.id)}>{c.name}</button>
              <div className="source__addr">{kindOf(c.protocol).name} at {addressOf(c)}</div>
            </div>
            <div className="source__meta">
              {single ? null : <span><b>{tags}</b> of these tags</span>}
              <Pill tone={tone}>{word}</Pill>
            </div>
          </div>
        );
      })}
    </section>
  );
}
