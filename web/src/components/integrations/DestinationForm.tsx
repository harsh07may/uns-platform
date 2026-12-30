import { useState } from "react";
import type { Integrations } from "../../data/useIntegrations";
import type { Tried } from "../../data/useDevice";
import type { Problems } from "../../lib/connection";
import {
  chatAt, destinationProblems, isOpenWeb, kindNamed, plainlySent, suggestDestination, triedKey, type DestinationDraft, type SignIn,
} from "../../lib/integration";
import { Reason } from "../connections/Reason";
import { Folded } from "../Folded";
import { Pill } from "../Pill";

const SIGN_IN: [SignIn, string][] = [
  ["none", "Nothing, or the address holds the key"],
  ["bearer", "A token"],
  ["basic", "A username and password"],
];

/** Where another system is, how to get in, and whether that works. */
export function DestinationForm({
  draft: d,
  change,
  problems,
  test,
  id,
  hasPassword = false,
  example,
  alarms = false,
}: {
  draft: DestinationDraft;
  change: (d: DestinationDraft) => void;
  /** Shown once somebody has tried to go on. */
  problems: Problems;
  test: Integrations["test"];
  /** The stored one that is being changed. */
  id?: number;
  hasPassword?: boolean;
  /** What an address there looks like, when its kind does not say it. */
  example?: string;
  /** It is for alarms, and not for values. */
  alarms?: boolean;
}) {
  // Kept with what it is about: an answer can come after the address changed.
  const [last, setLast] = useState<{ of: string; answer: Tried | "trying" } | null>(null);
  const of = triedKey(d);
  const tried = last?.of === of ? last.answer : null;
  const set = (over: Partial<DestinationDraft>) => change({ ...d, ...over });
  const ready = Object.keys(destinationProblems(d, hasPassword)).length === 0;

  const field = (key: keyof DestinationDraft, label: string, hint: string, over: React.InputHTMLAttributes<HTMLInputElement> = {}) => (
    <label className="door__field">
      {label}
      <input value={String(d[key])} aria-invalid={problems[key] !== undefined} onChange={(e) => set({ [key]: e.target.value })} {...over} />
      {problems[key] ? (
        <span className="field__problem">{problems[key]}</span>
      ) : hint ? (
        <span className="field__hint">{hint}</span>
      ) : null}
    </label>
  );
  const password = field("password", d.signIn === "bearer" ? "Token" : "Password", "", {
    type: "password", autoComplete: "new-password", placeholder: hasPassword ? "stored; type to replace it" : "",
  });
  const username = field("username", "Username", "", { autoComplete: "off" });

  return (
    <div className="step">
      {field(
        "address",
        d.kind === "email" ? "Mail server" : "Address",
        d.kind === "email" ? "Its name. Add a port only if it is not 587, such as mail.example.com:465." : d.kind === "webhook" ? "The whole address, as the other system gives it." : "Its name or IP address. Add a port only if it is not the usual one.",
        { autoFocus: id === undefined, placeholder: example ?? kindNamed(d.kind).example },
      )}
      {d.kind === "email" ? (
        <>
          {field("from", "From", "The address people see. The mail server has to let us use it.", { placeholder: "alarms@example.com" })}
          <label className="door__field">
            To
            <textarea rows={3} className="mailto" value={d.to} aria-invalid={problems.to !== undefined} placeholder={"maintenance@example.com\nshift@example.com"}
              onChange={(e) => set({ to: e.target.value })} />
            {problems.to ? <span className="field__problem">{problems.to}</span> : <span className="field__hint">One on a line. Each gets a mail of their own.</span>}
          </label>
        </>
      ) : null}

      {d.kind !== "webhook" ? (
        <fieldset className="choice">
          <legend>Encryption</legend>
          <label>
            <input type="radio" checked={d.encrypted} onChange={() => set({ encrypted: true })} />
            <span><b>Encrypted</b><small>Its certificate is checked.</small></span>
          </label>
          <label>
            <input type="radio" checked={!d.encrypted} onChange={() => set({ encrypted: false })} />
            <span>
              <b>Not encrypted</b>
              <small>Anyone on that network can read {d.kind === "email" ? "the mails" : "the values and the password"}. The audit trail records that you accepted this.</small>
            </span>
          </label>
        </fieldset>
      ) : isOpenWeb(d) ? (
        <label className="tick">
          <input type="checkbox" checked={!d.encrypted} onChange={(e) => set({ encrypted: !e.target.checked })} />
          Send without encryption. Anyone on that network can read it.
        </label>
      ) : null}

      {d.kind === "webhook" ? (
        <label className="door__field">
          It asks for
          <select value={d.signIn} onChange={(e) => set({ signIn: e.target.value as SignIn, password: "" })}>
            {SIGN_IN.map(([value, label]) => <option key={value} value={value}>{label}</option>)}
          </select>
        </label>
      ) : null}
      {d.kind === "mqtt" || d.kind === "email" ? (
        <label className="tick">
          <input type="checkbox" checked={d.signIn === "basic"} onChange={(e) => set({ signIn: e.target.checked ? "basic" : "none" })} />
          It asks for a username and password
          {problems.signIn ? <span className="field__problem">{problems.signIn}</span> : null}
        </label>
      ) : null}
      {d.kind === "postgres" ? <div className="step__pair">{field("database", "Database", "")}</div> : null}
      {d.signIn === "basic" ? <div className="step__pair">{username}{password}</div> : null}
      {d.signIn === "bearer" ? password : null}

      <Folded title="Advanced" needed={problems.table !== undefined || problems.prefix !== undefined}>
        <div className="step">
          {d.kind === "postgres" ? field("table", "Table", "It is made when it is not there.", { placeholder: "uns_values" }) : null}
          {d.kind === "mqtt" ? field("prefix", "Put before every topic", "Leave it empty to use the same topics as here.", { placeholder: "europe" }) : null}
          <label className="door__field">
            Certificate of its authority
            <textarea rows={4} value={d.certificate} placeholder="-----BEGIN CERTIFICATE-----" onChange={(e) => set({ certificate: e.target.value })} />
            <span className="field__hint">Only when your company signs its own certificates.</span>
          </label>
        </div>
      </Folded>

      {field("name", "Name", "What people here call it.", { placeholder: suggestDestination(d) })}

      <div className="step__test">
        <button
          type="button"
          className="form__add"
          disabled={!ready || tried === "trying"}
          onClick={async () => {
            setLast({ of, answer: "trying" });
            const answer = await test(d, id);
            setLast((l) => (l?.of === of ? { of, answer } : l));
          }}
        >
          {tried === "trying" ? "Trying…" : "Test"}
        </button>
        <span role="status">
          {tried === null || tried === "trying" ? (
            <span className="field__hint">{d.kind === "email" ? "Sends everybody a short mail."
                : d.kind !== "webhook" ? "Signs in and writes nothing."
                : chatAt(d.address) !== null ? "Posts a short message there." : `Sends an empty list${alarms ? " of alarms" : ""}.`}</span>
          ) : tried.ok ? (
            <Pill tone="ok">It works</Pill>
          ) : (
            <><Pill tone="bad">It does not work</Pill> <Reason text={tried.why} plain={plainlySent} /></>
          )}
        </span>
      </div>
    </div>
  );
}
