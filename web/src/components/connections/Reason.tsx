import { plainly } from "../../lib/connection";

/** Why something is not working, in plain words. What the device said is kept
 *  for whoever has to look it up. */
export function Reason({ text, plain: inWords = plainly }: { text: string; plain?: (said: string) => string }) {
  const plain = inWords(text);
  return (
    <span className="reason">
      {plain}
      {plain !== text ? (
        <details>
          <summary>What it said</summary>
          <code>{text}</code>
        </details>
      ) : null}
    </span>
  );
}
