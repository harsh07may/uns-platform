# Competitive Landscape

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30
**Evidence:** `docs/research/uns-domain-and-ecosystem.md` §3–4. Vendor capability detail and source
quality live there; this document is the analysis and its consequences for us.

---

## 1. How the market is structured

LNS Research's framing after ProveIt! 2026 is the most useful available, because it sorts vendors by
*incentive* rather than by feature list (F-22):

| Category | Who | Incentive | Our relationship |
| --- | --- | --- | --- |
| **Pureplay industrial DataOps** | Flow Software, FlowFuse, HighByte, HiveMQ, Litmus, MaestroHub, Thred, N3uron, Cybus, i-flow, ThinkIQ | A neutral data layer with no preference for where data ends up. Wins by being the best integration-agnostic middle. | **Direct competitors.** This is our category. |
| **DataOps inside a larger platform** | MachineMetrics, Fuuz, AVEVA, Siemens, Rockwell, PTC/ThingWorx (now Velotic) | DataOps exists to feed their own applications. Claims openness; historically prefers to be the hub, not a spoke. | **Competitors on the deal, allies on the architecture.** We are a better spoke than they are. |
| **Application providers** | Tulip, MaintainX, Inductive Automation (Ignition) | Consume DataOps to power their apps. Value is in the application, not the plumbing. | **Channel and integration targets, not competitors.** Their estates are our deployment targets. |
| **Infrastructure** | Mosquitto, EMQX, NATS, Solace, Zenoh, TimescaleDB, Kafka | Commodity transport and storage. | **Dependencies we deliberately do not build.** |

Two market dynamics matter more than any individual product:

**The categories are converging** (F-23). HiveMQ moved a broker upward into contextualisation;
Litmus moved DataOps sideways into governance; Ignition moved SCADA outward into native Kafka
distribution. Every shortlist will now contain overlapping products, which means a crisp, defensible
boundary is worth more than breadth.

**The ground has shifted from features to openness.** LNS on i3X: *"the first interoperability
standard to launch in the agentic AI era, when openness through APIs and MCP servers matters more to
a platform's value than its features or user interface"* (F-26). For a new entrant with no installed
base to protect, this is the most favourable possible shift.

---

## 2. Head-to-head on the capabilities that matter

Assessed from each vendor's own documentation (see research §4). `●` strong, `◐` partial,
`○` absent or not evidenced publicly. Blank where not applicable. Our column is the **target
state at end of Phase 2**, not today.

| Capability | HighByte | HiveMQ (+Pulse) | Litmus | Ignition + Cirrus Link | UMH (OSS) | Crosser / FlowFuse | **Us (Phase 2)** |
| --- | --- | --- | --- | --- | --- | --- | --- |
| OPC UA connectivity | ● | ◐ (Edge) | ● | ● | ● | ● | ● |
| Protocol breadth | ● | ◐ | ● | ● | ● (50+ via Benthos) | ● | ◐ (OPC UA + SDK) |
| MQTT broker | ○ | ● | ◐ | ● (Distributor) | ◐ | ○ | ○ (by design) |
| Edge store-and-forward | ◐ | ● (Edge) | ● | ● (Sparkplug path) | ◐ | ◐ | ● |
| **Provable completeness / gap record** | ○ | ○ | ○ | ○ | ○ | ○ | **●** |
| Asset / information modelling | ● (models + instances) | ◐ (Pulse assets) | ◐ | ● (UDTs) | ● (data models) | ○ | ● |
| ISA-95 alignment | ● | ◐ | ◐ | ● | ● | ○ | ● |
| Typed relationships beyond hierarchy | ◐ | ◐ (semantic graph) | ○ | ○ | ○ | ○ | ● |
| **Versioned data contracts** | ○ | ○ | ○ | ○ | ◐ (version in topic) | ○ | **●** |
| **Publish-time validation + quarantine** | ◐ (model assessment) | ○ | ○ | ○ | ◐ | ○ | **●** |
| **Compatibility rules + consumer tracking** | ○ | ○ | ○ | ○ | ○ | ○ | **●** |
| **Lineage (both directions) + impact analysis** | ○ | ○ | ○ | ○ | ◐ (metadata/tracing) | ○ | **●** |
| Transformation / contextualisation | ● (pipelines) | ◐ | ● | ● | ● | ● | ● |
| KPI engine (ISO 22400) | ◐ | ○ | ◐ | ◐ | ◐ (stream processors) | ◐ | ● |
| Namespace governance UI | ● (Namespaces) | ◐ | ○ | ○ | ◐ (topic browser) | ○ | ● |
| RBAC with namespace scoping | ◐ | ● (broker-level) | ◐ | ● | ○ | ◐ | ● |
| Audit trail of model/config change | ◐ | ○ | ◐ | ◐ | ○ | ◐ | ● |
| **i3X conformance** | ◐ (connector, v4.4) | ○ | ○ | ○ | ○ | ○ | **● (Full 1.0)** |
| MCP server | ◐ | ○ | ○ | ○ | ○ | ○ | ● |
| Multi-site federation | ● (v4.4) | ● (bridging) | ● (Edge Manager) | ◐ | ◐ | ◐ | ◐ (Phase 3) |
| Fleet lifecycle management | ◐ | ◐ | ● | ◐ | ◐ | ● (Crosser) | ◐ (Phase 3) |
| Open source / inspectable | ○ | ◐ (Edge) | ○ | ○ | ● | ◐ (FlowFuse) | TBD (OQ-7) |

**What the table says.** The left half — connectivity, transformation, modelling, deployment — is
saturated. Several of these vendors are better resourced than we will be for years, and competing
there is competing on their terms. The bold rows are where the entire comparison set shows `○`: 
versioned contracts with enforced compatibility, consumer tracking, bidirectional lineage, a
provable completeness record, and standards conformance. Those five rows are the product.

UMH is the closest on namespace design and deserves credit: it independently arrived at
contract-in-the-topic with version pinning, which is strong corroboration that our central bet is
the right one. The difference is depth — a YAML entry naming a model version is not a registry with
compatibility classification, subscriber tracking and audited migration — and the difference is the
governance workflow, not the schema store.

---

## 3. Competitor-by-competitor read

### HighByte Intelligence Hub — the benchmark
The most mature modelling vocabulary in the market (connections, models, instances, pipelines,
namespaces, REST Data Server) and an IDC-named Leader in 2026. v4.4 added federated namespaces, a
Databricks Zerobus connection, an i3X connector and an AI pipeline agent — they are moving fast and
in the same direction we are.

**Where they are strong:** breadth of connectors, the models/instances abstraction, namespace design
and governance tooling, enterprise credibility, partner ecosystem.

**Where we can differentiate:** their model is a *mapping definition* that assesses incoming
payloads, not a *published contract* with semantic versions, compatibility classification,
subscriber tracking and an audited migration path. Their installed base of existing mappings is
also a brake — introducing enforced compatibility into a product whose customers already have
thousands of unversioned mappings is painful in a way it is not for a new entrant.

**Honest assessment:** if HighByte ships a real contract registry with migration workflow, our
differentiation narrows to execution quality and openness. Their i3X connector shows they are
already standards-aware. We should assume 18–24 months, not forever.

### HiveMQ — the broker coming upward
Enterprise MQTT with clustering, HiveMQ Edge for edge adaptation with offline buffering, Bridge
Extension for spanning topology, and Pulse adding a structured view and a semantic graph over
operational data.

**Where they are strong:** the broker itself, scale, clustering, operational maturity, and the
structural advantage of owning the pipe.

**Where we can differentiate:** Pulse's modelling and graph are new and the public documentation
does not yet define an asset-descriptor schema, let alone contract compatibility rules. More
importantly, their centre of gravity is the broker — which we treat as replaceable infrastructure.
A customer standardising on HiveMQ is a deployment target for us, not a lost deal.

**Strategic note:** do not compete on broker features. Be the governance layer that runs on top of
whichever broker the customer already chose.

### Litmus — the edge platform coming sideways
Strongest fleet and lifecycle story of the set: DeviceHub, DataHub with a built-in time-series
store, containerised edge analytics, and Edge Manager handling bootstrapping, mass configuration
and OTA updates.

**Where they are strong:** edge deployment at fleet scale, hardware partnerships (Dell, Intel),
local resilience, breadth.

**Where we can differentiate:** a tightly-coupled stack including its own NoSQL time-series store —
a competitor's own positioning calls it "a single, tightly coupled stack". Governance and contracts
are not the product. Our bet on replaceable infrastructure and open APIs is the opposite trade.

**Where we must catch up:** their fleet management is a real bar for Phase 3, and
`docs/architecture/deployment-architecture.md` should be read with Edge Manager in mind.

### Ignition + Cirrus Link — the installed base, not the competitor
LNS classifies Ignition as an application provider that consumes DataOps. The standard UNS stack is
MQTT Transmission + Engine + Distributor, with Engine auto-creating tags from Sparkplug payloads and
UNS organisation added in v4.0.23. Ignition 8.3 publishes and consumes Kafka natively.

**Treat as:** a channel and an interoperability requirement. There are a great many Ignition
estates, and the fastest way into them is a clean Sparkplug B egress bridge (Phase 2, ADR-0006) and
i3X so Perspective apps can read our namespace. Competing head-on with Ignition would mean building
SCADA, which is an explicit non-goal.

### UMH — the open-source yardstick
Single container bundling benthos-umh with 50+ connectors, bridges as the only path in or out, a
TimescaleDB historian with plain SQL access, and the clearest topic convention published by anyone
(research §4).

**Where they are strong:** openness, connector breadth via Benthos, a genuinely well-designed
topic convention with a version prefix, variable-depth location paths and contract-versioned
segments, and a sensible `_raw` → device model → business model progression.

**Where we can differentiate:** governance depth, enterprise security (RBAC, audit, identity),
standards conformance, and the completeness guarantee. Their data contract is configuration; ours
is a governed registry.

**What to copy, with attribution:** the convention version prefix, variable-depth location paths,
and the `_raw` exploration path that lowers the barrier to first data. All three are adopted in
ADR-0003 and `docs/architecture/namespace-and-contracts.md`.

### Crosser and FlowFuse — different axis
Both compete on flow-authoring ergonomics and distributed runtime management — Crosser against
Node-RED on central management, FlowFuse as an industrial platform built on Node-RED.

**Treat as:** largely orthogonal, and potentially complementary — a customer can author flows in
FlowFuse that publish into our governed namespace. Their existence is also the clearest external
evidence for the MVP anti-goal already recorded in this repository: a hand-wired flow integration is
not a sellable platform, and if flow authoring were our differentiation we would be entering their
market, not ours.

---

## 4. Where the opportunity actually is

Three findings line up, from three independent source types:

1. An analyst at the industry's showcase event: contextualisation after the broker is where
   differentiation lies, and nobody answered how AI-era applications clear the governance,
   scalability and auditability bar (F-21, F-31).
2. A practitioner analysis: a UNS mainly solves connectivity; meaning, units and ranges need schema
   contracts with SLAs covering types, versioning and failure handling, plus a catalog of owners and
   consumers per topic (F-38).
3. An academic governance model: a registry as authoritative source of schemas, keeping version
   history, checking proposed changes against compatibility rules, and tracking which consumers use
   each version, with semver rules and a 3–6 month consumer migration window (F-37).

All three describe the same missing product. None of the seven vendors above ships it. That is the
opening, and it is also narrow enough to build with a small team — a registry, a validator, a diff
engine, a subscriber index and a migration workflow, sitting on machinery this repository has
already designed.

---

## 5. What we must not do

- **Do not chase feature parity.** Connector count, dashboard widgets, flow canvases and broker
  features are all available elsewhere, and matching them would consume the entire budget while
  producing a worse version of an existing product.
- **Do not build a graph query engine because graphs were popular at a conference.** Model typed
  edges, because the edges are cheap and i3X already distinguishes hierarchy, composition and graph
  relationships (F-19). Defer the query layer until a named use case demands it — which is precisely
  the analyst's own caveat (F-24).
- **Do not compete with the broker vendors on the broker, or the SCADA vendors on SCADA.** Both are
  deeper markets with better-funded incumbents, and both are explicit non-goals.
- **Do not position against Ignition.** Its estates are the fastest available distribution.

---

## 6. Review cadence

This landscape moves fast: four of the facts underpinning it are less than twelve months old, and
ownership of three major products changed inside eighteen months (F-29). Re-run this analysis at the
start of each roadmap phase, and specifically re-check: HighByte release notes for a contract
registry or versioning; HiveMQ Pulse documentation for a published asset schema and any
compatibility rules; the i3X conformance registry for who has certified; and whether MCP server
support has become table stakes.
