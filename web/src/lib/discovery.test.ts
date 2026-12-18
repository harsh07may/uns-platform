import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import {
  agreedType,
  browseLabel,
  cannotBrowse,
  isCollectable,
  isFolder,
  readAnswer,
  requestFor,
  sharedFilter,
  withNodes,
  withTopics,
  type Found,
} from "./discovery.ts";
import { blankSource, type SourceDraft } from "./gatewayDraft.ts";

function opcuaSource(): SourceDraft {
  const s = blankSource("plc1");
  return {
    ...s,
    opcua: { ...s.opcua, endpoint: "opc.tcp://plc.example:4840" },
  };
}

function mqttSource(): SourceDraft {
  const s = blankSource("line_feed");
  return {
    ...s,
    protocol: "mqtt",
    mqtt: { ...s.mqtt, broker: "mqtt://broker.example:1883" },
  };
}

function found(over: Partial<Found> & { address: string }): Found {
  return { name: over.address, hasChildren: false, readable: true, ...over };
}

describe("what a browse asks for", () => {
  it("sends the connection and not the collection settings", () => {
    const source = opcuaSource();
    const built = requestFor({
      ...source,
      opcua: {
        ...source.opcua,
        tags: ["ns=2;s=Already.Chosen"],
        sampling_interval_ms: "250",
        queue_size: "500",
      },
    });
    assert.ok("body" in built);
    const opcua = built.body.opcua as Record<string, unknown>;
    assert.deepEqual(Object.keys(opcua).sort(), ["endpoint", "security_mode", "security_policy"]);
    // The point: a device nobody has chosen tags on is exactly the device
    // worth browsing, so the request must not carry a source's tag list --
    // and the API refuses one that does.
    assert.equal("tags" in opcua, false);
    assert.equal("sampling_interval_ms" in opcua, false);
    assert.equal("queue_size" in opcua, false);
  });

  it("never addresses the browse itself", () => {
    const built = requestFor(opcuaSource());
    assert.ok("body" in built);
    // Both are the control API's to mint; a body that sets either is a 422.
    assert.equal("gateway_id" in built.body, false);
    assert.equal("correlation_id" in built.body, false);
  });

  it("carries the credentials only when they were given", () => {
    const bare = requestFor(opcuaSource());
    assert.ok("bare" in bare === false && "body" in bare);
    assert.equal("username" in (bare.body.opcua as object), false);

    const source = opcuaSource();
    const withUser = requestFor({
      ...source,
      opcua: { ...source.opcua, username: " operator ", password_env: " GW_PW " },
    });
    assert.ok("body" in withUser);
    const opcua = withUser.body.opcua as Record<string, unknown>;
    // Trimmed, because a pasted endpoint arrives with whitespace and
    // `" GW_PW "` names no environment variable the gateway will find.
    assert.equal(opcua.username, "operator");
    assert.equal(opcua.password_env, "GW_PW");
  });

  it("listens to everything when the source has no filter yet", () => {
    const built = requestFor(mqttSource());
    assert.ok("body" in built);
    assert.equal((built.body.mqtt as Record<string, unknown>).topic_filter, "#");
  });

  it("starts from the filter the source already has", () => {
    const source = mqttSource();
    const built = requestFor({
      ...source,
      mqtt: { ...source.mqtt, topic_filter: "plant/line1/#" },
    });
    assert.ok("body" in built);
    assert.equal((built.body.mqtt as Record<string, unknown>).topic_filter, "plant/line1/#");
  });

  it("passes a path through, and leaves it out when there is none", () => {
    const deeper = requestFor(opcuaSource(), " ns=2;s=Press1 ");
    assert.ok("body" in deeper);
    assert.equal(deeper.body.path, "ns=2;s=Press1");

    for (const blank of [undefined, "", "   "]) {
      const built = requestFor(opcuaSource(), blank);
      assert.ok("body" in built);
      assert.equal("path" in built.body, false, `${JSON.stringify(blank)} became a path`);
    }
  });

  it("says Modbus has nothing to browse, rather than offering to try", () => {
    const source = { ...blankSource("rtu1"), protocol: "modbus_tcp" as const };
    const built = requestFor(source);
    assert.ok("reason" in built);
    assert.match(built.reason, /register map/);
    assert.equal(cannotBrowse(source), built.reason);
    assert.equal(cannotBrowse(opcuaSource()), null);
    assert.equal(cannotBrowse(mqttSource()), null);
  });

  it("calls the two kinds of browse what they are", () => {
    // One opens a session and reads an address space; the other sits and
    // waits for messages. "Browse" for both would promise the wrong thing.
    assert.equal(browseLabel(opcuaSource()), "Browse");
    assert.equal(browseLabel(mqttSource()), "Listen for topics");
  });
});

describe("reading an answer", () => {
  it("keeps a refusal as an answer", () => {
    const answer = readAnswer({
      gateway_id: "gw1",
      correlation_id: "abcdef0123456789",
      source_id: "rtu1",
      protocol: "modbus_tcp",
      status: "refused",
      ts: "2026-12-18T09:15:00Z",
      nodes: [],
      error: "modbus_tcp has no discovery",
    });
    assert.equal(answer.status, "refused");
    assert.equal(answer.error, "modbus_tcp has no discovery");
    assert.deepEqual(answer.nodes, []);
  });

  it("reads a found node whole", () => {
    const answer = readAnswer({
      status: "ok",
      source_id: "plc1",
      protocol: "opcua",
      path: "ns=2;s=Press1",
      nodes: [
        {
          address: "ns=2;s=Press1.Temperature",
          name: "Temperature",
          has_children: false,
          readable: true,
          data_type: "Double",
        },
      ],
    });
    assert.equal(answer.path, "ns=2;s=Press1");
    assert.deepEqual(answer.nodes, [
      {
        address: "ns=2;s=Press1.Temperature",
        name: "Temperature",
        hasChildren: false,
        readable: true,
        dataType: "Double",
        sample: undefined,
        seen: undefined,
      },
    ]);
  });

  it("keeps an observed topic's sample and count", () => {
    const answer = readAnswer({
      status: "ok",
      source_id: "feed",
      protocol: "mqtt",
      nodes: [
        {
          address: "plant/line1/temp",
          name: "plant/line1/temp",
          has_children: false,
          readable: true,
          data_type: "Double",
          sample: "21.4",
          seen: 12,
        },
      ],
    });
    assert.equal(answer.nodes[0].sample, "21.4");
    assert.equal(answer.nodes[0].seen, 12);
  });

  it("drops a node with no address, and a type outside the vocabulary", () => {
    const answer = readAnswer({
      status: "ok",
      nodes: [
        { name: "nameless", has_children: false, readable: true },
        {
          address: "ns=2;i=7",
          name: "Odd",
          has_children: false,
          readable: true,
          data_type: "Guid",
        },
      ],
    });
    // An address is what goes into the configuration, so a node without one
    // cannot be chosen; a type this platform has no column for is better
    // shown as unknown than as a type the historian cannot store.
    assert.equal(answer.nodes.length, 1);
    assert.equal(answer.nodes[0].address, "ns=2;i=7");
    assert.equal(answer.nodes[0].dataType, undefined);
  });

  it("reads an unknown status as a failure rather than as success", () => {
    assert.equal(readAnswer({ status: "weird", nodes: [] }).status, "failed");
    assert.equal(readAnswer({}).status, "failed");
    assert.equal(readAnswer(null).status, "failed");
    assert.deepEqual(readAnswer(null).nodes, []);
  });

  it("carries the truncation flag", () => {
    assert.equal(readAnswer({ status: "ok", nodes: [], truncated: true }).truncated, true);
    assert.equal(readAnswer({ status: "ok", nodes: [] }).truncated, false);
  });

  it("separates a folder from a tag", () => {
    const folder = found({ address: "ns=2;s=Press1", hasChildren: true, readable: false });
    const tag = found({ address: "ns=2;s=Press1.Temp" });
    assert.equal(isFolder(folder), true);
    assert.equal(isCollectable(folder), false);
    assert.equal(isFolder(tag), false);
    assert.equal(isCollectable(tag), true);
    // A variable the server will not hand over is not collectable however the
    // configuration is written.
    assert.equal(isCollectable(found({ address: "ns=2;i=9", readable: false })), false);
  });
});

describe("choosing nodes", () => {
  it("appends, so a second browse does not discard the first", () => {
    const first = withNodes(opcuaSource(), ["ns=2;s=A"]);
    const second = withNodes(first, ["ns=2;s=B"]);
    assert.deepEqual(second.opcua.tags, ["ns=2;s=A", "ns=2;s=B"]);
  });

  it("drops the blank row the form starts with", () => {
    const source = opcuaSource();
    assert.deepEqual(source.opcua.tags, [""]);
    assert.deepEqual(withNodes(source, ["ns=2;s=A"]).opcua.tags, ["ns=2;s=A"]);
  });

  it("leaves a blank row when nothing was chosen", () => {
    // Otherwise the tag list renders with no inputs at all and a person who
    // closed the browse panel has nowhere to type.
    assert.deepEqual(withNodes(opcuaSource(), []).opcua.tags, [""]);
  });

  it("takes the same node id once", () => {
    // The gateway refuses a source carrying one twice, and from a list of
    // forty a person cannot see which they already took.
    const twice = withNodes(opcuaSource(), ["ns=2;s=A", "ns=2;s=A", " ns=2;s=A "]);
    assert.deepEqual(twice.opcua.tags, ["ns=2;s=A"]);
  });

  it("leaves everything else about the source alone", () => {
    const source = opcuaSource();
    const after = withNodes(source, ["ns=2;s=A"]);
    assert.equal(after.source_id, source.source_id);
    assert.equal(after.opcua.endpoint, source.opcua.endpoint);
    assert.equal(after.opcua.security_mode, source.opcua.security_mode);
  });
});

describe("choosing topics", () => {
  it("makes one topic its own filter", () => {
    assert.equal(sharedFilter(["plant/line1/temp"]), "plant/line1/temp");
  });

  it("shares the leading levels of several", () => {
    assert.equal(
      sharedFilter(["plant/line1/temp", "plant/line1/press", "plant/line1/state"]),
      "plant/line1/#",
    );
  });

  it("stops at the first level they disagree on", () => {
    assert.equal(sharedFilter(["plant/line1/temp", "plant/line2/temp"]), "plant/#");
  });

  it("refuses to infer a subscription to the whole broker", () => {
    // `#` would be the honest shared prefix of these, and subscribing a source
    // to an entire foreign broker is not a thing to arrive at by inference.
    assert.equal(sharedFilter(["plant/line1/temp", "warehouse/dock2/door"]), "");
    assert.equal(sharedFilter([]), "");
    assert.equal(sharedFilter(["", "  "]), "");
  });

  it("does not let a shorter topic widen the filter past itself", () => {
    // "plant/line1" and "plant/line1/temp" share two levels, but the first
    // topic has only two: `plant/line1/#` does not match it in MQTT, so the
    // shared prefix stops where the shorter topic ends.
    assert.equal(sharedFilter(["plant/line1", "plant/line1/temp"]), "plant/line1/#");
  });

  it("fills in the type only when the samples agreed on one", () => {
    const doubles = [
      found({ address: "plant/a", dataType: "Double" }),
      found({ address: "plant/b", dataType: "Double" }),
    ];
    assert.equal(agreedType(doubles), "Double");
    assert.equal(withTopics(mqttSource(), doubles).mqtt.type, "Double");

    const mixed = [
      found({ address: "plant/a", dataType: "Double" }),
      found({ address: "plant/b", dataType: "String" }),
    ];
    assert.equal(agreedType(mixed), undefined);
    // Left as it was: the gateway judged each sample on its own, and a
    // disagreement is for a person to look at.
    assert.equal(withTopics(mqttSource(), mixed).mqtt.type, "");

    assert.equal(agreedType([found({ address: "plant/a" })]), undefined);
    assert.equal(agreedType([]), undefined);
  });

  it("does not set a type on a raw_string source", () => {
    // `raw_string` takes the bytes as they are; anything but `String` there is
    // a document the API refuses.
    const source = mqttSource();
    const raw = { ...source, mqtt: { ...source.mqtt, payload: "raw_string" as const } };
    const after = withTopics(raw, [found({ address: "plant/a", dataType: "Double" })]);
    assert.equal(after.mqtt.type, "");
    assert.equal(after.mqtt.topic_filter, "plant/a");
  });

  it("changes nothing when no topic was chosen", () => {
    const source = mqttSource();
    assert.deepEqual(withTopics(source, []), source);
  });
});
