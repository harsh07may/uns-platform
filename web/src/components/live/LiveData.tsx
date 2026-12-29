import { useMemo, useState } from "react";
import { useCharts } from "../../data/useCharts";
import { RANGES, chosen, nameIn, ofLine, panelsOf, refreshEvery, tagsOf, type Range, type View } from "../../lib/live";
import type { Reading } from "../../types/api";
import { PanelChart } from "./PanelChart";
import { TagPicker } from "./TagPicker";

/** A line's values over time, up to eight of them beside each other. */
export function LiveData({
  lines,
  readings,
  view,
  onView,
  onOpen,
  onUnauthorised,
}: {
  /** Where each line that runs is in the tree. */
  lines: string[];
  readings: Reading[];
  view: View;
  onView: (view: View) => void;
  /** Shows a tag in the Data Catalog. */
  onOpen: (path: string) => void;
  onUnauthorised: () => void;
}) {
  const [range, setRange] = useState<Range>({ kind: "last", seconds: 900 });
  const [paused, setPaused] = useState<number | null>(null);
  const [moment, setMoment] = useState<number | null>(null);
  const paths = view.picks.map((p) => p.path);
  const { answer, error } = useCharts(paths, range, paused, onUnauthorised);
  const panels = useMemo(() => (answer ? panelsOf(view.picks, answer.charts) : []), [view.picks, answer]);
  const current = useMemo(() => new Map(readings.map((r) => [r.path, r])), [readings]);

  if (lines.length === 0) {
    return (
      <main className="page">
        <div className="card nothing">
          <h2>Nothing to show yet</h2>
          <p>Values appear here once a line is running. Start one on the Lines page.</p>
        </div>
      </main>
    );
  }

  const drawn = new Set(panels.flatMap((p) => p.series.map((s) => s.pick.path)));
  const empty = paths.filter((path) => answer?.charts.has(path) && !drawn.has(path));
  const every = refreshEvery(range);

  return (
    <main className="page">
      <div className="card live__controls">
        <label className="field live__of">
          <span className="field__label">Line</span>
          <select className="field__input" value={view.line} onChange={(e) => onView(ofLine(e.target.value, readings))}>
            {lines.map((l) => <option key={l}>{l}</option>)}
          </select>
        </label>
        <TagPicker line={view.line} tags={tagsOf(view.line, readings)} picks={view.picks} onPick={(picks) => onView({ ...view, picks })} />
        <Times range={range} onRange={(r) => { setRange(r); setPaused(null); }} />
        <label className="live__run">
          <input
            type="checkbox"
            checked={paused === null && every !== null}
            disabled={every === null}
            onChange={(e) => setPaused(e.target.checked ? null : (answer?.to ?? Date.now()))}
          />
          Live
        </label>
      </div>

      <p className="live__when" role="status">
        {error ? <b className="live__error">History did not answer: {error} </b> : null}
        {moment !== null
          ? new Date(moment).toLocaleString()
          : answer
            ? `${new Date(answer.from).toLocaleString()} to ${new Date(answer.to).toLocaleString()}`
            : error ? null : "Reading…"}
      </p>

      {view.picks.length === 0 ? (
        <div className="card nothing">
          <h2>Choose a tag</h2>
          <p>Pick up to eight tags of this line above to see them over time.</p>
        </div>
      ) : null}
      {answer
        ? panels.map((panel) => (
            <PanelChart
              key={panel.series[0].pick.path}
              panel={panel}
              line={view.line}
              from={answer.from}
              to={answer.to}
              current={current}
              moment={moment}
              onMoment={setMoment}
              onOpen={onOpen}
            />
          ))
        : null}
      {empty.length > 0 ? (
        <p className="page__hint">
          Nothing good was stored in this time for {empty.map((path) => nameIn(view.line, path)).join(", ")}.
        </p>
      ) : null}
    </main>
  );
}

/** How far back to look, or between which two moments. */
function Times({ range, onRange }: { range: Range; onRange: (range: Range) => void }) {
  const [choosing, setChoosing] = useState(false);
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [problem, setProblem] = useState<string | null>(null);

  return (
    <div className="live__times">
      <div className="windows" role="group" aria-label="Time">
        {RANGES.map((r) => {
          const on = !choosing && range.kind === "last" && range.seconds === r.seconds;
          return (
            <button
              key={r.seconds}
              type="button"
              className={`windows__btn${on ? " is-on" : ""}`}
              aria-pressed={on}
              onClick={() => {
                setChoosing(false);
                onRange({ kind: "last", seconds: r.seconds });
              }}
            >
              {r.label}
            </button>
          );
        })}
        <button type="button" className={`windows__btn${choosing ? " is-on" : ""}`} aria-expanded={choosing} onClick={() => setChoosing(!choosing)}>
          Dates…
        </button>
      </div>
      {choosing ? (
        <form
          className="live__dates"
          onSubmit={(e) => {
            e.preventDefault();
            const window = chosen(from, to, Date.now());
            setProblem(typeof window === "string" ? window : null);
            if (typeof window !== "string") onRange(window);
          }}
        >
          <label className="field">
            <span className="field__label">From</span>
            <input className="field__input" type="datetime-local" value={from} onChange={(e) => setFrom(e.target.value)} />
          </label>
          <label className="field">
            <span className="field__label">To</span>
            <input className="field__input" type="datetime-local" value={to} onChange={(e) => setTo(e.target.value)} />
          </label>
          <button type="submit" className="form__publish">Show</button>
          {problem ? <p className="field__problem" role="alert">{problem}</p> : null}
        </form>
      ) : null}
    </div>
  );
}
