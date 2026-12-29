import { useMemo, useState } from "react";
import { Folded } from "./Folded";
import { lines as failureLines } from "../data/client";
import type { ModelEditor } from "../data/useModelEditor";
import { nextStep } from "../data/verdict";
import {
  KINDS,
  TRANSFORMS,
  attributesFrom,
  blankAttribute,
  diff,
  joinPath,
  moveRoot,
  nextId,
  problemsAt,
  problemsOf,
  spell,
  splitPath,
  type AttributeDraft,
  type Draft,
  type Kind,
  type Problem,
  type TransformDraft,
  type TransformKind,
} from "../lib/modelDraft";
import type { Connection } from "../lib/connection";
import { collectedTags, type CollectedTag } from "../lib/rawTopic";

/**
 * A line: the signals of its machines, under names people know.
 *
 * It draws. Every rule is in `lib/modelDraft` and `data/verdict`, every call
 * in `data/useModelEditor`, because the web test runner has no DOM and
 * anything written here cannot be reached by a test.
 */

function Field({
  label,
  hint,
  problems,
  wide,
  children,
}: {
  label: string;
  hint?: string;
  problems?: string[];
  /** Spans the whole grid row: for the fields whose value must be read whole. */
  wide?: boolean;
  children: React.ReactNode;
}) {
  return (
    <label className={wide ? "field field--wide" : "field"}>
      <span className="field__label">{label}</span>
      {children}
      {hint ? <span className="field__hint">{hint}</span> : null}
      {(problems ?? []).map((m, i) => (
        <span className="field__problem" key={i}>
          {m}
        </span>
      ))}
    </label>
  );
}

function TransformFields({
  attribute,
  at,
  problems,
  onChange,
}: {
  attribute: AttributeDraft;
  at: string;
  problems: Problem[];
  onChange: (t: TransformDraft) => void;
}) {
  const t = attribute.transform;
  const set = (over: Partial<TransformDraft>) => onChange({ ...t, ...over });
  const p = (name: string) => problemsAt(problems, `${at}.transform${name}`);

  return (
    <div className="model__transform">
      <Field label="Show the value" problems={p("")}>
        <select
          className="field__input"
          value={t.kind}
          onChange={(e) => set({ kind: e.target.value as TransformKind })}
        >
          {TRANSFORMS.map(([id, label]) => (
            <option key={id} value={id}>
              {label}
            </option>
          ))}
        </select>
      </Field>

      {t.kind === "scale" ? (
        <>
          <Field label="Multiply by" problems={p(".factor")}>
            <input
              className="field__input"
              value={t.factor}
              onChange={(e) => set({ factor: e.target.value })}
              placeholder="0.1"
            />
          </Field>
          <Field label="Then add" problems={p(".offset")}>
            <input
              className="field__input"
              value={t.offset}
              onChange={(e) => set({ offset: e.target.value })}
              placeholder="0"
            />
          </Field>
        </>
      ) : null}

      {t.kind === "unit" ? (
        <>
          <Field label="From">
            <input
              className="field__input"
              value={t.from}
              onChange={(e) => set({ from: e.target.value })}
              placeholder="mbar"
            />
          </Field>
          <Field label="To">
            <input
              className="field__input"
              value={t.to}
              onChange={(e) => set({ to: e.target.value })}
              placeholder="bar"
            />
          </Field>
        </>
      ) : null}

      {t.kind === "bit_to_state" ? (
        <>
          <Field label="Bit" problems={p(".bit")}>
            <input
              className="field__input"
              value={t.bit}
              onChange={(e) => set({ bit: e.target.value })}
              placeholder="3"
            />
          </Field>
          <Field label="Word when it is 1">
            <input
              className="field__input"
              value={t.on}
              onChange={(e) => set({ on: e.target.value })}
              placeholder="open"
            />
          </Field>
          <Field label="Word when it is 0">
            <input
              className="field__input"
              value={t.off}
              onChange={(e) => set({ off: e.target.value })}
              placeholder="shut"
            />
          </Field>
        </>
      ) : null}

      {t.kind === "enum_to_text" ? (
        <div className="model__codes">
          <div className="form__tags-head">
            <span>What each number means</span>
            <button
              type="button"
              className="form__add"
              onClick={() => set({ codes: [...t.codes, { code: "", text: "" }] })}
            >
              Add a number
            </button>
          </div>
          {/* An unmapped code is an error at runtime, never a passthrough, so
              the list has to be complete rather than representative. */}
          {t.codes.map((c, i) => (
            <div className="model__code" key={i}>
              <input
                className="field__input field__input--mono"
                value={c.code}
                onChange={(e) =>
                  set({
                    codes: t.codes.map((x, j) => (j === i ? { ...x, code: e.target.value } : x)),
                  })
                }
                placeholder="0"
                aria-label={`Code ${i + 1}`}
              />
              <input
                className="field__input"
                value={c.text}
                onChange={(e) =>
                  set({
                    codes: t.codes.map((x, j) => (j === i ? { ...x, text: e.target.value } : x)),
                  })
                }
                placeholder="idle"
                aria-label={`Code ${i + 1} means`}
              />
              <button
                type="button"
                className="form__remove"
                aria-label={`Remove code ${i + 1}`}
                onClick={() => set({ codes: t.codes.filter((_, j) => j !== i) })}
              >
                ×
              </button>
              {problemsAt(problems, `${at}.transform.codes.${i}`).map((m, j) => (
                <span className="field__problem" key={j}>
                  {m}
                </span>
              ))}
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}

/** One signal of the line: where it hangs, what it is called, and its unit. */
function SignalRow({
  root,
  attribute: a,
  index,
  from,
  problems,
  onChange,
  onRemove,
}: {
  root: string;
  attribute: AttributeDraft;
  index: number;
  /** The device it is read from, when there is one. */
  from: string | null;
  problems: Problem[];
  onChange: (a: AttributeDraft) => void;
  onRemove: () => void;
}) {
  const at = `attributes.${index}`;
  const p = (name: string) => problemsAt(problems, `${at}.${name}`);
  const set = (over: Partial<AttributeDraft>) => onChange({ ...a, ...over });
  const split = splitPath(root, a.path);
  const name = split?.name || `signal ${index + 1}`;
  const inside = problems.some(
    (x) => x.field.startsWith(`${at}.`) && ![`${at}.path`, `${at}.kind`].includes(x.field),
  );

  return (
    <li className="signal">
      <div className="signal__row">
        {split !== null ? (
          <>
            <input
              className="field__input"
              value={split.machine}
              onChange={(e) => set({ path: joinPath(root, e.target.value, split.name) })}
              placeholder="machine"
              aria-label={`Machine of ${name}`}
            />
            <input
              className="field__input"
              value={split.name}
              onChange={(e) => set({ path: joinPath(root, split.machine, e.target.value) })}
              placeholder="name"
              aria-label={`Name of signal ${index + 1}`}
            />
          </>
        ) : (
          <input
            className="field__input field__input--mono signal__whole"
            value={a.path}
            onChange={(e) => set({ path: e.target.value })}
            aria-label={`Path of signal ${index + 1}`}
          />
        )}
        <input
          className="field__input"
          value={a.unit}
          onChange={(e) => set({ unit: e.target.value })}
          placeholder="unit"
          aria-label={`Unit of ${name}`}
        />
        <select
          className="field__input"
          value={a.kind}
          onChange={(e) => set({ kind: e.target.value as Kind })}
          aria-label={`Type of ${name}`}
        >
          {KINDS.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
        </select>
        <button type="button" className="form__remove" aria-label={`Leave out ${name}`} onClick={onRemove}>×</button>
      </div>
      {[...p("path"), ...p("kind")].map((m) => <span className="field__problem" key={m}>{m}</span>)}
      <Folded
        title={<>{from ? `From ${from}` : a.raw_topic ? "Where it comes from" : "Say where it comes from"}{a.transform.kind !== "none" ? ", converted" : ""}</>}
        needed={a.raw_topic === "" || inside}
      >
        <TransformFields attribute={a} at={at} problems={problems} onChange={(transform) => set({ transform })} />
        <div className="form__grid">
          <Field label="Raw topic" problems={p("raw_topic")} wide>
            <input className="field__input field__input--mono" value={a.raw_topic}
              onChange={(e) => set({ raw_topic: e.target.value })} placeholder="raw/edge/press_1/ns=2;s=Press1.Temp" />
          </Field>
          <Field label="Runtime" problems={p("gateway")}>
            <input className="field__input field__input--mono" value={a.gateway} onChange={(e) => set({ gateway: e.target.value })} />
          </Field>
          <Field label="Device key" problems={p("source")}>
            <input className="field__input field__input--mono" value={a.source} onChange={(e) => set({ source: e.target.value })} />
          </Field>
          <Field label="Number in this line" problems={p("id")}>
            <input className="field__input field__input--mono" value={a.id} onChange={(e) => set({ id: e.target.value })} />
          </Field>
        </div>
      </Folded>
    </li>
  );
}

/** What the API or the engine has to say, in its own sentences. */
function Told({ title, lines }: { title: string; lines: string[] }) {
  if (lines.length === 0) return null;
  return (
    <div className="notice" role="alert">
      <span className="notice__bar" aria-hidden="true" />
      <span>
        <b>{title}</b>
        {lines.map((l, i) => <span className="notice__detail" key={i}>{l}</span>)}
      </span>
    </div>
  );
}

function Comparison({ base, draft }: { base: Draft | null; draft: Draft }) {
  const d = useMemo(() => diff(base, draft), [base, draft]);
  if (base === null || d.same) return null;
  return (
    <div className="model__diff">
      <div className="form__tags-head">
        <span>What changes when you start it</span>
      </div>
      {d.added.map((c) => (
        <p className="model__change model__change--add" key={`a${c.path}`}>
          <span className="model__mark">new</span> <code>{c.path}</code>
        </p>
      ))}
      {d.removed.map((c) => (
        <p className="model__change model__change--remove" key={`r${c.path}`}>
          <span className="model__mark">gone</span> <code>{c.path}</code>
          {/* Worth saying: the engine stops publishing, but the last retained
              value stays on the broker until something clears it. */}
          <span className="browse__hint">
            its last value stays visible until it is cleared
          </span>
        </p>
      ))}
      {d.changed.map((c) => (
        <p className="model__change" key={`c${c.path}`}>
          <span className="model__mark">changed</span> <code>{c.path}</code>
          <span className="browse__hint">{c.fields.join(", ")}</span>
        </p>
      ))}
    </div>
  );
}

export interface ModelFormProps {
  editor: ModelEditor;
  /** The devices whose signals can be taken. */
  devices: Connection[];
  /** One of them in full: the list does not carry signals. */
  onRead: (id: number) => Promise<Connection | null>;
  /** To where the values appear. */
  onCatalog: () => void;
}

export function ModelForm({ editor, devices, onRead, onCatalog }: ModelFormProps) {
  const draft = editor.draft;
  const [tried, setTried] = useState(false);
  const [from, setFrom] = useState("");
  const [read, setRead] = useState<Connection | null>(null);
  // A late answer about a device that is no longer the chosen one is no answer.
  const chosen = read !== null && String(read.id) === from ? read : null;
  const problems = useMemo(() => (draft === null ? [] : problemsOf(draft)), [draft]);
  if (draft === null) return null;
  const { verdict, working } = editor;

  if (editor.activated !== null) {
    return (
      <div className="step">
        <p>
          <b>{draft.root} is starting</b> as version <code>{editor.activated}</code>. Its values are in the Data Catalog
          within a few seconds.
        </p>
        <div className="form__actions">
          <button type="button" className="form__publish" onClick={onCatalog}>See it in the Data Catalog</button>
          <button type="button" className="form__cancel" onClick={editor.close}>Close</button>
        </div>
      </div>
    );
  }

  const shown = tried ? problems : [];
  const available: CollectedTag[] = chosen === null ? [] : collectedTags(chosen);
  const held = new Set(draft.attributes.map((a) => a.raw_topic));
  const fresh = available.filter((t) => !held.has(t.rawTopic));
  const same = editor.base !== null && diff(editor.base, draft).same;
  const asked = verdict !== null && nextStep(verdict, false) === "ask";
  const setAttributes = (attributes: AttributeDraft[]) => editor.change({ ...draft, attributes });
  const go = (then: () => void) => {
    setTried(true);
    if (problems.length === 0) then();
  };

  return (
    <form
      className="form model"
      onSubmit={(e) => {
        e.preventDefault();
        go(() => editor.start(asked));
      }}
    >
      {/* Held still while it is being checked and stored: what is started has
          to be what is on the screen. */}
      <fieldset className="model__fields" disabled={working}>
        {editor.base === null ? (
          <Field label="Line" hint="Where it belongs: the plant, the area and the line, with / between them." problems={problemsAt(shown, "root")}>
            <input
              className="field__input"
              value={draft.root}
              onChange={(e) => editor.change(moveRoot(draft, spell(e.target.value)))}
              placeholder="plant-1/hall/line1"
            />
          </Field>
        ) : null}

        <div className="model__import">
          <div className="form__tags-head">
            <span>Signals</span>
          </div>
          {devices.length === 0 ? (
            <p className="browse__hint">There is no device to take signals from yet. Add one under <b>Devices</b> first.</p>
          ) : (
            <div className="browse__head">
              <select
                className="field__input"
                value={from}
                onChange={(e) => {
                  const id = e.target.value;
                  setFrom(id);
                  if (id !== "") void onRead(Number(id)).then(setRead);
                }}
                aria-label="Device to take signals from"
              >
                <option value="">Take them from a device…</option>
                {devices.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </select>
              {from !== "" ? (
                <button
                  type="button"
                  className="form__add"
                  disabled={fresh.length === 0}
                  onClick={() => setAttributes([...draft.attributes, ...attributesFrom(draft, fresh)])}
                >
                  {chosen === null ? "Reading…" : fresh.length === 0 ? "Nothing new to take" : `Take ${fresh.length} ${fresh.length === 1 ? "signal" : "signals"}`}
                </button>
              ) : null}
            </div>
          )}
          {chosen !== null && available.length === 0 ? (
            <p className="browse__hint">No signals have been chosen for {chosen.name}. Choose them under <b>Devices</b>.</p>
          ) : null}
          {problemsAt(shown, "attributes").map((m) => <p className="field__problem" key={m}>{m}</p>)}
        </div>

        {draft.attributes.length > 0 ? (
          <ul className="signals">
            <li className="signal__row signal__head" aria-hidden="true">
              <span>Machine</span><span>Name</span><span>Unit</span><span>Type</span><span />
            </li>
            {draft.attributes.map((a, i) => (
              <SignalRow
                key={i}
                root={draft.root}
                attribute={a}
                index={i}
                from={devices.find((c) => c.runtime === a.gateway && c.key === a.source)?.name ?? null}
                problems={shown}
                onChange={(next) => setAttributes(draft.attributes.map((x, j) => (j === i ? next : x)))}
                onRemove={() => setAttributes(draft.attributes.filter((_, j) => j !== i))}
              />
            ))}
          </ul>
        ) : null}
        <button type="button" className="link" onClick={() => setAttributes([...draft.attributes, blankAttribute(nextId(draft.attributes))])}>
          Add one by hand
        </button>
      </fieldset>

      <Comparison base={editor.base} draft={draft} />

      {verdict && !verdict.valid ? <Told title="This cannot run." lines={verdict.problems} /> : null}
      <Told
        title="Another line stands in the way, so nothing was started."
        lines={(verdict?.refusals ?? []).map((w) => w.message)}
      />
      <Told title="Check this before it starts." lines={(verdict?.warnings ?? []).map((w) => w.message)} />
      {editor.failure ? <Told title="It was not saved." lines={failureLines(editor.failure)} /> : null}
      {editor.stored ? (
        <p className="browse__hint" role="status">Saved as version <code>{editor.stored.revision}</code>. It is not running.</p>
      ) : null}

      <div className="form__actions">
        <button type="submit" className="form__publish" disabled={working || (same && editor.stored === null)}>
          {working ? "Working…" : asked ? "Start anyway" : editor.stored ? "Start" : "Save and start"}
        </button>
        {editor.stored === null ? (
          <button type="button" className="form__cancel" disabled={working || same} onClick={() => go(editor.keep)}>
            Save without starting
          </button>
        ) : null}
        <button type="button" className="form__cancel" onClick={editor.close}>{editor.stored ? "Close" : "Cancel"}</button>
        {tried && problems.length > 0 ? (
          <span className="form__count">{problems.length === 1 ? "1 thing to fix" : `${problems.length} things to fix`}</span>
        ) : same ? <span className="browse__hint">Nothing changed yet.</span> : null}
      </div>
    </form>
  );
}
