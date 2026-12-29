import { useEffect, useState } from "react";
import type { Signal } from "../../lib/connection";
import type { Answer, Found } from "../../lib/discovery";
import { Icon } from "../Icon";
import { Reason } from "./Reason";
import type { StepProps } from "./Where";

const TOP = "";

/** The server's own bookkeeping, which every OPC UA server has and nobody
 *  collects: Server, Aliases, Locations. */
const OWN = new Set(["i=2253", "i=23470", "i=31915"]);

/** An OPC UA device lists what it has. Folders open when they are clicked, and
 *  what can be collected has a tick box. */
export function BrowseTree({ draft: d, change, device }: StepProps) {
  const [answers, setAnswers] = useState<Record<string, Answer | "asking">>({});
  const [open, setOpen] = useState<Set<string>>(new Set());
  const [filter, setFilter] = useState("");
  const [typing, setTyping] = useState("");

  const ask = async (path: string) => {
    setAnswers((a) => ({ ...a, [path]: "asking" }));
    const answer = await device.browse(d, path === TOP ? undefined : path);
    setAnswers((a) => ({ ...a, [path]: answer }));
    // One folder and nothing else is not a choice, so it opens by itself.
    const inside = answer.nodes.filter((n) => !OWN.has(n.address));
    if (inside.length === 1 && inside[0].hasChildren && !inside[0].readable && !answers[inside[0].address]) {
      setOpen((o) => new Set(o).add(inside[0].address));
      await ask(inside[0].address);
    }
  };
  // Once, on arriving here. Nobody should have to press a button to see a list.
  useEffect(() => void ask(TOP), []); // eslint-disable-line react-hooks/exhaustive-deps

  const chosen = new Set(d.signals.map((s) => s.address));
  const pick = (nodes: Found[], on: boolean) => {
    const addresses = new Set(nodes.map((n) => n.address));
    const kept = d.signals.filter((s) => !addresses.has(s.address));
    const added: Signal[] = on ? nodes.map((n) => ({ address: n.address, name: n.name || n.address, data_type: n.dataType })) : [];
    // What was already there keeps the name somebody gave it.
    change({ ...d, signals: [...d.signals.filter((s) => on && addresses.has(s.address)), ...kept, ...added.filter((a) => !chosen.has(a.address))] });
  };

  const matches = (n: Found) => n.name.toLowerCase().includes(filter.trim().toLowerCase());

  const level = (path: string, depth: number) => {
    const answer = answers[path];
    const indent = { paddingLeft: 12 + depth * 18 };
    if (answer === undefined) return null;
    if (answer === "asking") return <p className="picker__say" style={indent}>Asking the device…</p>;
    if (answer.status !== "ok") {
      return (
        <div className="picker__say" style={indent} role="alert">
          <b>The device did not list anything.</b> <Reason text={answer.error ?? "It gave no reason."} />{" "}
          <button type="button" className="link" onClick={() => void ask(path)}>Try again</button>
        </div>
      );
    }
    const nodes = answer.nodes.filter((n) => !OWN.has(n.address));
    if (nodes.length === 0) return <p className="picker__say" style={indent}>Nothing in here.</p>;
    const tags = nodes.filter((n) => n.readable && matches(n));
    const all = tags.length > 1 && tags.every((n) => chosen.has(n.address));
    return (
      <>
        {tags.length > 1 ? (
          <label className="picker__row picker__row--all" style={indent}>
            <input type="checkbox" checked={all} onChange={() => pick(tags, !all)} />
            All {tags.length} of these
          </label>
        ) : null}
        {nodes.map((n) => {
          const isOpen = open.has(n.address);
          if (n.readable && !n.hasChildren) {
            if (!matches(n)) return null;
            return (
              <label className="picker__row" style={indent} key={n.address}>
                <input type="checkbox" checked={chosen.has(n.address)} onChange={(e) => pick([n], e.target.checked)} />
                <span className="picker__name">{n.name}</span>
                <small>{n.dataType}</small>
              </label>
            );
          }
          return (
            <div key={n.address}>
              <button
                type="button"
                className="picker__row picker__folder"
                style={indent}
                aria-expanded={isOpen}
                onClick={() => {
                  setOpen((o) => {
                    const next = new Set(o);
                    if (!next.delete(n.address)) next.add(n.address);
                    return next;
                  });
                  if (answers[n.address] === undefined) void ask(n.address);
                }}
              >
                <span className={`tree-row__twist${isOpen ? " is-open" : ""}`}><Icon name="chevron" size={14} /></span>
                {n.name}
              </button>
              {isOpen ? level(n.address, depth + 1) : null}
            </div>
          );
        })}
        {answer.truncated ? <p className="picker__say" style={indent}>There is more here than can be listed. Add the rest by node id.</p> : null}
      </>
    );
  };

  return (
    <>
      <div className="picker">
        <input
          className="picker__filter"
          type="search"
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          placeholder="Find by name in the folders you have open"
          aria-label="Find by name"
        />
        <div className="picker__list">{level(TOP, 0)}</div>
      </div>
      <details className="advanced">
        <summary>Add by node id</summary>
        <div className="step__add">
          <input
            value={typing}
            onChange={(e) => setTyping(e.target.value)}
            placeholder="ns=2;s=Press.Speed"
            aria-label="Node id"
          />
          <button
            type="button"
            className="form__add"
            disabled={typing.trim().length === 0 || chosen.has(typing.trim())}
            onClick={() => {
              const address = typing.trim();
              change({ ...d, signals: [...d.signals, { address, name: address.replace(/^.*=/, "") }] });
              setTyping("");
            }}
          >
            Add
          </button>
        </div>
      </details>
    </>
  );
}
