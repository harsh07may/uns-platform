# Gap Analysis: Existing Plans vs Reference Architecture

**Date:** 2026-11-30
**Inputs audited:** `UNS Platform MVP – Design.md` (259 lines, dated 2026-11-26) and
`2026-11-26-uns-plan-1-foundations.md` (395 lines) — the complete contents of the repository at the
time of this review. No code, schemas, diagrams or other artefacts existed.
**Compared against:** `docs/research/uns-domain-and-ecosystem.md` (findings `F-n`) and
`docs/architecture/reference-architecture.md`.

---

## 1. Verdict

The existing material is **strong engineering, thin product**. It is a well-specified build plan
for a demo, written by someone who understands the failure modes of industrial data pipelines. What
it is not yet is a product blueprint: there is no statement of who buys this, what it is against,
where its boundary sits, or what it becomes after the demo.

Two specific strengths are worth protecting, because they are the hardest things to retrofit and
the market is demonstrably weak at both (F-7, F-8, F-35, F-36):

- **Delivery correctness is treated as a first-class requirement.** Per-source sequence numbers, a
  durable write-ahead buffer with a cap-and-count policy, acks only after database commit,
  idempotent writes keyed on source + source timestamp + sequence, event-time processing with
  window recomputation, and refusal to overwrite newer retained state during replay. This is a
  coherent and correct design, not a collection of buzzwords.
- **Failure behaviour is specified as tests, not prose.** Broker outage, network cut, historian
  outage, gateway SIGKILL mid-publish, buffer cap exhaustion, OPC UA server restart, short pulses
  below the sampling interval, and node IDs containing MQTT-reserved characters all have named
  tests with pass criteria. The 100-parts-counted-by-hand acceptance test is exactly the right
  instinct.

Everything in section 3 below should be read as "this good work needs a product around it", not as
a correction.

---

## 2. Adequately covered — keep as is

| Area | Where | Note |
| --- | --- | --- |
| Reliable edge ingestion | MVP Design §Components 1; Plan 1 Tasks 5–8 | Disk buffer, ordered QoS 1 publish, resume from oldest unacked, last-will. Keep. |
| Idempotent historisation | MVP Design §Components 4; Plan 1 Task 9 | Dedup key, `ON CONFLICT DO NOTHING`, ack-after-commit, poison-message handling. Keep. |
| Event-time processing | MVP Design §Components 3 | Late data lands in its correct window and the window recomputes. Correct and non-obvious. Keep. |
| Raw plane separate from modelled plane | MVP Design §Topics | Keeping the gateway's verbatim observation addressable separately from the model's meaning is right, and enables re-running a corrected model over history. Keep, with renaming (§4). |
| Read-only by design | Throughout | No write path exists in the gateway code, enforced by a test that greps for write calls. Promote this from a scope choice to a documented security property. |
| Config as immutable revisions | MVP Design §Configuration management | Draft/publish, validation before publish, desired/reported, last-good fallback, rollback as redeploy. Genuinely good; extend the same machinery to models and contracts. |
| Contracts generated from JSON Schema with CI drift check | Plan 1 Task 1 | Right mechanism. Its scope needs widening from message envelopes to the namespace's data contracts. |
| Clock-skew detection | MVP Design §Security and operations | Flagging PLC/host skew before trusting source timestamps is a detail most products miss. Keep. |
| Not building a broker or historian engine | §Approaches, §Stack | Correct per F-1, F-5, F-22. Make it explicit in a non-goals document. |

---

## 3. Missing capabilities and architectural components

Ordered by impact on whether this becomes a sellable product.

### 3.1 No product definition at all — **critical**
There is an "Intent" paragraph naming three competitors and nothing else. Absent: target users and
their jobs, buying centre, industrial use cases, positioning, differentiation, explicit non-goals
beyond the MVP, or any statement of what the product refuses to be. The stated goal — "a sellable
industrial data platform" in the space of Litmus, HighByte and MaestroHub — is a category, not a
position. Per F-21 and F-22 that category's baseline is already met by seven-plus funded pureplay
vendors; entering it without a sharper claim is the single largest risk in the repository.
→ Addressed by `docs/product/vision-and-positioning.md`, `users-and-use-cases.md`,
`scope-and-boundaries.md`.

### 3.2 No competitive analysis — **critical**
Three competitors are named once. No analysis of their architecture, modelling approach, governance
posture or gaps. Decisions such as "build our own core" (Approach B) were taken without it. The
research now shows the chosen approach is right but for different reasons than stated.
→ Addressed by `docs/product/competitive-landscape.md`.

### 3.3 Information modelling is a stub — **critical**
The modelling service "holds the asset model (ISA-95 levels; types such as Station, Conveyor,
Magazine, Chute, Rack) in Postgres". That is the whole specification. Absent: a type system,
inheritance or composition, typed relationships, units and engineering ranges, required-vs-optional
attributes, event and KPI definitions as first-class model elements, model identity and versioning,
or any notion of how a model published to the namespace differs from a mapping configuration.

This is the core of the product per F-21 and it is currently one sentence. The anti-goal "models
hard-coded to this rig, so the next plant means rewriting code" is correctly identified, but
nothing in the design prevents it — a list of rig-specific type names in a database table is one
refactor away from being exactly that.
→ Addressed by `docs/architecture/domain-model.md`.

### 3.4 No data contracts or schema governance — **critical, and the differentiation opportunity**
JSON Schema is used for *message envelopes* (raw, UNS, health, metrics, config) — the transport
shapes. There is no schema for *what a Conveyor is*. Consequently there is no publish-time
validation of modelled data, no contract versioning, no compatibility rules, no consumer tracking,
no migration process, and no way for a consumer to pin a version.

The `model` field in the UNS envelope (`"model": "v3"`) is a single global version string for the
entire model set. A change to one asset type invalidates the version of every topic. This does not
survive two customers, let alone fifty sites.

F-4, F-37 and F-38 independently identify this as the missing layer in the market, and F-31 records
that governance and auditability is the question no vendor at ProveIt! 2026 answered. The existing
plan already has immutable revisions, validation-before-publish and CI drift checking — the
machinery is there, pointed at the wrong artefact.
→ Addressed by `docs/architecture/namespace-and-contracts.md` and ADR-0004.

### 3.5 Lineage is a string — **high**
The UNS envelope carries `source` as a free-text raw topic reference. That answers "where did this
one message come from" for a human reading JSON. It does not answer the two questions that matter
operationally: *what will break if I change this tag or model?* and *which raw samples produced
this KPI value?* There is no stored lineage relation, no impact analysis, and no way to query it.
→ Addressed by `docs/architecture/namespace-and-contracts.md` §Lineage, FR-GOV-5/6.

### 3.6 Security covers transport but not identity, authorisation or audit — **high**
Well covered: OPC UA Sign & Encrypt with a read-only account, MQTT over TLS with client
certificates, per-service topic ACLs, network placement, NTP.

Absent: any human identity model beyond "browser users get short-lived tokens"; no roles, no
permissions, no namespace-scoped authorisation, no tenancy model, no audit trail of who changed
what (revision history records an author but is not an audit log and covers only config), no
certificate lifecycle (issuance, rotation, revocation — only "expiry monitored"), no secret
management beyond `password_env`, and no framing against IEC 62443 (F-16) which is what an
industrial buyer's security review will actually ask about.

A specific latent problem: broker ACLs are hand-written in `deploy/mosquitto/acl` while
authorisation intent will live in the platform's own model. Two sources of truth for the same
policy will drift.
→ Addressed by `docs/architecture/security-and-governance.md` and ADR-0008.

### 3.7 API strategy is underspecified and non-standard — **high**
"Webhook and REST read API, both authenticated (API keys for the MVP)". No resource model, no
schema, no pagination, no subscription semantics, no versioning policy.

Meanwhile i3X 1.0 exists: an open, MIT-licensed, conformance-tested REST API for exactly this
purpose, with 44+ implementing vendors, a published object model based on OPC UA information
models, defined subscription semantics with sequence-number acknowledgement, and a reference MCP
server (F-17 to F-20). Writing a bespoke REST API instead is strictly worse on cost, credibility
and lock-in — and F-26 argues openness through APIs and MCP now matters more to a platform's value
than its feature list.

Also absent: an MCP server (F-25 — in nearly every vendor conversation at ProveIt! 2026), an SDK or
client library story, and a CLI.
→ Addressed by `docs/architecture/api-and-extensibility.md` and ADR-0005.

### 3.8 No multi-site or fleet story — **medium (deliberate for MVP, but undesigned)**
Multi-site fleet management is listed as an MVP non-goal, which is correct sequencing. But nothing
in the design is checked against it, and two choices actively obstruct it: a single global `model`
version, and a fixed-depth five-level topic path rooted at a literal `<enterprise>` segment. F-32
shows federation is mostly a governance problem, so the authorisation and contract models need to
be federation-shaped from the start even if federation ships in Phase 3.
→ Addressed by `docs/architecture/deployment-architecture.md` §Federation, ADR-0009.

### 3.9 Observability is service-level only — **medium**
Health and metrics topics plus a Prometheus endpoint per service: a sound baseline. Missing is the
dimension a plant actually cares about — *data* observability. Per-topic freshness, conformance
failure rates, gap detection per source, duplicate and drop counters as SLOs rather than debug
counters, and a defined alerting surface. Also no tracing on the control plane and no stated SLOs.
→ Addressed by `docs/architecture/observability-and-operations.md`.

### 3.10 No UX definition — **medium**
Five screens are named in a bullet list ("Live UNS tree browser", "Mapping editor", "Gateway
management", "Revision history", "Health view"). No information architecture, no workflows, no
interaction patterns, no density or typography direction, no empty/error/loading states. For a
product whose differentiation is that engineers can govern a namespace, the governance surface is
the product.
→ Addressed by `docs/design/ux-principles.md`.

### 3.11 No architectural decision records — **medium**
Decisions are listed under "Calls made in this design (Claude's proposals, not yet confirmed)" as
bare statements. Rationale is compressed into a Stack table; alternatives considered and trade-offs
accepted are mostly absent. A new architect cannot tell which decisions are load-bearing, which
were arbitrary, or what would have to change to revisit one.
→ Addressed by `docs/decisions/` (12 ADRs).

### 3.12 Roadmap ends at the demo — **medium**
Milestones run 14 weeks to the demo. A "Plan series (this is Plan 1 of 5)" lists Plans 2–5, none of
which exist. Beyond that: nothing. No phases, no exit criteria, no sequencing of the capabilities in
§3.1–3.10, no statement of what the product is at the end of Phase 2 versus Phase 4.
→ Addressed by `docs/roadmap.md`.

---

## 4. Architectural inconsistencies and specification defects

Concrete, fixable, and all of them would have cost real time during implementation.

| # | Issue | Evidence | Resolution |
| --- | --- | --- | --- |
| I-1 | **Quality enum conflicts with both OPC UA and i3X.** The plan uses `good \| stale \| bad`. OPC UA status is Good/Uncertain/Bad; i3X requires Good/GoodNoData/Bad/Uncertain (F-19). Plan 1 Task 6 maps OPC UA Uncertain to `bad`, discarding information and mislabelling usable data as faulty. Separately, `stale` conflates freshness with correctness: a retained good value from a disconnected source is not of bad quality, it is of unknown currency. | Plan 1 Task 1, Task 6 | Canonical enum `good \| uncertain \| bad \| good_no_data` plus an orthogonal `stale` boolean with a reason. i3X mapping table in `api-and-extensibility.md`. ADR-0007. |
| I-2 | **Single global model version.** `"model": "v3"` in the UNS envelope versions the whole model set, so any change to any asset type churns the version of every topic. | MVP Design §Topics and payloads | Per-contract semantic version, addressable in the topic. §3.4, ADR-0004. |
| I-3 | **Fixed five-level topic path.** `<enterprise>/<site>/<area>/<line>/<cell>` contradicts ISA-95, whose hierarchy has variable depth and whose Work Center may be a process cell, production unit, production line or storage zone (F-9). It also cannot express a plant that uses KKS or any other naming standard. | MVP Design §Topics and payloads | Variable-depth location path (1..8 levels) governed by a per-site namespace profile, ISA-95 being the default profile. ADR-0003. |
| I-4 | **No convention version prefix on topics.** The topic convention itself cannot be evolved without breaking every consumer. UMH's `umh.v1` prefix solves this for a cost of one segment. | MVP Design §Topics and payloads | `uns/v1/...`, `raw/v1/...`, `sys/v1/...`. ADR-0003. |
| I-5 | **Three top-level plane names with inconsistent conventions.** `raw/`, the bare `<enterprise>` root, `config/` and `_meta/` give four roots, one of which is customer-defined — so a broker ACL cannot be written by prefix without knowing the customer's enterprise name, and a wildcard subscription to the namespace cannot be expressed generically. | MVP Design §Topics | Three reserved planes: `raw/v1`, `uns/v1`, `sys/v1`. ADR-0003. |
| I-6 | **Broken spec reference.** Plan 1 cites `docs/superpowers/specs/2026-11-26-uns-platform-mvp-design.md`; the file is at the repository root under a different name and that directory does not exist. Executors are told to read both documents. | Plan 1 §Spec | Both documents relocated under `docs/mvp/` with corrected cross-references. |
| I-7 | **Architecture diagram lost in export.** The design document contains the literal placeholder `[embedded content: MVP architecture · sources, gateway, broker, modelling, consumers]`. The repository therefore has no architecture diagram at all. | MVP Design §Architecture | ASCII component and flow diagrams committed as text in `reference-architecture.md` and `deployment-architecture.md`, so they survive export and diff. |
| I-8 | **Plans 2–5 referenced but absent.** Plan 1 positions itself as one of five and names the other four; none exist, so the series structure is unverifiable and the roadmap has no link to implementation plans. | Plan 1 §Plan series | `docs/roadmap.md` defines the phases; Plans 2–5 are to be written from it at the start of each phase, and Plan 1's header now says so. |
| I-9 | **`model` is required in the UNS envelope but undefined for raw-derived passthrough.** Plan 1 Task 1 makes `model` a required field of `uns-envelope`, but the historian classifies any non-`raw/`, non-`_meta/`, non-`config/` topic as UNS — including anything published by a future component that has no model. | Plan 1 Task 1, Task 9 | Explicit plane prefixes (I-5) make classification deterministic rather than by elimination. |
| I-10 | **Dedup key cannot dedup UNS messages.** The key is source + source timestamp + sequence number, but `seq` exists only on raw messages; Plan 1 Task 9 stores `-1` for everything else. Two UNS messages for the same topic and timestamp are therefore indistinguishable, and the "no duplicates stored in the historian" target is only actually enforced on the raw plane. | MVP Design §Performance targets; Plan 1 Task 9 | **Resolved: per-publisher sequence on the UNS plane, required.** Closing OQ-3 surfaced a second, worse defect behind this one: with `seq` fixed at `-1`, a KPI that legitimately recomputes on late data collides with its own earlier value on the dedup key and `ON CONFLICT DO NOTHING` discards the correction. The event-time design exists to make late data land correctly, and this would have silently thrown the corrected value away. |
| I-11 | **Non-goal contradiction.** "Sparkplug B payloads" is an MVP non-goal; Plan 1's test server crate is `async-opcua-server` and the Stack table's rationale for deferring Rust OPC UA cites client maturity. Minor, but the two documents describe the Rust OPC UA dependency differently (client vs server). | MVP Design §Stack; Plan 1 Task 3 | Clarified in the MVP design's stack note. |
| I-12 | **Performance targets are mostly "To set".** Five of six product-baseline numbers are unset, and the MVP numbers are explicitly flagged as proposals pending a real site size. They are nonetheless used to derive concrete implementation constants (`max_queued_messages 5000000`, 2 GiB buffer, 12,000 msg/s replay). | MVP Design §Performance targets | **Resolved (OQ-5 closed): the target is a mid-tier plant** — 10,000 tags, 1,000 changes/s, 90-day retention. The derivation chain from that target to each constant is documented in `non-functional-requirements.md` §1.1, so a future change of target updates them traceably. |

---

## 5. Unnecessary complexity and premature abstraction

The repository states these engineering principles: prefer simplicity over unnecessary abstraction;
avoid premature optimization and speculative features; minimize unnecessary dependencies; make
technology choices based on actual requirements, not trends. Measured against them, three choices do
not hold up.

### 5.1 Three languages and four deployables for a 2–3 engineer MVP — **recommend change**
The stack is Go (gateway), Rust (modelling engine, historian sink, control API) and TypeScript
(UI), across four services, with message contracts generated into all three languages and a CI
drift gate per language.

The stated justification for Rust is that the modelling engine is "the hot path: every tag x every
rule x every site as the product grows. No GC pauses, predictable latency." Against the actual
requirement — 5,000 messages per second on one node, and a PLC-to-UNS p95 under one second — this
is premature optimization by roughly three orders of magnitude of latency headroom. Go sustains
5,000 msg/s of JSON transformation comfortably, and a GC pause measured in single-digit
milliseconds is invisible inside a one-second budget. The document's own reasoning for choosing Go
in the gateway ("the PLC's OPC UA server sets the throughput ceiling, not the client language")
applies with equal force to the engine.

The costs being paid for it are concrete and borne now: two toolchains and two CI pipelines, two
code generators (go-jsonschema and cargo-typify) kept in lockstep, no shared internal libraries
between gateway and engine, context-switching for 2–3 engineers, and a smaller hiring pool. The
"agents write the code, so we pick the best tool per area" rationale does not change this — agents
do not pay the integration cost, the team does.

**Recommendation:** Go for gateway, engine, historian sink and control API; TypeScript for the UI.
One module per concern inside two deployables (edge gateway, site platform). Revisit Rust only on
profiled evidence — documented trigger: a single node failing to sustain 25,000 msg/s of modelling
throughput, or p99 transform latency exceeding 50 ms at target load. See ADR-0010, which preserves
the original reasoning as a considered alternative.

**Outcome: accepted by the owner on 2026-11-30 (OQ-4 closed).** Applied to Plan 1 — one Go module
with a shared `internal/contracts/`, the historian sink in Go with `pgx` `CopyFrom`, and the OPC UA
test fixture in Python with `asyncua` (OQ-9).

### 5.2 Four services before there is a product — **recommend consolidation**
Gateway, modelling engine, historian sink, control API. The control API is already folded into the
modelling service "for the MVP", which is the right instinct applied once. The historian sink is a
separate Rust binary subscribing to `#` — it is a consumer of the namespace, so separating it is
defensible — but it shares the engine's types and workspace, which is coupling without isolation.

**Recommendation:** two deployables. The **edge gateway** (OT zone, must be separately deployable
and independently upgradable — this separation is load-bearing). The **site platform** (engine,
historisation, control API, i3X/MCP API, UI serving) as one binary with internal module boundaries.
Split later along a boundary that scaling actually reveals, not one guessed now. ADR-0011.

### 5.3 Rust OPC UA test server as a Rust workspace crate — **minor**
Plan 1 Task 3 builds a scripted OPC UA test server as a crate in the Rust workspace, pulling
`async-opcua-server` in as a dependency — in a design that elsewhere declines `async-opcua` for
being 0.x with a small user base. The test server is excellent and should be kept; it is the only
way to test short pulses and hostile node IDs deterministically. But under 5.1 it becomes the sole
reason for a Rust toolchain.

**Recommendation:** keep the scripted test server and its scenarios verbatim; implement it against
`open62745`/`open62541` or a Go OPC UA server, or keep it as the one isolated Rust artefact used
only in CI. Low stakes either way. ADR-0010 §Consequences.

### 5.4 Not over-engineered, and worth saying so
Reviewed and found appropriately simple: the bbolt write-ahead buffer (embedded, no extra process),
one narrow hypertable plus a topic dictionary rather than a wide schema, Mosquitto over EMQX for a
single site, Grafana instead of building charts, JSON over Protobuf until profiling says otherwise,
and Docker Compose over Kubernetes for the MVP. Each is the simpler option with a stated revisit
condition. No change recommended.

---

## 6. Features that duplicate existing infrastructure

| Candidate | Verdict |
| --- | --- |
| MQTT broker | Correctly not built. Mosquitto for one site, pluggable to EMQX/HiveMQ (F-1, F-22). Confirmed as a permanent non-goal. |
| Time-series storage engine | Correctly not built. TimescaleDB. We own the schema and the sink, not the engine (F-5). |
| Dashboards and charting | Correctly delegated to Grafana for the MVP. The permanent boundary: we build the *namespace and governance* UI, not a BI tool. Operational dashboards stay external. |
| Historian/analytics query language | Not built, and should not be. SQL on TimescaleDB plus i3X `/objects/history` is the access path. |
| Flow authoring canvas | Not planned, and should stay unplanned. Node-RED, FlowFuse and Crosser compete on exactly this (F-22) and a visual flow editor is a product in itself. Declarative transforms in the model, with a sandboxed script escape hatch, is the boundary. |
| Protocol driver suite | Partly duplicative. OPC UA first is right. Breadth is where Kepware and PLC4X already win; a connector SDK is a better answer than fifty in-house drivers (F-22). |
| OT security monitoring | Explicit non-goal. Claroty/Nozomi/Dragos territory. |
| MES/MOM, scheduling, work orders | Explicit non-goal. We consume this context, we do not own it (F-21, F-22). |
| Schema registry | **Build.** The one place where duplicating general-purpose infrastructure (Confluent Schema Registry et al.) is justified, because industrial contracts need unit, engineering-range and ISA-95 semantics that generic registries do not model, and it must be queryable by the namespace at publish time. ADR-0004 records the trade-off. |

---

## 7. Differentiation opportunities identified

Derived from the research, in priority order. Detailed in `docs/product/vision-and-positioning.md`.

1. **Contract-first namespace.** Every topic governed by a versioned, machine-readable contract,
   validated at publish, with compatibility rules, consumer tracking and audited migration. F-4,
   F-37, F-38 identify the need; F-31 says nobody answered the governance question; UMH proves the
   topic mechanics work but ships config entries rather than governance.
2. **Provable completeness and lineage.** Reliability as a testable claim with an auditable "no
   gaps" record, and queryable lineage from KPI back to raw sample with impact analysis forward.
   The existing plan is already most of the way here (§2) and the market is weak (F-8, F-35).
3. **Open interop by default.** i3X 1.0 Full Compliance plus an MCP server plus plain MQTT, on day
   one, proven by the public conformance suite. F-17 to F-20, F-26.
4. **Governed AI access.** F-25 and F-31 together: agents need a contextualised namespace to read
   from and governed pathways to act through, and the governance half is the unanswered part.
   Read-only, RBAC-scoped MCP is a near-term credible answer.
5. **Namespace ergonomics for engineers.** A dense, fast, keyboard-driven governance surface rather
   than a dashboard. Competitors' UIs are configuration forms; the daily job is exploring,
   diffing and reviewing a namespace.

Explicitly **not** pursued: graph query engine (F-24 momentum is real, typed edges are cheap, a
query layer without a business problem is not — model the edges, defer the engine); broker
features; protocol breadth as a headline; closed-loop control.

---

## 8. Open questions for the owner

Carried forward from the MVP design, plus new ones this review raises. Tracked in
`docs/product/scope-and-boundaries.md` §Open questions.

| # | Question | Blocking |
| --- | --- | --- |
| OQ-1 | Partner: will they add part and reject counters in the PLC? Confirm the OPC UA runtime licence on both PLCs. | Carried from MVP design. Still open. |
| OQ-2 | Partner: model and firmware of the second station's controller; air pressure tag, units and normal range; measured ideal cycle time. | Carried from MVP design. Still open. |
| ~~OQ-3~~ | ~~Extend "no duplicates" to the UNS plane, or state it raw-plane-only?~~ **Closed 2026-11-30: extended, and required.** Investigating it showed the alternative is broken, not merely weaker — see I-10. |
| ~~OQ-4~~ | ~~Do we accept the single-language recommendation in §5.1?~~ **Closed 2026-11-30: accepted.** |
| ~~OQ-5~~ | ~~Target customer site size?~~ **Closed 2026-11-30: mid-tier plant** — 10,000 tags, 1,000 changes/s, 90-day retention. The five "To set" baselines are now set. |
| OQ-6 | Is read-only permanent, or a Phase 4+ capability? It is currently both a scope boundary and a security property; making it permanent is a stronger product claim and a real limitation. | Positioning. ADR-0012. |
| OQ-7 | Commercial model: open core, source-available, or closed? It affects the i3X and MCP decisions' value, and whether the connector SDK is a community play. | Phase 2. |
