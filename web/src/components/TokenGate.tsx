import { useState } from "react";
import type { TokenState } from "../data/useToken";

/**
 * Where the shared bearer token is pasted.
 *
 * Not a sign-in, and it says so. The control API ships one token and records
 * one actor in its trail; there is nobody to be signed in as yet. Dressing
 * this up as a login would be the one thing worse than asking for a token:
 * it would imply an identity that does not exist, and an audit trail that
 * names a person.
 *
 * Deliberately not a wall across the page. The console renders the bundled
 * fixture without a token -- that is how it is opened for the first time --
 * and a modal would hide the thing somebody came to look at. It is a strip
 * that says what is missing and what cannot be done until it is given.
 */
export function TokenGate({ state, live }: { state: TokenState; live: boolean }) {
  const [input, setInput] = useState("");
  const [rejected, setRejected] = useState(false);

  if (state.token !== null) {
    return (
      <p className="gate gate--held">
        <span className="gate__bar" aria-hidden="true" />
        <span className="gate__text">
          {live ? (
            <>
              <b>Signed in with the shared token.</b> Reads and writes go to the control API as{" "}
              <code>control-api-token</code> — one token for everyone, recorded under that name in
              the audit trail.
            </>
          ) : (
            <>
              <b>A token is held, and the control API is not answering.</b> The page below is
              example data until it does.
            </>
          )}
        </span>
        <button className="gate__forget" type="button" onClick={state.forget}>
          Forget it
        </button>
      </p>
    );
  }

  return (
    <form
      className="gate"
      onSubmit={(e) => {
        e.preventDefault();
        const ok = state.submit(input);
        setRejected(!ok);
        if (ok) setInput("");
      }}
    >
      <span className="gate__bar gate__bar--warn" aria-hidden="true" />
      <span className="gate__text">
        {state.refused ? (
          <>
            <b>The control API refused that token.</b> It has been dropped. Check{" "}
            <code>CONTROL_API_TOKEN</code> on the service and paste it again.
          </>
        ) : (
          <>
            <b>No token.</b> The console needs the control API's shared bearer token to show a real
            plant or to change anything. There is no sign-in: this is one token for everyone, and
            every write it makes is recorded under one name.
          </>
        )}
      </span>
      <input
        className="gate__input"
        type="password"
        value={input}
        autoComplete="off"
        spellCheck={false}
        placeholder="bearer token"
        aria-label="control API bearer token"
        onChange={(e) => {
          setInput(e.target.value);
          setRejected(false);
        }}
      />
      <button className="gate__submit" type="submit">
        Use it
      </button>
      {rejected ? (
        <span className="gate__rejected">
          That is not a token: it is empty, or it has a space in it.
        </span>
      ) : null}
    </form>
  );
}
