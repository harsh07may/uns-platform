import { useState } from "react";
import { useHistory, WINDOWS } from "../data/useHistory";
import type { Reading } from "../types/api";
import { Icon } from "./Icon";
import { Lamp } from "./Lamp";
import { Trend } from "./Trend";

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
  onClose,
  onUnauthorised,
}: {
  reading: Reading;
  onClose: () => void;
  /** Called when the API says the session is gone. */
  onUnauthorised: () => void;
}) {
  const [seconds, setSeconds] = useState(WINDOWS[1].seconds);
  const history = useHistory(reading.path, reading, seconds, onUnauthorised);

  const relative = reading.path.split("/").slice(-3).join("/");

  return (
    <section className="card detail" aria-label={`History for ${reading.path}`}>
      <div className="detail__head">
        <div>
          <div className="detail__path" title={reading.path}>
            <Lamp quality={reading.quality} title={reading.quality} /> {relative}
          </div>
          <div className="detail__lineage">
            {/* Lineage, on the screen that invites the most doubt about a
                number: this is the exact address the value came from. */}
            from <code>{reading.source}</code> · model <b>{reading.model}</b>
            {reading.unit ? (
              <>
                {" "}
                · unit <b>{reading.unit}</b>
              </>
            ) : null}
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
          <button type="button" className="detail__close" onClick={onClose} aria-label="Close">
            <Icon name="close" />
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
            unit={reading.unit}
            invented={history.origin === "fixture"}
          />
        </>
      )}
    </section>
  );
}
