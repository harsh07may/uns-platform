import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import {
  addressBody,
  attributesFrom,
  blankAttribute,
  blankDraft,
  blankTransform,
  diff,
  fromDocument,
  nextId,
  problemsAt,
  problemsOf,
  readNumber,
  slug,
  suggestPath,
  toDocument,
  type AttributeDraft,
  type Draft,
} from "./modelDraft.ts";
import type { CollectedTag } from "./rawTopic.ts";

const ROOT = "demo/lab/area1";

function attribute(over: Partial<AttributeDraft> = {}): AttributeDraft {
  return {
    ...blankAttribute(1),
    path: `${ROOT}/press1/state/temperature`,
    raw_topic: "raw/gw1/plc1/ns=2;s=Press1.Temperature",
    gateway: "gw1",
    source: "plc1",
    kind: "real",
    ...over,
  };
}

function draft(over: Partial<Draft> = {}): Draft {
  return {
    ...blankDraft(ROOT, "area1-2026-12-18"),
    attributes: [attribute()],
    ...over,
  };
}

function tag(over: Partial<CollectedTag> & { address: string }): CollectedTag {
  return {
    gateway: "gw1",
    source: "plc1",
    protocol: "opcua",
    rawTopic: `raw/gw1/plc1/${over.address}`,
    kind: null,
    ...over,
  };
}

describe("suggesting a path", () => {
  it("strips the part of a node id that says where, not what", () => {
    assert.equal(addressBody("ns=2;s=Press1.Temperature"), "Press1.Temperature");
    assert.equal(addressBody("s=Press1"), "Press1");
    assert.equal(addressBody("ns=2;i=1037"), "1037");
    // An identifier may itself contain `=`, so the split is at the first `=`
    // after the namespace, not the last in the string.
    assert.equal(addressBody("ns=2;s=A=B"), "A=B");
    // A Modbus tag name and an MQTT topic are not node ids.
    assert.equal(addressBody("tank_level"), "tank_level");
    assert.equal(addressBody("plant/line1/temp"), "plant/line1/temp");
  });

  it("writes a name the way a path spells names", () => {
    assert.equal(slug("Temperature"), "temperature");
    assert.equal(slug("tankLevel"), "tank_level");
    assert.equal(slug("Press1"), "press1");
    assert.equal(slug("Transfer Pump 2"), "transfer_pump_2");
    assert.equal(slug("--weird--"), "weird");
    assert.equal(slug("!!!"), "");
  });

  it("makes an address with structure into an asset and a name", () => {
    assert.equal(
      suggestPath(ROOT, tag({ address: "ns=2;s=Press1.Temperature" })),
      `${ROOT}/press1/state/temperature`,
    );
    assert.equal(
      suggestPath(ROOT, tag({ address: "plant/line1/press1/temp", protocol: "mqtt" })),
      `${ROOT}/plant/line1/press1/state/temp`,
    );
  });

  it("puts an address with no structure under the source it came from", () => {
    // A Modbus tag is a bare name, and a source is the one grouping always
    // available. `<root>/state/tank_level` would have no asset at all.
    assert.equal(
      suggestPath(ROOT, tag({ address: "tank_level", source: "rtu1", protocol: "modbus_tcp" })),
      `${ROOT}/rtu1/state/tank_level`,
    );
  });

  it("always suggests a path the engine would accept", () => {
    const awkward = ["!!!", "ns=2;i=1037", "a", "A.B.C.D", "trailing."];
    for (const address of awkward) {
      const path = suggestPath(ROOT, tag({ address }));
      assert.ok(path.startsWith(`${ROOT}/`), `${address} -> ${path}`);
      const at = path.lastIndexOf("/state/");
      assert.ok(at >= 0 && at + "/state/".length < path.length, `${address} -> ${path}`);
    }
  });

  it("does not double the root's slash", () => {
    assert.equal(
      suggestPath("demo/lab/", tag({ address: "ns=2;s=Press1.Temp" })),
      "demo/lab/press1/state/temp",
    );
  });
});

describe("taking a gateway's tags", () => {
  it("makes one attribute per tag, with ids that do not collide", () => {
    const d = draft();
    const added = attributesFrom(d, [
      tag({ address: "ns=2;s=Press1.Pressure" }),
      tag({ address: "ns=2;s=Press1.Running" }),
    ]);
    assert.deepEqual(
      added.map((a) => [a.id, a.path]),
      [
        ["2", `${ROOT}/press1/state/pressure`],
        ["3", `${ROOT}/press1/state/running`],
      ],
    );
  });

  it("skips a tag the draft already derives from", () => {
    // A second click of "take these tags" must not double the model.
    const d = draft();
    const added = attributesFrom(d, [
      tag({ address: "ns=2;s=Press1.Temperature" }),
      tag({ address: "ns=2;s=Press1.Pressure" }),
    ]);
    assert.deepEqual(
      added.map((a) => a.raw_topic),
      ["raw/gw1/plc1/ns=2;s=Press1.Pressure"],
    );
  });

  it("takes a declared kind, and the fallback where there is none", () => {
    const d = { ...draft(), attributes: [] };
    const added = attributesFrom(
      d,
      [
        tag({ address: "level", kind: "real", protocol: "modbus_tcp" }),
        tag({ address: "ns=2;s=A.B" }),
      ],
      "text",
    );
    assert.deepEqual(
      added.map((a) => a.kind),
      ["real", "text"],
    );
  });

  it("carries the gateway and the source the tag came from", () => {
    const added = attributesFrom({ ...draft(), attributes: [] }, [
      tag({ address: "x", gateway: "gw_lab_1", source: "feed" }),
    ]);
    assert.equal(added[0].gateway, "gw_lab_1");
    assert.equal(added[0].source, "feed");
  });

  it("finds the lowest free id, not the next one up", () => {
    assert.equal(nextId([]), 1);
    assert.equal(nextId([blankAttribute(1), blankAttribute(3)]), 2);
    assert.equal(nextId([blankAttribute(1), blankAttribute(2)]), 3);
  });
});

describe("what gets sent", () => {
  it("sends a whole number id and a null unit", () => {
    const doc = toDocument(draft());
    const a = (doc.attributes as Record<string, unknown>[])[0];
    assert.equal(a.id, 1);
    // `null` says "no unit"; an absent field only says nothing was written.
    assert.equal(a.unit, null);
    assert.equal("transform" in a, false);
  });

  it("emits only the chosen transform's spec", () => {
    const t = { ...blankTransform(), kind: "scale" as const, factor: "0.1", offset: "-5" };
    // Fields of the other transforms are held in the draft so switching kinds
    // does not lose what was typed; none of them may reach the document.
    const held = { ...t, from: "mbar", to: "bar", bit: "3", on: "up", off: "down" };
    const doc = toDocument(draft({ attributes: [attribute({ transform: held })] }));
    const a = (doc.attributes as Record<string, unknown>[])[0];
    assert.deepEqual(a.transform, { kind: "scale", spec: { factor: 0.1, offset: -5 } });
  });

  it("writes a code map as the schema spells one", () => {
    const t = {
      ...blankTransform(),
      kind: "enum_to_text" as const,
      codes: [
        { code: "0", text: "idle" },
        { code: "1", text: "running" },
        { code: "  ", text: "dropped" },
      ],
    };
    const doc = toDocument(draft({ attributes: [attribute({ kind: "integer", transform: t })] }));
    const a = (doc.attributes as Record<string, unknown>[])[0];
    assert.deepEqual(a.transform, {
      kind: "enum_to_text",
      spec: { "0": "idle", "1": "running" },
    });
  });

  it("does not destroy what it cannot edit", () => {
    // A stored model may carry rules, kpis, shifts and a sealing fallback.
    // This editor has no screen for them, and an editor that dropped them on
    // save would silently delete a line's event rules the first time somebody
    // renamed an attribute.
    const stored = {
      revision: "r1",
      root: ROOT,
      attributes: [
        {
          id: 1,
          path: `${ROOT}/press1/state/mode`,
          raw_topic: "raw/gw1/plc1/ns=2;s=Press1.Mode",
          gateway: "gw1",
          source: "plc1",
          kind: "integer",
          unit: null,
        },
      ],
      rules: [{ id: 1, attr: 1, kind: "changed_to", event: "started" }],
      kpis: [{ id: 1, path: `${ROOT}/press1/kpi/count`, kind: "count", inputs: [] }],
      shifts: { tz: "Europe/Lisbon", starts: ["06:00"] },
      sealing_fallback_s: 90,
    };
    const back = toDocument(fromDocument(stored));
    assert.deepEqual(back.rules, stored.rules);
    assert.deepEqual(back.kpis, stored.kpis);
    assert.deepEqual(back.shifts, stored.shifts);
    assert.equal(back.sealing_fallback_s, 90);
  });

  it("round-trips an attribute and every transform", () => {
    const transforms: unknown[] = [
      undefined,
      { kind: "scale", spec: { factor: 2.5, offset: 0 } },
      { kind: "unit", spec: { from: "mbar", to: "bar" } },
      { kind: "enum_to_text", spec: { "0": "idle", "-1": "fault" } },
      { kind: "bit_to_state", spec: { bit: 3, on: "open", off: "shut" } },
    ];
    for (const transform of transforms) {
      const a: Record<string, unknown> = {
        id: 4,
        path: `${ROOT}/press1/state/mode`,
        raw_topic: "raw/gw1/plc1/ns=2;s=Press1.Mode",
        gateway: "gw1",
        source: "plc1",
        kind: "integer",
        unit: "bar",
      };
      if (transform !== undefined) a.transform = transform;
      const stored = { revision: "r1", root: ROOT, attributes: [a] };
      const back = toDocument(fromDocument(stored));
      assert.deepEqual(back.attributes, [a], JSON.stringify(transform));
    }
  });

  it("reads a number the way a form yields one", () => {
    assert.equal(readNumber("0.1"), 0.1);
    assert.equal(readNumber(" -5 "), -5);
    assert.equal(readNumber("1e3"), 1000);
    assert.equal(readNumber(".5"), 0.5);
    // `Number("")` is 0 and `Number("abc")` is NaN; neither is a factor.
    assert.equal(readNumber(""), null);
    assert.equal(readNumber("abc"), null);
    assert.equal(readNumber("1,5"), null);
  });

  it("survives a document that is not a model", () => {
    assert.deepEqual(fromDocument(null), { revision: "", root: "", attributes: [], carried: {} });
    assert.deepEqual(fromDocument({ attributes: "no" }).attributes, []);
    assert.equal(fromDocument({ attributes: [{ kind: "colour" }] }).attributes[0].kind, "real");
  });
});

describe("what is wrong with it", () => {
  const of = (d: Draft, field: string) => problemsAt(problemsOf(d), field);

  it("accepts a draft the engine would accept", () => {
    assert.deepEqual(problemsOf(draft()), []);
  });

  it("requires a revision, which is the model's identity", () => {
    assert.equal(of(draft({ revision: "  " }), "revision").length, 1);
  });

  it("refuses a root with a leading or trailing slash", () => {
    assert.equal(of(draft({ root: "/demo" }), "root").length, 1);
    assert.equal(of(draft({ root: "demo/" }), "root").length, 1);
    assert.equal(of(draft({ root: "" }), "root").length, 1);
  });

  it("refuses a model that publishes nothing", () => {
    assert.equal(of(draft({ attributes: [] }), "attributes").length, 1);
  });

  it("refuses a path outside the root", () => {
    const d = draft({ attributes: [attribute({ path: "other/line/state/temp" })] });
    assert.match(of(d, "attributes.0.path")[0], /not under the root/);
  });

  it("requires the /state/ segment and a name after it", () => {
    for (const path of [`${ROOT}/press1/temperature`, `${ROOT}/press1/state/`]) {
      const d = draft({ attributes: [attribute({ path })] });
      assert.ok(
        of(d, "attributes.0.path").some((m) => m.includes("/state/")),
        path,
      );
    }
  });

  it("refuses two attributes on one path", () => {
    // Two values fighting over one retained topic: whichever published last
    // wins, and a subscriber cannot tell which tag it is reading.
    const d = draft({
      attributes: [
        attribute({ id: "1" }),
        attribute({ id: "2", raw_topic: "raw/gw1/plc1/ns=2;s=Other" }),
      ],
    });
    assert.match(of(d, "attributes.1.path")[0], /already publishes/);
  });

  it("refuses two attributes from one raw topic", () => {
    const d = draft({
      attributes: [
        attribute({ id: "1" }),
        attribute({ id: "2", path: `${ROOT}/press1/state/other` }),
      ],
    });
    assert.match(of(d, "attributes.1.raw_topic")[0], /already derived/);
  });

  it("refuses a repeated id", () => {
    const d = draft({
      attributes: [
        attribute({ id: "1" }),
        attribute({
          id: "1",
          path: `${ROOT}/press1/state/other`,
          raw_topic: "raw/gw1/plc1/ns=2;s=Other",
        }),
      ],
    });
    assert.match(of(d, "attributes.1.id")[0], /more than once/);
  });

  it("refuses a raw topic that disagrees with its gateway and source", () => {
    // The gateway and source fields are what staleness is marked against, so
    // a mismatch marks the wrong attributes stale.
    const d = draft({ attributes: [attribute({ raw_topic: "raw/other/plc1/ns=2;s=X" })] });
    assert.match(of(d, "attributes.0.raw_topic")[0], /must begin raw\/gw1\/plc1\//);
  });

  it("holds gateway and source to the gateway-config pattern", () => {
    // A gateway cannot be configured under an id that schema refuses, so a
    // model naming one would wait for readings for ever.
    const d = draft({
      attributes: [attribute({ gateway: "gw-1", raw_topic: "raw/gw-1/plc1/ns=2;s=X" })],
    });
    assert.deepEqual(of(d, "attributes.0.gateway"), ["only a-z, 0-9 and _"]);
  });

  it("refuses a transform that cannot apply to its kind", () => {
    const cases: [string, Parameters<typeof attribute>[0]][] = [
      [
        "scale on text",
        {
          kind: "text",
          transform: { ...blankTransform(), kind: "scale", factor: "1", offset: "0" },
        },
      ],
      [
        "unit on boolean",
        { kind: "boolean", transform: { ...blankTransform(), kind: "unit", from: "a", to: "b" } },
      ],
      [
        "codes on real",
        {
          kind: "real",
          transform: {
            ...blankTransform(),
            kind: "enum_to_text",
            codes: [{ code: "0", text: "x" }],
          },
        },
      ],
      [
        "bit on real",
        {
          kind: "real",
          transform: { ...blankTransform(), kind: "bit_to_state", bit: "0", on: "a", off: "b" },
        },
      ],
    ];
    for (const [why, over] of cases) {
      const d = draft({ attributes: [attribute(over)] });
      assert.ok(of(d, "attributes.0.transform").length > 0, why);
    }
  });

  it("refuses a scale with a factor that is not a number", () => {
    const d = draft({
      attributes: [
        attribute({ transform: { ...blankTransform(), kind: "scale", factor: "", offset: "0" } }),
      ],
    });
    assert.equal(of(d, "attributes.0.transform.factor").length, 1);
    assert.equal(of(d, "attributes.0.transform.offset").length, 0);
  });

  it("refuses a code map with nothing in it, or a code mapped twice", () => {
    const empty = {
      ...blankTransform(),
      kind: "enum_to_text" as const,
      codes: [{ code: "", text: "" }],
    };
    const d = draft({ attributes: [attribute({ kind: "integer", transform: empty })] });
    assert.match(of(d, "attributes.0.transform")[0], /no codes/);

    const twice = {
      ...blankTransform(),
      kind: "enum_to_text" as const,
      codes: [
        { code: "1", text: "a" },
        { code: "1", text: "b" },
      ],
    };
    const dup = draft({ attributes: [attribute({ kind: "integer", transform: twice })] });
    // A duplicated key loses one mapping silently on the way to JSON.
    assert.match(of(dup, "attributes.0.transform.codes.1")[0], /mapped twice/);
  });

  it("holds a bit to the range a word has", () => {
    for (const bit of ["", "-1", "64", "x"]) {
      const t = { ...blankTransform(), kind: "bit_to_state" as const, bit, on: "a", off: "b" };
      const d = draft({ attributes: [attribute({ kind: "integer", transform: t })] });
      assert.equal(of(d, "attributes.0.transform.bit").length, 1, bit);
    }
    const ok = { ...blankTransform(), kind: "bit_to_state" as const, bit: "63", on: "a", off: "b" };
    const d = draft({ attributes: [attribute({ kind: "integer", transform: ok })] });
    assert.deepEqual(of(d, "attributes.0.transform.bit"), []);
  });
});

describe("the draft against what it would replace", () => {
  const stored = draft({
    attributes: [
      attribute({ id: "1" }),
      attribute({
        id: "2",
        path: `${ROOT}/press1/state/pressure`,
        raw_topic: "raw/gw1/plc1/ns=2;s=Press1.Pressure",
        unit: "bar",
      }),
    ],
  });

  it("calls an unchanged draft unchanged", () => {
    const d = diff(stored, stored);
    assert.equal(d.same, true);
    assert.deepEqual([d.added, d.removed, d.changed], [[], [], []]);
  });

  it("names a path that appears and a path that goes", () => {
    const after = draft({
      attributes: [
        stored.attributes[0],
        attribute({
          id: "3",
          path: `${ROOT}/press1/state/speed`,
          raw_topic: "raw/gw1/plc1/ns=2;s=Press1.Speed",
        }),
      ],
    });
    const d = diff(stored, after);
    assert.deepEqual(
      d.added.map((c) => c.path),
      [`${ROOT}/press1/state/speed`],
    );
    assert.deepEqual(
      d.removed.map((c) => c.path),
      [`${ROOT}/press1/state/pressure`],
    );
    assert.equal(d.same, false);
  });

  it("ignores a renumbered id and reports a changed unit", () => {
    // An attribute whose id moved publishes to the same topic and changes
    // nothing a subscriber can see; one whose unit moved changes every
    // message. Only the second is worth showing before an activation.
    const after = draft({
      attributes: [
        attribute({ id: "9" }),
        attribute({
          id: "8",
          path: `${ROOT}/press1/state/pressure`,
          raw_topic: "raw/gw1/plc1/ns=2;s=Press1.Pressure",
          unit: "mbar",
        }),
      ],
    });
    const d = diff(stored, after);
    assert.deepEqual([d.added, d.removed], [[], []]);
    assert.deepEqual(
      d.changed.map((c) => [c.path, c.fields]),
      [[`${ROOT}/press1/state/pressure`, ["unit"]]],
    );
  });

  it("reports every field that moved", () => {
    const after = draft({
      attributes: [
        attribute({
          kind: "integer",
          unit: "C",
          transform: {
            ...blankTransform(),
            kind: "enum_to_text",
            codes: [{ code: "0", text: "x" }],
          },
        }),
        stored.attributes[1],
      ],
    });
    const d = diff(stored, after);
    assert.deepEqual(d.changed[0].fields, ["kind", "unit", "transform"]);
  });

  it("treats a first draft as all new", () => {
    const d = diff(null, stored);
    assert.equal(d.added.length, 2);
    assert.equal(d.same, false);
  });
});

it("a signal's own name and unit are what a line starts from", () => {
  const [a] = attributesFrom(blankDraft("plant/hall/line1"), [
    tag({ address: "ns=2;s=Press1.DB4_W10", name: "Oil temperature", unit: "°C" }),
  ]);
  assert.equal(a.path, "plant/hall/line1/press1/state/oil_temperature");
  assert.equal(a.unit, "°C");
  // Not renamed: the device's own name is its address, already in the path.
  const [b] = attributesFrom(blankDraft("p/l"), [tag({ address: "ns=2;s=AirSupply.PressureMbar", name: "AirSupply.PressureMbar" })]);
  assert.equal(b.path, "p/l/air_supply/state/pressure_mbar");
});
