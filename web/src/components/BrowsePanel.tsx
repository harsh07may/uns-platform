import { useState } from "react";
import { lines as failureLines } from "../data/client";
import type { Discovery } from "../data/useDiscovery";
import {
  agreedType,
  browseLabel,
  cannotBrowse,
  isCollectable,
  isFolder,
  sharedFilter,
  withNodes,
  withTopics,
  type Found,
} from "../lib/discovery";
import type { SourceDraft } from "../lib/gatewayDraft";

/**
 * Asking a device what it has, and taking what it answers into the form.
 *
 * It draws; it decides nothing. What a browse asks for, what an answer means
 * and what choosing a node does are all in `lib/discovery`, which a test can
 * reach without a DOM.
 *
 * Two things are deliberate here. A **refusal is shown as an answer**, not as
 * an error: Modbus has no discovery, and a red box saying "browse failed"
 * would be a lie about a device that is working. And a browse **never writes
 * to the form on its own** -- nodes are chosen and added, because a browse of
 * 200 tags is a list to pick from, not a configuration.
 */
export function BrowsePanel({
  source,
  index,
  gateway,
  discovery,
  onChange,
}: {
  source: SourceDraft;
  index: number;
  gateway: string;
  discovery: Discovery;
  onChange: (s: SourceDraft) => void;
}) {
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  // This source's browse, and only while it is still about this source. The
  // protocol can be changed while a panel is open, and an OPC UA address space
  // shown under an MQTT source would offer node ids as topics.
  const open = discovery.browse;
  const browse =
    open !== null &&
    open.index === index &&
    (open.answer === null || open.answer.protocol === source.protocol)
      ? open
      : null;
  const unbrowsable = cannotBrowse(source);

  // Whether the browse is even worth offering. A browse with no endpoint
  // would be refused by the API for a field the person can see is empty.
  const addressed =
    source.protocol === "opcua"
      ? source.opcua.endpoint.trim().length > 0
      : source.mqtt.broker.trim().length > 0;

  const pick = (address: string) => {
    setChosen((c) => {
      const next = new Set(c);
      if (next.has(address)) next.delete(address);
      else next.add(address);
      return next;
    });
  };

  const nodes = browse?.answer?.nodes ?? [];
  const picked = nodes.filter((n) => chosen.has(n.address));

  const take = () => {
    if (picked.length === 0) return;
    onChange(
      source.protocol === "opcua"
        ? withNodes(
            source,
            picked.map((n) => n.address),
          )
        : withTopics(source, picked),
    );
    setChosen(new Set());
  };

  if (unbrowsable !== null) {
    return (
      <p className="browse__note">
        <span className="notice__bar" aria-hidden="true" />
        <span>{unbrowsable}</span>
      </p>
    );
  }

  return (
    <div className="browse">
      <div className="browse__head">
        <button
          type="button"
          className="form__add"
          disabled={!addressed || gateway.trim().length === 0 || browse?.running === true}
          onClick={() => discovery.start(index, gateway, source)}
        >
          {browse?.running === true ? "Asking…" : browseLabel(source)}
        </button>
        {!addressed ? (
          <span className="browse__hint">
            {source.protocol === "opcua"
              ? "Fill in the endpoint first."
              : "Fill in the broker URL first."}
          </span>
        ) : null}
        {addressed && gateway.trim().length === 0 ? (
          <span className="browse__hint">
            The gateway id is what is asked; fill it in above first.
          </span>
        ) : null}
        {browse !== null ? (
          <button type="button" className="form__cancel" onClick={discovery.close}>
            Close
          </button>
        ) : null}
      </div>

      {source.protocol === "mqtt" && browse === null ? (
        <p className="browse__hint">
          The gateway subscribes for a few seconds and reports the topics that carried a message in
          that window. A topic that is silent will not appear.
        </p>
      ) : null}

      {browse !== null && browse.trail.length > 0 ? (
        <div className="browse__trail">
          <button
            type="button"
            className="browse__up"
            onClick={() => discovery.back(gateway, source)}
          >
            ↑ Back
          </button>
          <code className="browse__path">{browse.trail[browse.trail.length - 1]}</code>
        </div>
      ) : null}

      {browse?.failure ? (
        <p className="notice">
          <span className="notice__bar" aria-hidden="true" />
          <span>
            <b>
              {browse.failure.status === 504
                ? "The gateway did not answer."
                : "The browse was refused."}
            </b>
            {failureLines(browse.failure).map((l, i) => (
              <span className="notice__detail" key={i}>
                {l}
              </span>
            ))}
          </span>
        </p>
      ) : null}

      {/* A refusal from the gateway is an answer: it dialled nothing and said
          why. `failed` is the other thing -- it tried and could not. */}
      {browse?.answer && browse.answer.status !== "ok" ? (
        <p className="notice">
          <span className="notice__bar" aria-hidden="true" />
          <span>
            <b>
              {browse.answer.status === "refused"
                ? "The gateway did not do this."
                : "The gateway could not read this device."}
            </b>
            <span className="notice__detail">
              {browse.answer.error ?? "It gave no reason, which is itself worth reporting."}
            </span>
          </span>
        </p>
      ) : null}

      {browse?.answer && browse.answer.status === "ok" ? (
        <>
          {nodes.length === 0 ? (
            <p className="browse__hint">
              {source.protocol === "mqtt"
                ? "No topic carried a message during the window. The broker is reachable; nothing was published."
                : "Nothing here. The folder is empty, or this session may not read its contents."}
            </p>
          ) : null}

          {browse.answer.truncated ? (
            <p className="browse__hint">
              Stopped at the gateway's limit, so this is not the whole list. Browse a folder further
              in to narrow it.
            </p>
          ) : null}

          {nodes.length > 0 ? (
            <table className="browse__table">
              <thead>
                <tr>
                  <th />
                  <th>{source.protocol === "mqtt" ? "Topic" : "Name"}</th>
                  <th>Type</th>
                  {source.protocol === "mqtt" ? <th>Sample</th> : null}
                  {source.protocol === "mqtt" ? <th>Seen</th> : null}
                  {source.protocol === "opcua" ? <th /> : null}
                </tr>
              </thead>
              <tbody>
                {nodes.map((node) => (
                  <Row
                    key={node.address}
                    node={node}
                    protocol={source.protocol}
                    chosen={chosen.has(node.address)}
                    onPick={() => pick(node.address)}
                    onInto={() => discovery.into(gateway, source, node.address)}
                  />
                ))}
              </tbody>
            </table>
          ) : null}

          {picked.length > 0 ? (
            <div className="browse__take">
              <button type="button" className="form__publish" onClick={take}>
                {source.protocol === "mqtt"
                  ? `Use ${picked.length === 1 ? "this topic" : `these ${picked.length} topics`}`
                  : `Add ${picked.length === 1 ? "this tag" : `these ${picked.length} tags`}`}
              </button>
              {source.protocol === "mqtt" ? (
                <span className="browse__hint">
                  The filter becomes <code>{sharedFilter(picked.map((n) => n.address))}</code>
                  {picked.length > 1
                    ? ", which also matches topics not listed here — one source collects one filter."
                    : "."}
                  {/* The declared type is what a message is checked against,
                      so a guess is worse than nothing: a wrong one publishes
                      every message as null with quality bad. */}
                  {picked.length > 1 && agreedType(picked) === undefined
                    ? " The samples did not agree on one type, so the declared type is left for you."
                    : ""}
                </span>
              ) : null}
            </div>
          ) : null}
        </>
      ) : null}
    </div>
  );
}

function Row({
  node,
  protocol,
  chosen,
  onPick,
  onInto,
}: {
  node: Found;
  protocol: SourceDraft["protocol"];
  chosen: boolean;
  onPick: () => void;
  onInto: () => void;
}) {
  const collectable = isCollectable(node);
  return (
    <tr className={chosen ? "browse__row browse__row--chosen" : "browse__row"}>
      <td>
        <input
          type="checkbox"
          checked={chosen}
          disabled={!collectable}
          onChange={onPick}
          aria-label={`Choose ${node.address}`}
        />
      </td>
      <td>
        <span className="browse__name">{node.name}</span>
        {/* An MQTT topic is its own name, so printing it twice is noise. An
            OPC UA node's display name is not its node id, and the node id is
            what goes into the configuration -- two nodes in one folder can
            display the same name. */}
        {node.address === node.name ? null : (
          <code className="browse__address">{node.address}</code>
        )}
        {collectable ? null : (
          <span className="browse__why">
            not readable — the server reports this node as one it will not hand over
          </span>
        )}
      </td>
      <td>
        {node.dataType ?? (
          // Said rather than left blank: an unnamed type is one this platform
          // cannot store, so collecting it is a decision, not an oversight.
          <span className="form__na" title="not a type this platform stores">
            —
          </span>
        )}
      </td>
      {protocol === "mqtt" ? (
        <td>
          <code className="browse__sample">{node.sample ?? ""}</code>
        </td>
      ) : null}
      {protocol === "mqtt" ? <td className="browse__seen">{node.seen ?? ""}</td> : null}
      {protocol === "opcua" ? (
        <td>
          {isFolder(node) ? (
            <button type="button" className="browse__into" onClick={onInto}>
              Open →
            </button>
          ) : null}
        </td>
      ) : null}
    </tr>
  );
}
