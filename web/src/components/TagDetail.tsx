import { useState } from "react";
import { useHistory, WINDOWS } from "../data/useHistory";
import type { Reading } from "../types/api";
import { qualityTone } from "../lib/tone";
import { Pill } from "./Pill";
import { Trend } from "./Trend";
import { label } from "./trend-shape";

/**
 * One tag, with what the historian actually holds for it.
 *
 * This is the half of the product the console could not show before: the
 * overview says what a tag reads now, and this says what it has been doing.
 * "Storage: queryable history" is not a claim a platform gets to make from a
 * schema — it has to be on the screen.
 */
export function TagDetail({
  reading,
  onLive,
  onUnauthorised,
}: {
  reading: Reading;
  /** Puts it on the Live Data page, beside others. */
  onLive: () => void;
  /** Called when the API says the session is gone. */
  onUnauthorised: () => void;
}) {
  const [seconds, setSeconds] = useState(WINDOWS[1].seconds);
  const history = useHistory(reading.path, reading, seconds, onUnauthorised);

  return (
    <section className="card detail" aria-label={`History for ${reading.path}`}>
      <div className="detail__head">
        <div>
          <div className="detail__now">
            <span className="detail__value">{label(reading.value)}</span>
            {reading.unit ? <span className="detail__unit">{reading.unit}</span> : null}
            <Pill tone={qualityTone(reading.quality)}>{reading.quality}</Pill>
          </div>
          <div className="detail__lineage">
            {/* Lineage, on the screen that invites the most doubt about a
                number: this is the exact address the value came from. */}
            from <code>{reading.source}</code> · model <b>{reading.model}</b>
          </div>
        </div>

        <div className="detail__controls">
          {/* Filters in one row above the chart. */}
          <div className="windows" role="group" aria-label="Time window">
            {WINDOWS.map((w) => (
              <button
                key={w.seconds}
                type="button"
                className={`windows__btn${w.seconds === seconds ? " is-on" : ""}`}
                aria-pressed={w.seconds === seconds}
                onClick={() => setSeconds(w.seconds)}
              >
                {w.label}
              </button>
            ))}
          </div>
          <button type="button" className="trend__toggle" onClick={onLive}>
            Open in Live Data
          </button>
        </div>
      </div>

      {history === null ? (
        <p className="empty">Asking the read API for this tag's history…</p>
      ) : (
        <>
          {history.truncated ? (
            <p className="detail__clipped">
              The service returned its maximum number of rows, so this window starts later
              than asked. The newest samples are shown; narrow the window to see all of them.
            </p>
          ) : null}
          <Trend
            points={history.points}
            invented={history.origin === "fixture"}
          />
        </>
      )}
    </section>
  );
}
