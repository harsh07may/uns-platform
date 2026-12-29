import { useState } from "react";
import { guessPayload, type Payload } from "../../lib/connection";
import { sharedFilter, type Answer, type Found } from "../../lib/discovery";
import { Reason } from "./Reason";
import type { StepProps } from "./Where";

const READ_AS: [Payload, string][] = [
  ["json_value", "Just the value"],
  ["json_pointer", "JSON with fields"],
  ["raw_string", "Text"],
];

const TYPES: [string, string][] = [
  ["Double", "Number"],
  ["Int64", "Whole number"],
  ["Boolean", "Yes or no"],
  ["String", "Text"],
];

/** A broker cannot say what it carries, so the only way to know is to listen
 *  for a moment. */
export function BrowseTopics({ draft: d, change, device, problems }: StepProps) {
  const [heard, setHeard] = useState<Answer | "listening" | null>(null);
  const chosen = new Set(d.signals.map((s) => s.address));

  const listen = async () => {
    setHeard("listening");
    setHeard(await device.browse(d));
  };

  const pick = (n: Found, on: boolean) => {
    const signals = on
      ? [...d.signals, { address: n.address, name: n.address.split("/").pop() || n.address }]
      : d.signals.filter((s) => s.address !== n.address);
    const next = { ...d, signals };
    // The first one says how to read them, and together they say what to
    // listen to. Both stay on the screen to be changed.
    if (on && d.signals.length === 0) Object.assign(next, guessPayload(n.sample));
    next.topics = sharedFilter(signals.map((s) => s.address)) || d.topics;
    change(next);
  };

  return (
    <>
      <label className="door__field">
        Topics to listen to
        <input value={d.topics} onChange={(e) => change({ ...d, topics: e.target.value })} placeholder="plant/#" />
        {problems.topics ? (
          <span className="field__problem">{problems.topics}</span>
        ) : (
          <span className="field__hint"># stands for everything below. Everything that matches is collected.</span>
        )}
      </label>
      <div className="step__test">
        <button type="button" className="form__add" disabled={!d.topics.trim() || heard === "listening"} onClick={() => void listen()}>
          {heard === "listening" ? "Listening for 3 seconds…" : "Listen and show what arrives"}
        </button>
      </div>

      {heard !== null && heard !== "listening" ? (
        heard.status !== "ok" ? (
          <div className="picker__say" role="alert"><b>The broker did not answer.</b> <Reason text={heard.error ?? "It gave no reason."} /></div>
        ) : heard.nodes.length === 0 ? (
          <p className="picker__say">Nothing arrived. A topic that is quiet at this moment is not heard; you can save it all the same.</p>
        ) : (
          <div className="picker">
            <div className="picker__list">
              {heard.nodes.map((n) => (
                <label className="picker__row" key={n.address}>
                  <input type="checkbox" checked={chosen.has(n.address)} onChange={(e) => pick(n, e.target.checked)} />
                  <span className="picker__name">{n.address}</span>
                  <small title={n.sample}>{n.sample}</small>
                </label>
              ))}
            </div>
          </div>
        )
      ) : null}

      <div className="step__pair">
        <label className="door__field">
          A message is
          <select value={d.payload} onChange={(e) => change({ ...d, payload: e.target.value as Payload })}>
            {READ_AS.map(([v, label]) => <option key={v} value={v}>{label}</option>)}
          </select>
        </label>
        {d.payload === "json_pointer" ? (
          <label className="door__field">
            Field with the value
            <input value={d.pointer} onChange={(e) => change({ ...d, pointer: e.target.value })} placeholder="value" />
            {problems.pointer ? <span className="field__problem">{problems.pointer}</span> : null}
          </label>
        ) : null}
        {d.payload !== "raw_string" ? (
          <label className="door__field">
            The value is
            <select value={d.type} onChange={(e) => change({ ...d, type: e.target.value })}>
              {TYPES.map(([v, label]) => <option key={v} value={v}>{label}</option>)}
            </select>
          </label>
        ) : null}
      </div>
    </>
  );
}
