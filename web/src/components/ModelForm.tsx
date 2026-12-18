import { useMemo, useState } from "react";
import { lines as failureLines, type Failure, type Warning } from "../data/client";
import type { ModelEditor, Verdict } from "../data/useModelEditor";
import {
  KINDS,
  TRANSFORMS,
  attributesFrom,
  blankAttribute,
  diff,
  nextId,
  problemsAt,
  problemsOf,
  toDocument,
  type AttributeDraft,
  type Draft,
  type Kind,
  type Problem,
  type TransformDraft,
  type TransformKind,
} from "../lib/modelDraft";
import { collectedTags, type CollectedTag } from "../lib/rawTopic";

/**
 * The model editor: tags in, a running line out.
 *
 * It draws. Every rule is in `lib/modelDraft`, every call in
 * `data/useModelEditor`, because the web test runner has no DOM and anything
 * written here cannot be reached by a test.
 *
 * The shape of the screen is the safety. Three buttons in one order --
 * **Check** asks without writing, **Save draft** writes something that
 * publishes nothing, **Activate** starts values flowing -- and activate is
 * offered only once a draft is stored, because the API can refuse an
 * activation on grounds no editor can check: another line already publishing
 * to a path this one claims.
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
      <Field label="Transform" problems={p("")}>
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
          <Field label="Factor" problems={p(".factor")}>
            <input
              className="field__input"
              value={t.factor}
              onChange={(e) => set({ factor: e.target.value })}
              placeholder="0.1"
            />
          </Field>
          <Field label="Offset" problems={p(".offset")}>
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
          <Field label="From" hint="named at both ends, so the model records what was converted">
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
          <Field label="When set">
            <input
              className="field__input"
              value={t.on}
              onChange={(e) => set({ on: e.target.value })}
              placeholder="open"
            />
          </Field>
          <Field label="When clear">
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
            <span>Codes</span>
            <button
              type="button"
              className="form__add"
              onClick={() => set({ codes: [...t.codes, { code: "", text: "" }] })}
            >
              Add code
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

function AttributeCard({
  attribute,
  index,
  problems,
  onChange,
  onRemove,
}: {
  attribute: AttributeDraft;
  index: number;
  problems: Problem[];
  onChange: (a: AttributeDraft) => void;
  onRemove: () => void;
}) {
  const at = `attributes.${index}`;
  const p = (name: string) => problemsAt(problems, `${at}.${name}`);
  const set = (over: Partial<AttributeDraft>) => onChange({ ...attribute, ...over });

  return (
    <fieldset className="model__attr">
      <legend className="form__legend">
        <code>{attribute.path.split("/").pop() || `Attribute ${index + 1}`}</code>
      </legend>
      <div className="form__grid">
        <Field
          label="Path"
          hint="where in the tree this publishes: <root>/<asset>/state/<name>"
          problems={p("path")}
          wide
        >
          <input
            className="field__input field__input--mono"
            value={attribute.path}
            onChange={(e) => set({ path: e.target.value })}
          />
        </Field>
        <Field
          label="Kind"
          hint="what the source reports, before any transform"
          problems={p("kind")}
        >
          <select
            className="field__input"
            value={attribute.kind}
            onChange={(e) => set({ kind: e.target.value as Kind })}
          >
            {KINDS.map(([id, label]) => (
              <option key={id} value={id}>
                {label}
              </option>
            ))}
          </select>
        </Field>
        <Field label="Unit" hint="of the published value, after the transform; blank for none">
          <input
            className="field__input"
            value={attribute.unit}
            onChange={(e) => set({ unit: e.target.value })}
            // A unit on a boolean or a piece of text is nonsense, and an
            // example in the box reads as a suggestion to put one there.
            placeholder={attribute.kind === "real" || attribute.kind === "integer" ? "bar" : ""}
          />
        </Field>
        <Field label="Id" hint="this model's own number for it" problems={p("id")}>
          <input
            className="field__input field__input--mono"
            value={attribute.id}
            onChange={(e) => set({ id: e.target.value })}
          />
        </Field>
      </div>

      <div className="form__grid">
        {/* Wide for the same reason as the path: a truncated raw topic is
            unreadable, and these differ in their last segment. */}
        <Field label="Raw topic" problems={p("raw_topic")} wide>
          <input
            className="field__input field__input--mono"
            value={attribute.raw_topic}
            onChange={(e) => set({ raw_topic: e.target.value })}
            placeholder="raw/gw1/plc1/ns=2;s=Press1.Temp"
          />
        </Field>
        <Field label="Gateway" problems={p("gateway")}>
          <input
            className="field__input field__input--mono"
            value={attribute.gateway}
            onChange={(e) => set({ gateway: e.target.value })}
          />
        </Field>
        <Field label="Source" problems={p("source")}>
          <input
            className="field__input field__input--mono"
            value={attribute.source}
            onChange={(e) => set({ source: e.target.value })}
          />
        </Field>
      </div>

      <TransformFields
        attribute={attribute}
        at={at}
        problems={problems}
        onChange={(transform) => set({ transform })}
      />

      <button type="button" className="form__remove-source" onClick={onRemove}>
        Remove this attribute
      </button>
    </fieldset>
  );
}

function Findings({ title, note, items }: { title: string; note: string; items: Warning[] }) {
  if (items.length === 0) return null;
  return (
    <p className="notice">
      <span className="notice__bar" aria-hidden="true" />
      <span>
        <b>{title}</b> {note}
        {items.map((w, i) => (
          <span className="notice__detail" key={i}>
            {w.message}
          </span>
        ))}
      </span>
    </p>
  );
}

function Comparison({ base, draft }: { base: Draft | null; draft: Draft }) {
  const d = useMemo(() => diff(base, draft), [base, draft]);
  if (base === null) return null;
  return (
    <div className="model__diff">
      <div className="form__tags-head">
        <span>Against {base.revision}</span>
      </div>
      {d.same ? (
        <p className="browse__hint">
          Nothing differs. Activating this would publish exactly what {base.revision} publishes now
          — which is also why it would be refused: every path this claims is a path that revision
          already holds.
        </p>
      ) : null}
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
            the last value stays retained on this topic until it is cleared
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
  /**
   * The gateway configurations the console has read, by gateway id. The
   * source of the tags this editor exists to turn into attributes.
   */
  configs: Record<string, unknown>;
  /** Ask for a gateway's configuration, if it has not been read yet. */
  onNeedConfig: (gatewayId: string) => void;
  /** Every gateway the broker retains anything for. */
  gateways: string[];
}

export function ModelForm({ editor, configs, onNeedConfig, gateways }: ModelFormProps) {
  const draft = editor.draft;
  const [tried, setTried] = useState(false);
  const [from, setFrom] = useState("");

  const problems = useMemo(() => (draft === null ? [] : problemsOf(draft)), [draft]);
  if (draft === null) return null;
  const shown = tried ? problems : [];

  const setAttribute = (i: number, a: AttributeDraft) =>
    editor.change({ ...draft, attributes: draft.attributes.map((x, j) => (j === i ? a : x)) });

  const chosen = from.length > 0 ? configs[from] : undefined;
  const available: CollectedTag[] = chosen === undefined ? [] : collectedTags(chosen);
  const held = new Set(draft.attributes.map((a) => a.raw_topic));
  const fresh = available.filter((t) => !held.has(t.rawTopic));

  const take = () => {
    // The suggested path and the id allocation are decisions with tests, in
    // the module; this only asks for them.
    const added = attributesFrom(draft, fresh);
    editor.change({ ...draft, attributes: [...draft.attributes, ...added] });
  };

  const document = toDocument(draft);
  const verdict: Verdict | null = editor.verdict;
  const storedThis = editor.stored !== null && editor.stored.revision === draft.revision.trim();

  return (
    <form
      className="form model"
      onSubmit={(e) => {
        e.preventDefault();
        setTried(true);
        if (problems.length > 0) return;
        editor.save(document);
      }}
    >
      <div className="form__grid">
        <Field
          label="Line"
          hint="the model's subtree of the UNS"
          problems={problemsAt(shown, "root")}
        >
          <input
            className="field__input field__input--mono"
            value={draft.root}
            onChange={(e) => editor.change({ ...draft, root: e.target.value })}
            placeholder="demo/lab/assembly/line1"
          />
        </Field>
        <Field
          label="Revision"
          hint={
            editor.base === null
              ? "identity and version at once; it is stamped on every value this model publishes"
              : `a new one — ${editor.base.revision} stays stored, and two revisions publishing to one topic is refused at boot`
          }
          problems={problemsAt(shown, "revision")}
        >
          <input
            className="field__input field__input--mono"
            value={draft.revision}
            onChange={(e) => editor.change({ ...draft, revision: e.target.value })}
            placeholder="line1-2026-12-18"
          />
        </Field>
      </div>

      <div className="model__import">
        <div className="form__tags-head">
          <span>Take the tags a gateway collects</span>
        </div>
        <div className="browse__head">
          <select
            className="field__input"
            value={from}
            onChange={(e) => {
              setFrom(e.target.value);
              if (e.target.value.length > 0 && configs[e.target.value] === undefined) {
                onNeedConfig(e.target.value);
              }
            }}
            aria-label="Gateway to take tags from"
          >
            <option value="">choose a gateway</option>
            {gateways.map((g) => (
              <option key={g} value={g}>
                {g}
              </option>
            ))}
          </select>
          <button type="button" className="form__add" disabled={fresh.length === 0} onClick={take}>
            {fresh.length === 0
              ? "Nothing new to take"
              : `Take ${fresh.length} ${fresh.length === 1 ? "tag" : "tags"}`}
          </button>
        </div>
        {from.length > 0 && chosen === undefined ? (
          <p className="browse__hint">Reading what {from} is configured to collect…</p>
        ) : null}
        {chosen !== undefined && available.length === 0 ? (
          <p className="browse__hint">
            {from} collects nothing this editor can enumerate. A source subscribed to a wildcard
            MQTT filter publishes whatever arrives, which no configuration can list — browse it from
            the Gateways tab and add the topics there.
          </p>
        ) : null}
        {available.length > 0 ? (
          <p className="browse__hint">
            A path is suggested for each; they are guesses at what the plant calls things, and every
            one is editable below. An OPC UA tag has no declared type in a configuration, so its
            kind starts at <b>Real</b> and is worth checking.
          </p>
        ) : null}
      </div>

      {problemsAt(shown, "attributes").map((m, i) => (
        <p className="field__problem" key={i}>
          {m}
        </p>
      ))}

      {draft.attributes.map((a, i) => (
        <AttributeCard
          key={i}
          attribute={a}
          index={i}
          problems={shown}
          onChange={(next) => setAttribute(i, next)}
          onRemove={() =>
            editor.change({ ...draft, attributes: draft.attributes.filter((_, j) => j !== i) })
          }
        />
      ))}

      <button
        type="button"
        className="form__add"
        onClick={() =>
          editor.change({
            ...draft,
            attributes: [...draft.attributes, blankAttribute(nextId(draft.attributes))],
          })
        }
      >
        Add an attribute
      </button>

      <Comparison base={editor.base} draft={draft} />

      {verdict && !verdict.valid ? (
        <p className="notice">
          <span className="notice__bar" aria-hidden="true" />
          <span>
            <b>The control API will not load this model.</b>
            {verdict.problems.map((l, i) => (
              <span className="notice__detail" key={i}>
                {l}
              </span>
            ))}
          </span>
        </p>
      ) : null}

      {verdict &&
      verdict.valid &&
      verdict.refusals.length === 0 &&
      verdict.warnings.length === 0 ? (
        <p className="browse__hint">
          Checked: the API would load this, and found nothing to warn about.
        </p>
      ) : null}

      <Findings
        title="Activating this would be refused."
        note="Another line already publishes to these paths. Nothing is wrong with the draft as a draft; it cannot become the active revision until they differ."
        items={verdict?.refusals ?? []}
      />
      <Findings
        title="Reachability warnings."
        note="Nothing here stops anything: these are tags this model addresses that no gateway is configured to collect, so the attribute would wait for readings."
        items={verdict?.warnings ?? []}
      />

      {editor.failure ? <Refusal failure={editor.failure} /> : null}

      {editor.stored ? (
        <p className="notice">
          <span className="notice__bar" aria-hidden="true" />
          <span>
            <b>
              {editor.stored.revision} is stored as {editor.stored.state}.
            </b>{" "}
            {editor.activated === null
              ? "A draft publishes nothing. Activating makes it the line's revision."
              : "The engine adopts models when it starts, so this runs at its next restart — the Lines tab says which revisions it has actually loaded."}
          </span>
        </p>
      ) : null}

      <div className="form__actions">
        <button
          type="button"
          className="form__add"
          disabled={editor.working}
          onClick={() => {
            setTried(true);
            if (problems.length === 0) editor.check(document);
          }}
        >
          {editor.working ? "Asking…" : "Check"}
        </button>
        <button type="submit" className="form__publish" disabled={editor.working}>
          {editor.working ? "Working…" : "Save draft"}
        </button>
        {storedThis && editor.activated === null ? (
          <button
            type="button"
            className="form__publish"
            disabled={editor.working || (verdict?.refusals.length ?? 0) > 0}
            onClick={() => editor.activate(draft.revision.trim())}
          >
            Activate {draft.revision.trim()}
          </button>
        ) : null}
        <button type="button" className="form__cancel" onClick={editor.close}>
          Close
        </button>
        {tried && problems.length > 0 ? (
          <span className="form__count">
            {problems.length === 1 ? "1 thing to fix" : `${problems.length} things to fix`}
          </span>
        ) : null}
      </div>
    </form>
  );
}

function Refusal({ failure }: { failure: Failure }) {
  return (
    <p className="notice">
      <span className="notice__bar" aria-hidden="true" />
      <span>
        <b>The control API refused this.</b>
        {failureLines(failure).map((l, i) => (
          <span className="notice__detail" key={i}>
            {l}
          </span>
        ))}
      </span>
    </p>
  );
}
