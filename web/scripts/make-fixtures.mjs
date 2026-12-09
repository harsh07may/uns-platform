// Builds the console's offline fixture from the repository's real model files
// and the real gateway config, so the screens show the actual rig rather than
// invented tags. Run: node scripts/make-fixtures.mjs
//
// This exists because the read API is not built yet. When it is, the console
// reads it and this fixture is only used by tests.

import { readFileSync, writeFileSync } from "node:fs";

const read = (p) => JSON.parse(readFileSync(new URL(p, import.meta.url), "utf8"));
const rig = read("../../testdata/models/rig.json");
const water = read("../../testdata/models/water-treatment.json");
const rigGw = read("../../deploy/rig-gateway-config.json");

// A plausible current value for an attribute, from its kind and transform. The
// console is being shown, not simulated, so these only have to be the right
// shape and in a believable range.
const seeded = (s) => {
  let h = 2166136261;
  for (const c of s) h = (Math.imul(h ^ c.charCodeAt(0), 16777619) >>> 0);
  return h / 4294967296;
};

function valueFor(a) {
  const r = seeded(a.path);
  const t = a.transform?.kind ?? "none";
  if (t === "enum_to_text") {
    const names = Object.values(a.transform.spec);
    return names[Math.floor(r * names.length)];
  }
  if (t === "bit_to_state") return r > 0.75 ? a.transform.spec.on : a.transform.spec.off;
  if (t === "scale") {
    const raw = 200 + Math.floor(r * 4800);
    const v = raw * a.transform.spec.factor + a.transform.spec.offset;
    return Math.round(v * 1000) / 1000;
  }
  switch (a.kind) {
    case "boolean": return r > 0.4;
    case "integer": return Math.floor(r * 400);
    case "real": return Math.round(r * 10000) / 100;
    default: return "ok";
  }
}

// One tag is deliberately stale and one bad, because a console whose every
// lamp is green has never shown anyone what a problem looks like.
const STALE = "demo/lab/assembly/line1/air_supply/state/pressure";
const BAD = "demo/plant/water/treatment1/ph/state/value";

function readingsOf(model) {
  return model.attributes.map((a, i) => {
    const quality = a.path === STALE ? "stale" : a.path === BAD ? "bad" : "good";
    const ageMs = quality === "stale" ? 94_000 : 300 + Math.floor(seeded(a.path) * 2400);
    return {
      path: a.path,
      value: quality === "bad" ? null : valueFor(a),
      unit: a.unit ?? null,
      quality,
      age_ms: ageMs,
      source: a.raw_topic,
      model: model.revision,
      seq: 1 + i * 3,
    };
  });
}

function sourcesOf(model, gwCfg) {
  const byPair = new Map();
  for (const a of model.attributes) {
    const key = `${a.gateway}/${a.source}`;
    if (!byPair.has(key)) byPair.set(key, { gateway: a.gateway, source: a.source, tags: [] });
    byPair.get(key).tags.push(a.raw_topic.split("/").slice(3).join("/"));
  }
  return [...byPair.values()].map(({ gateway, source, tags }) => {
    // A source's settings live in a nested object named after its protocol,
    // with `protocol` as the sibling discriminator, so the address is read
    // through the discriminator rather than off the source. Reading it from
    // the wrong place gives every source a blank address, which is how the
    // console shipped once.
    const configured = gwCfg?.sources?.find((s) => s.source_id === source);
    const settings = configured?.[configured.protocol];
    return {
      gateway_id: gateway,
      source_id: source,
      protocol: configured?.protocol ?? "opcua",
      address: settings?.endpoint ?? settings?.host ?? settings?.broker ?? `opc.tcp://${source}:4840`,
      connected: true,
      up_ms: 3_600_000 + Math.floor(seeded(source) * 7_200_000),
      tag_count: settings?.tags?.length ?? tags.length,
      config: configured ?? {
        source_id: source,
        protocol: "opcua",
        opcua: {
          endpoint: `opc.tcp://${source}:4840`,
          security_policy: "Basic256Sha256",
          security_mode: "SignAndEncrypt",
          tags,
        },
      },
    };
  });
}

const models = [
  { model: rig, gwCfg: rigGw },
  { model: water, gwCfg: null },
];

const allSources = models.flatMap(({ model, gwCfg }) => sourcesOf(model, gwCfg));
const byGateway = new Map();
for (const s of allSources) {
  if (!byGateway.has(s.gateway_id)) byGateway.set(s.gateway_id, []);
  byGateway.get(s.gateway_id).push(s);
}

const gateways = [...byGateway.entries()].map(([gateway_id, sources], i) => {
  // The second gateway has not adopted its newest configuration, so the
  // mismatch state is visible rather than theoretical.
  const desired = 7 + i;
  const reported = i === 1 ? desired - 1 : desired;
  return {
    gateway_id,
    health: {
      status: "online",
      age_ms: 4_000,
      version: "0.9.3",
      sources: Object.fromEntries(sources.map((s) => [s.source_id, { connected: s.connected, up_ms: s.up_ms }])),
      clock_skew_ms: i === 0 ? 12 : 240,
      config_revision: reported,
    },
    desired_revision: desired,
    reported_revision: reported,
    config_mismatch: desired !== reported,
    // Worded exactly as control::overview::mismatch_detail words it, so the
    // fixture and the real API produce the same sentence for the same state.
    mismatch_detail:
      desired !== reported ? [`Running revision ${reported}; revision ${desired} is waiting.`] : [],
    sources: sources.map(({ gateway_id: _g, ...rest }) => rest),
  };
});

// The states an attribute can take, from the model's own transform spec. Only
// the offline fixture uses this: it lets the history panel invent a band that
// moves between the states the model actually declares, rather than one flat
// segment of whatever value happens to be current. It is not part of the read
// API's shape -- when /v1/history answers, real stored states replace it.
function exampleStatesOf(model) {
  const out = {};
  for (const a of model.attributes) {
    const t = a.transform?.kind;
    if (t === "enum_to_text") out[a.path] = [...new Set(Object.values(a.transform.spec))];
    else if (t === "bit_to_state") out[a.path] = [a.transform.spec.off, a.transform.spec.on];
  }
  return out;
}

const out = {
  site: "plant-1",
  gateways,
  readings: models.flatMap(({ model }) => readingsOf(model)),
  models: models.map(({ model }) => ({
    revision: model.revision,
    root: model.root,
    attribute_count: model.attributes.length,
    rule_count: model.rules.length,
    events: [...new Set(model.rules.map((r) => r.event))],
  })),
  freshness: { historian_lag_s: 0.42 },
  example_states: Object.assign({}, ...models.map(({ model }) => exampleStatesOf(model))),
};

writeFileSync(
  new URL("../src/data/fixture.generated.ts", import.meta.url),
  `// GENERATED by scripts/make-fixtures.mjs from testdata/models/ and
// deploy/rig-gateway-config.json. Do not edit by hand.
// Times are carried as ages in milliseconds, not timestamps, and stamped at
// load by data/useOverview.ts. A fixture holding build-time timestamps shows
// every tag as however old the bundle is, which made a live console look
// frozen.
export const rawFixture = ${JSON.stringify(out, null, 2)} as const;
`,
);
console.log(
  `fixture: ${out.gateways.length} gateways, ${allSources.length} sources, ` +
    `${out.readings.length} readings, ${out.models.length} models, ` +
    `${Object.keys(out.example_states).length} enumerated tags`,
);
