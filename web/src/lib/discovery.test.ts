import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { isCollectable, isFolder, readAnswer, sharedFilter, type Found } from "./discovery.ts";

function found(over: Partial<Found> & { address: string }): Found {
  return { name: over.address, hasChildren: false, readable: true, ...over };
}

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
});
