import { useState } from "react";
import type { Device, Tried } from "../../data/useDevice";
import { ADVANCED, kindOf, whereKey, whereProblems, type Draft, type Problems } from "../../lib/connection";
import { Folded } from "../Folded";
import { Pill } from "../Pill";
import { Reason } from "./Reason";

export interface StepProps {
  draft: Draft;
  change: (d: Draft) => void;
  /** Shown once somebody has tried to go on. */
  problems: Problems;
  device: Device;
  /** The stored connection has a password, which is never shown. */
  hasPassword?: boolean;
  /** The first thing to fill in on this screen. */
  first?: boolean;
}

/** Where the device is, and whether it answers. */
export function Where({ draft: d, change, problems, device, hasPassword = false, first = false }: StepProps) {
  // Kept with what it is about: an answer can come after the address changed.
  const [last, setLast] = useState<{ of: string; answer: Tried | "trying" } | null>(null);
  const of = whereKey(d);
  const tried = last?.of === of ? last.answer : null;
  const set = (over: Partial<Draft>) => change({ ...d, ...over });
  const kind = kindOf(d.protocol);
  const advanced = ADVANCED[d.protocol];
  const ready = Object.keys(whereProblems(d, hasPassword)).length === 0;

  return (
    <div className="step">
      <label className="door__field">
        {d.protocol === "mqtt" ? "Broker address" : "Address"}
        <input
          autoFocus={first}
          value={d.address}
          placeholder={kind.example}
          onChange={(e) => set({ address: e.target.value })}
          aria-invalid={problems.address !== undefined}
        />
        {problems.address ? (
          <span className="field__problem">{problems.address}</span>
        ) : (
          <span className="field__hint">Its IP address or name. Add a port, such as :1502, only if it is not the usual one.</span>
        )}
      </label>

      {d.protocol !== "modbus_tcp" ? (
        <fieldset className="choice">
          <legend>Encryption</legend>
          <label>
            <input type="radio" checked={d.encrypted} onChange={() => set({ encrypted: true })} />
            <span><b>Encrypted</b><small>Use this if the device offers it.</small></span>
          </label>
          <label>
            <input type="radio" checked={!d.encrypted} onChange={() => set({ encrypted: false })} />
            <span>
              <b>Not encrypted</b>
              <small>
                For devices that offer nothing else. Anyone on that network can read the values
                {d.signsIn ? " and the password" : ""}. The audit trail records that you accepted this.
              </small>
            </span>
          </label>
        </fieldset>
      ) : null}

      {d.protocol !== "modbus_tcp" ? (
        <>
          <label className="tick">
            <input type="checkbox" checked={d.signsIn} onChange={(e) => set({ signsIn: e.target.checked })} />
            It asks for a username and password
          </label>
          {d.signsIn ? (
            <div className="step__pair">
              <label className="door__field">
                Username
                <input autoComplete="off" value={d.username} onChange={(e) => set({ username: e.target.value })} />
                {problems.username ? <span className="field__problem">{problems.username}</span> : null}
              </label>
              <label className="door__field">
                Password
                <input
                  type="password"
                  autoComplete="new-password"
                  value={d.password}
                  placeholder={hasPassword ? "stored; type to replace it" : ""}
                  onChange={(e) => set({ password: e.target.value })}
                />
                {problems.password ? <span className="field__problem">{problems.password}</span> : null}
              </label>
            </div>
          ) : null}
        </>
      ) : null}

      {advanced.length > 0 ? (
        <Folded title="Advanced" needed={advanced.some((a) => problems[a.key] !== undefined)}>
          <p className="field__hint">These have a default that suits most devices. Leave them empty to use it.</p>
          <div className="step__pair">
            {advanced.map((a) => (
              <label className="door__field" key={a.key}>
                {a.label}
                <input
                  inputMode="numeric"
                  value={d.advanced[a.key] ?? ""}
                  placeholder={a.fallback}
                  onChange={(e) => set({ advanced: { ...d.advanced, [a.key]: e.target.value } })}
                />
                {problems[a.key] ? <span className="field__problem">{problems[a.key]}</span> : null}
              </label>
            ))}
          </div>
        </Folded>
      ) : null}

      <div className="step__test">
        <button
          type="button"
          className="form__add"
          disabled={!ready || tried === "trying"}
          onClick={async () => {
            setLast({ of, answer: "trying" });
            const answer = await device.test(d);
            setLast((l) => (l?.of === of ? { of, answer } : l));
          }}
        >
          {tried === "trying" ? "Trying…" : "Test connection"}
        </button>
        <span role="status">
          {tried === null || tried === "trying" ? null : tried.ok ? (
            <Pill tone="ok">It answers</Pill>
          ) : (
            <>
              <Pill tone="bad">No connection</Pill> <Reason text={tried.why} />
            </>
          )}
        </span>
      </div>
    </div>
  );
}
