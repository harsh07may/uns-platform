import { useMemo, useState } from "react";
import type { Failure, Warning } from "../data/client";
import type { Discovery } from "../data/useDiscovery";
import { lines as failureLines } from "../data/client";
import {
  AREAS,
  BOUNDS,
  PAYLOADS,
  PROTOCOLS,
  blankModbusTag,
  blankSource,
  problemsAt,
  problemsOf,
  toDocument,
  typeForArea,
  typesFor,
  usesPointer,
  usesType,
  usesWordOrder,
  type Draft,
  type ModbusTagDraft,
  type NumericField,
  type Problem,
  type Protocol,
  type SourceDraft,
} from "../lib/gatewayDraft";
import { BrowsePanel } from "./BrowsePanel";

/** Everything the form needs that is not the draft itself. */
export interface FormProps {
  draft: Draft;
  onChange: (draft: Draft) => void;
  /** Editing an existing gateway: the id is what addresses the document. */
  idLocked: boolean;
  onSubmit: (document: Record<string, unknown>) => void;
  onCancel: () => void;
  sending: boolean;
  /** The API's refusal of the last attempt, if it refused one. */
  failure: Failure | null;
  /** Reachability findings on an accepted publish. Not errors. */
  warnings: Warning[];
  /**
   * Asking a gateway what a device has.
   *
   * Passed in rather than held here for the same reason the editor is: a
   * browse is a request, and this file is drawing. It is also one browse for
   * the whole form, because a browse opens a session on somebody's PLC and
   * four source cards must not become four sessions.
   */
  discovery: Discovery;
}

/** One labelled control, with whatever is wrong with it underneath. */
function Field({
  label,
  hint,
  problems,
  children,
}: {
  label: string;
  hint?: string;
  problems: string[];
  children: React.ReactNode;
}) {
  return (
    <label className={problems.length > 0 ? "field field--bad" : "field"}>
      <span className="field__label">{label}</span>
      {children}
      {hint !== undefined && problems.length === 0 ? (
        <span className="field__hint">{hint}</span>
      ) : null}
      {problems.map((p, i) => (
        <span className="field__problem" key={i}>
          {p}
        </span>
      ))}
    </label>
  );
}

/** A whole-number input whose bounds and placeholder come from the schema. */
function Number_({
  field,
  value,
  onChange,
  problems,
}: {
  field: NumericField;
  value: string;
  onChange: (v: string) => void;
  problems: string[];
}) {
  const bounds: { min: number; max?: number; fallback?: string } = BOUNDS[field];
  return (
    <>
      <input
        className="field__input"
        type="number"
        inputMode="numeric"
        min={bounds.min}
        max={bounds.max}
        value={value}
        onChange={(e) => onChange(e.target.value)}
      />
      {/* What the gateway does with it left out, said once. It was also the
          placeholder, which read as a value already filled in. */}
      {bounds.fallback !== undefined && problems.length === 0 ? (
        <span className="field__hint">left blank: {bounds.fallback}</span>
      ) : null}
    </>
  );
}

function OpcuaFields({
  source,
  at,
  problems,
  onChange,
}: {
  source: SourceDraft;
  at: string;
  problems: Problem[];
  onChange: (s: SourceDraft) => void;
}) {
  const o = source.opcua;
  const set = (over: Partial<typeof o>) => onChange({ ...source, opcua: { ...o, ...over } });
  const p = (name: string) => problemsAt(problems, `${at}.opcua.${name}`);
  const insecure = o.security_policy === "None" || o.security_mode === "None";

  return (
    <>
      <div className="form__grid">
        <Field label="Endpoint" problems={p("endpoint")}>
          <input
            className="field__input"
            value={o.endpoint}
            onChange={(e) => set({ endpoint: e.target.value })}
            placeholder="opc.tcp://plc.example:4840"
          />
        </Field>
        <Field label="Security policy" problems={p("security_policy")}>
          <select
            className="field__input"
            value={o.security_policy}
            onChange={(e) => set({ security_policy: e.target.value as typeof o.security_policy })}
          >
            <option value="Basic256Sha256">Basic256Sha256</option>
            <option value="None">None</option>
          </select>
        </Field>
        <Field label="Security mode" problems={p("security_mode")}>
          <select
            className="field__input"
            value={o.security_mode}
            onChange={(e) => set({ security_mode: e.target.value as typeof o.security_mode })}
          >
            <option value="SignAndEncrypt">SignAndEncrypt</option>
            <option value="None">None</option>
          </select>
        </Field>
        <Field label="User" hint="optional; read-only session" problems={p("username")}>
          <input
            className="field__input"
            value={o.username}
            onChange={(e) => set({ username: e.target.value })}
          />
        </Field>
        <Field
          label="Password from variable"
          hint="the name of an environment variable on the gateway, never the password"
          problems={p("password_env")}
        >
          <input
            className="field__input"
            value={o.password_env}
            onChange={(e) => set({ password_env: e.target.value })}
            placeholder="GW_OPCUA_PASSWORD"
          />
        </Field>
        <Field label="Sampling interval (ms)" problems={p("sampling_interval_ms")}>
          <Number_
            field="sampling_interval_ms"
            value={o.sampling_interval_ms}
            onChange={(v) => set({ sampling_interval_ms: v })}
            problems={p("sampling_interval_ms")}
          />
        </Field>
        <Field label="Queue size" problems={p("queue_size")}>
          <Number_
            field="queue_size"
            value={o.queue_size}
            onChange={(v) => set({ queue_size: v })}
            problems={p("queue_size")}
          />
        </Field>
      </div>

      {/* Said on the screen rather than refused: the gateway accepts it only
          when it was started with GW_ALLOW_INSECURE=1, so the form cannot know
          whether it is allowed -- but nobody should choose it without reading
          what it means. */}
      {insecure ? (
        <p className="form__warn">
          Unencrypted OPC UA. The gateway refuses this unless it was started with{" "}
          <code>GW_ALLOW_INSECURE=1</code>.
        </p>
      ) : null}

      <div className="form__tags">
        <div className="form__tags-head">
          <span>Node IDs</span>
          <button type="button" className="form__add" onClick={() => set({ tags: [...o.tags, ""] })}>
            Add node
          </button>
        </div>
        {problemsAt(problems, `${at}.opcua.tags`).map((m, i) => (
          <p className="field__problem" key={i}>
            {m}
          </p>
        ))}
        {o.tags.map((tag, i) => (
          <div className="form__tag" key={i}>
            <input
              className="field__input field__input--mono"
              value={tag}
              onChange={(e) => set({ tags: o.tags.map((t, j) => (j === i ? e.target.value : t)) })}
              placeholder="ns=2;s=Pump/Speed"
            />
            <button
              type="button"
              className="form__remove"
              aria-label={`Remove node ${i + 1}`}
              onClick={() => set({ tags: o.tags.filter((_, j) => j !== i) })}
            >
              ×
            </button>
          </div>
        ))}
      </div>
    </>
  );
}

function ModbusTagRow({
  tag,
  at,
  problems,
  onChange,
  onRemove,
}: {
  tag: ModbusTagDraft;
  at: string;
  problems: Problem[];
  onChange: (t: ModbusTagDraft) => void;
  onRemove: () => void;
}) {
  const p = (name: string) => problemsAt(problems, `${at}.${name}`);
  return (
    <tr>
      <td>
        <input
          className="field__input field__input--mono"
          value={tag.name}
          onChange={(e) => onChange({ ...tag, name: e.target.value })}
          placeholder="tank_level"
        />
        {p("name").map((m, i) => (
          <span className="field__problem" key={i}>
            {m}
          </span>
        ))}
      </td>
      <td>
        <select
          className="field__input"
          value={tag.area}
          onChange={(e) => {
            const area = e.target.value as ModbusTagDraft["area"];
            // The type follows the area: the bit areas carry only bool, and a
            // pair that disagrees is one of the problems the API reports.
            onChange({ ...tag, area, type: typeForArea(area, tag.type) });
          }}
        >
          {AREAS.map(([id, label]) => (
            <option key={id} value={id}>
              {label}
            </option>
          ))}
        </select>
      </td>
      <td>
        <input
          className="field__input"
          type="number"
          min={0}
          max={65535}
          value={tag.address}
          onChange={(e) => onChange({ ...tag, address: e.target.value })}
        />
        {p("address").map((m, i) => (
          <span className="field__problem" key={i}>
            {m}
          </span>
        ))}
      </td>
      <td>
        <select
          className="field__input"
          value={tag.type}
          onChange={(e) => onChange({ ...tag, type: e.target.value as ModbusTagDraft["type"] })}
        >
          {typesFor(tag.area).map((t) => (
            <option key={t} value={t}>
              {t}
            </option>
          ))}
        </select>
      </td>
      <td>
        {usesWordOrder(tag.type) ? (
          <select
            className="field__input"
            value={tag.word_order}
            onChange={(e) =>
              onChange({ ...tag, word_order: e.target.value as ModbusTagDraft["word_order"] })
            }
          >
            <option value="">big (left out)</option>
            <option value="big">big</option>
            <option value="little">little</option>
          </select>
        ) : (
          <span className="form__na">—</span>
        )}
      </td>
      <td>
        <button
          type="button"
          className="form__remove"
          aria-label={`Remove register ${tag.name || "unnamed"}`}
          onClick={onRemove}
        >
          ×
        </button>
      </td>
    </tr>
  );
}

function ModbusFields({
  source,
  at,
  problems,
  onChange,
}: {
  source: SourceDraft;
  at: string;
  problems: Problem[];
  onChange: (s: SourceDraft) => void;
}) {
  const m = source.modbus_tcp;
  const set = (over: Partial<typeof m>) => onChange({ ...source, modbus_tcp: { ...m, ...over } });
  const p = (name: string) => problemsAt(problems, `${at}.modbus_tcp.${name}`);

  return (
    <>
      <div className="form__grid">
        <Field label="Host" problems={p("host")}>
          <input
            className="field__input"
            value={m.host}
            onChange={(e) => set({ host: e.target.value })}
            placeholder="10.0.0.5"
          />
        </Field>
        <Field label="Port" problems={p("port")}>
          <Number_
            field="port"
            value={m.port}
            onChange={(v) => set({ port: v })}
            problems={p("port")}
          />
        </Field>
        <Field label="Unit id" problems={p("unit_id")}>
          <Number_
            field="unit_id"
            value={m.unit_id}
            onChange={(v) => set({ unit_id: v })}
            problems={p("unit_id")}
          />
        </Field>
        <Field label="Poll interval (ms)" problems={p("poll_interval_ms")}>
          <Number_
            field="poll_interval_ms"
            value={m.poll_interval_ms}
            onChange={(v) => set({ poll_interval_ms: v })}
            problems={p("poll_interval_ms")}
          />
        </Field>
        <Field label="Timeout (ms)" problems={p("timeout_ms")}>
          <Number_
            field="timeout_ms"
            value={m.timeout_ms}
            onChange={(v) => set({ timeout_ms: v })}
            problems={p("timeout_ms")}
          />
        </Field>
        <Field label="Registers per read" problems={p("max_registers_per_read")}>
          <Number_
            field="max_registers_per_read"
            value={m.max_registers_per_read}
            onChange={(v) => set({ max_registers_per_read: v })}
            problems={p("max_registers_per_read")}
          />
        </Field>
      </div>

      {/* Modbus carries nothing about meaning on the wire, so the person has
          to state every point. There is no browse to offer here and I7.3 will
          not add one: the protocol has no discovery at all. */}
      <p className="form__note">
        Modbus reports nothing on its own and carries no names or types on the wire. Every register
        has to come from the device's own map, and the poll interval is the only thing that decides
        how current a value can be.
      </p>

      <div className="form__tags">
        <div className="form__tags-head">
          <span>Registers</span>
          <button
            type="button"
            className="form__add"
            onClick={() => set({ tags: [...m.tags, blankModbusTag()] })}
          >
            Add register
          </button>
        </div>
        {p("tags").map((msg, i) => (
          <p className="field__problem" key={i}>
            {msg}
          </p>
        ))}
        {m.tags.length > 0 ? (
          <table className="form__table">
            <thead>
              <tr>
                <th>Name</th>
                <th>Area</th>
                <th>Address</th>
                <th>Type</th>
                <th>Word order</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {m.tags.map((tag, i) => (
                <ModbusTagRow
                  key={i}
                  tag={tag}
                  at={`${at}.modbus_tcp.tags.${i}`}
                  problems={problems}
                  onChange={(t) => set({ tags: m.tags.map((x, j) => (j === i ? t : x)) })}
                  onRemove={() => set({ tags: m.tags.filter((_, j) => j !== i) })}
                />
              ))}
            </tbody>
          </table>
        ) : null}
      </div>
    </>
  );
}

function MqttFields({
  source,
  at,
  problems,
  onChange,
}: {
  source: SourceDraft;
  at: string;
  problems: Problem[];
  onChange: (s: SourceDraft) => void;
}) {
  const m = source.mqtt;
  const set = (over: Partial<typeof m>) => onChange({ ...source, mqtt: { ...m, ...over } });
  const p = (name: string) => problemsAt(problems, `${at}.mqtt.${name}`);

  return (
    <div className="form__grid">
      <Field label="Broker" problems={p("broker")}>
        <input
          className="field__input"
          value={m.broker}
          onChange={(e) => set({ broker: e.target.value })}
          placeholder="mqtts://foreign.example:8883"
        />
      </Field>
      <Field
        label="Topic filter"
        hint="on the foreign broker; this platform's own raw/, _meta/ and config/ are refused"
        problems={p("topic_filter")}
      >
        <input
          className="field__input field__input--mono"
          value={m.topic_filter}
          onChange={(e) => set({ topic_filter: e.target.value })}
          placeholder="plant/+/temperature"
        />
      </Field>
      <Field label="Payload" problems={p("payload")}>
        <select
          className="field__input"
          value={m.payload}
          onChange={(e) => set({ payload: e.target.value as typeof m.payload })}
        >
          {PAYLOADS.map(([id, label]) => (
            <option key={id} value={id}>
              {label}
            </option>
          ))}
        </select>
      </Field>
      {usesPointer(m.payload) ? (
        <Field label="Pointer" hint="RFC 6901, e.g. /measurement/value" problems={p("pointer")}>
          <input
            className="field__input field__input--mono"
            value={m.pointer}
            onChange={(e) => set({ pointer: e.target.value })}
            placeholder="/value"
          />
        </Field>
      ) : null}
      {usesType(m.payload) ? (
        <Field
          label="Declared type"
          hint="what a message is checked against; a value that disagrees is published as null with quality bad, never coerced"
          problems={p("type")}
        >
          <select
            className="field__input"
            value={m.type}
            onChange={(e) => set({ type: e.target.value as typeof m.type })}
          >
            <option value="">choose one</option>
            <option value="Boolean">Boolean</option>
            <option value="Int64">Int64</option>
            <option value="Double">Double</option>
            <option value="String">String</option>
          </select>
        </Field>
      ) : null}
      <Field label="User" hint="optional" problems={p("username")}>
        <input
          className="field__input"
          value={m.username}
          onChange={(e) => set({ username: e.target.value })}
        />
      </Field>
      <Field
        label="Password from variable"
        hint="the name of an environment variable on the gateway, never the password"
        problems={p("password_env")}
      >
        <input
          className="field__input"
          value={m.password_env}
          onChange={(e) => set({ password_env: e.target.value })}
          placeholder="GW_MQTTIN_PASSWORD"
        />
      </Field>
    </div>
  );
}

function SourceCard({
  source,
  index,
  problems,
  onChange,
  onRemove,
  removable,
  gateway,
  discovery,
}: {
  source: SourceDraft;
  index: number;
  problems: Problem[];
  onChange: (s: SourceDraft) => void;
  onRemove: () => void;
  removable: boolean;
  gateway: string;
  discovery: Discovery;
}) {
  const at = `sources.${index}`;
  return (
    <fieldset className="form__source">
      <legend className="form__legend">Source {index + 1}</legend>
      <div className="form__grid">
        <Field
          label="Source id"
          hint="appears in every raw topic from this source; a-z, 0-9 and _"
          problems={problemsAt(problems, `${at}.source_id`)}
        >
          <input
            className="field__input field__input--mono"
            value={source.source_id}
            onChange={(e) => onChange({ ...source, source_id: e.target.value })}
            placeholder="plc_1"
          />
        </Field>
        <Field label="Protocol" problems={problemsAt(problems, `${at}.protocol`)}>
          <select
            className="field__input"
            value={source.protocol}
            onChange={(e) => onChange({ ...source, protocol: e.target.value as Protocol })}
          >
            {PROTOCOLS.map(([id, label]) => (
              <option key={id} value={id}>
                {label}
              </option>
            ))}
          </select>
        </Field>
      </div>

      {source.protocol === "opcua" ? (
        <OpcuaFields source={source} at={at} problems={problems} onChange={onChange} />
      ) : null}
      {source.protocol === "modbus_tcp" ? (
        <ModbusFields source={source} at={at} problems={problems} onChange={onChange} />
      ) : null}
      {source.protocol === "mqtt" ? (
        <MqttFields source={source} at={at} problems={problems} onChange={onChange} />
      ) : null}

      <BrowsePanel
        source={source}
        index={index}
        gateway={gateway}
        discovery={discovery}
        onChange={onChange}
      />

      {removable ? (
        <button type="button" className="form__remove-source" onClick={onRemove}>
          Remove this source
        </button>
      ) : null}
    </fieldset>
  );
}

/**
 * The gateway configuration editor.
 *
 * It holds no rules of its own. What may be typed, what is sent and what is
 * wrong all come from `lib/gatewayDraft`, which a test can reach; this file
 * draws them. The one thing it enforces structurally is the thing the schema
 * deliberately does not express: a source shows the fields of one protocol,
 * so a document carrying two settings blocks cannot be built here at all.
 */
export function GatewayForm({
  draft,
  onChange,
  idLocked,
  onSubmit,
  onCancel,
  sending,
  failure,
  warnings,
  discovery,
}: FormProps) {
  const problems = useMemo(() => problemsOf(draft), [draft]);
  // Held back until the first attempt: a form that reddens every field before
  // anything has been typed reads as broken rather than as empty.
  const [tried, setTried] = useState(false);
  const shown = tried ? problems : [];

  const setSource = (i: number, s: SourceDraft) =>
    onChange({ ...draft, sources: draft.sources.map((x, j) => (j === i ? s : x)) });

  return (
    <form
      className="form"
      onSubmit={(e) => {
        e.preventDefault();
        setTried(true);
        if (problems.length > 0) return;
        onSubmit(toDocument(draft));
      }}
    >
      <div className="form__grid">
        <Field
          label="Gateway id"
          hint={
            idLocked
              ? "the gateway's own id, set from its environment"
              : "must match GW_ID on the gateway; a-z, 0-9 and _"
          }
          problems={problemsAt(shown, "gateway_id")}
        >
          <input
            className="field__input field__input--mono"
            value={draft.gateway_id}
            readOnly={idLocked}
            onChange={(e) => onChange({ ...draft, gateway_id: e.target.value })}
            placeholder="line_one"
          />
        </Field>
        <Field
          label="Revision"
          hint="the next one this gateway will accept, from the API; a lower one is ignored in silence"
          problems={problemsAt(shown, "revision")}
        >
          <Number_
            field="revision"
            value={draft.revision}
            onChange={(v) => onChange({ ...draft, revision: v })}
            problems={problemsAt(shown, "revision")}
          />
        </Field>
      </div>

      {problemsAt(shown, "sources").map((m, i) => (
        <p className="field__problem" key={i}>
          {m}
        </p>
      ))}

      {draft.sources.map((source, i) => (
        <SourceCard
          key={i}
          source={source}
          index={i}
          problems={shown}
          onChange={(s) => setSource(i, s)}
          onRemove={() =>
            onChange({ ...draft, sources: draft.sources.filter((_, j) => j !== i) })
          }
          removable={draft.sources.length > 1}
          gateway={draft.gateway_id}
          discovery={discovery}
        />
      ))}

      <button
        type="button"
        className="form__add"
        onClick={() =>
          onChange({
            ...draft,
            sources: [...draft.sources, blankSource(`source_${draft.sources.length + 1}`)],
          })
        }
      >
        Add a source
      </button>

      {/* The API's refusal, as it wrote it. Its 422 problems carry no paths —
          `"endpoint" is a required property` does not say which source — which
          is why the checks above exist; anything that gets this far is
          something only the API knows. */}
      {failure ? (
        <p className="notice">
          <span className="notice__bar" aria-hidden="true" />
          <span>
            <b>The control API refused this configuration.</b>
            {failureLines(failure).map((l, i) => (
              <span className="notice__detail" key={i}>
                {l}
              </span>
            ))}
          </span>
        </p>
      ) : null}

      {warnings.length > 0 ? (
        <p className="notice">
          <span className="notice__bar" aria-hidden="true" />
          <span>
            <b>Published, with {warnings.length === 1 ? "one warning" : "warnings"}.</b> Nothing
            here stopped the publish: a model may be addressing tags this configuration does not
            collect.
            {warnings.map((w, i) => (
              <span className="notice__detail" key={i}>
                {w.message}
              </span>
            ))}
          </span>
        </p>
      ) : null}

      <div className="form__actions">
        <button type="submit" className="form__publish" disabled={sending}>
          {sending ? "Publishing…" : "Publish configuration"}
        </button>
        <button type="button" className="form__cancel" onClick={onCancel}>
          Cancel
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
