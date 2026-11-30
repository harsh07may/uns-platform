# Phased Implementation Roadmap

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30
**Extends:** the 14-week milestone list in `mvp/mvp-design.md`, which ends at the demo (gap I-3.12)

Each phase has a theme, a set of requirements, exit criteria that are testable, and a statement of
what the product *is* at the end of it. Phases are sequential in emphasis, not strictly in time:
small amounts of later work land early where it is cheap to do so.

Sizing assumes **2–3 engineers**, as stated in the original design.

---

## Phase 0 — Prove the pipeline (12–14 weeks)

**Theme:** A correct, reliable, demonstrable path from a PLC to a modelled namespace, on real
equipment.

This is substantially the existing MVP design and Plan 1, with the conventions corrected
(ADR-0003, 0004, 0007, 0010, 0011) and modelling raised from a stub to a real type system.

| Workstream | Content | Requirements |
| --- | --- | --- |
| Contracts and tooling | JSON Schema message contracts, Go type generation, CI drift gate, Compose stack, scripted OPC UA test server | NFR-MAINT-3 |
| Edge gateway | OPC UA client with security, browse, subscriptions, reconnect; edge derivation; durable outbox; ordered publisher; config agent; health | FR-CONN-1..6, FR-ING-1..8, FR-MGMT-1..5, FR-OBS-1..3 |
| Namespace | Three planes, namespace profiles, topic construction, collision rejection, retention by class | FR-NS-1..7, FR-NS-9 |
| Modelling | Asset types with attributes, units, ranges, inheritance; events; KPIs with ISO 22400 references; bindings with transforms | FR-MOD-1..5, FR-MOD-8, FR-CTX-1..4, FR-CTX-6..8 |
| Contracts v1 | Publish a contract from a type; validate at publish; quarantine | FR-GOV-1, FR-GOV-3..4, FR-GOV-10 |
| Historisation | Idempotent batched sink, ack after commit, retention and compression | FR-HIST-1..4 |
| Completeness | Per-source sequencing, gap detection, interval completeness record | FR-OBS-4..5 |
| UI | Namespace explorer, model editor, mapping editor with live preview, gateway health | FR-UX-1..3, FR-UX-5 |
| Control API | Configuration surface, OpenAPI | FR-API-9..10 |
| Security | Mutual TLS, OPC UA Sign & Encrypt, read-only enforcement test, secrets excluded from revisions | FR-CONN-5, FR-SEC-2, FR-SEC-9, NFR-SEC-1..3 |

**Exit criteria**

- [ ] All failure drills pass: broker outage, network cut, sink outage, gateway SIGKILL, outbox cap
      exhaustion, OPC UA server restart, injected clock skew (NFR-REL-1..7, NFR-REL-12)
- [ ] 72-hour soak with no leak, drift or degradation (NFR-REL-11)
- [ ] 100 hand-counted parts match the system exactly (NFR-REL-10)
- [ ] Load test at 1,000 changes/s sustained for 10 minutes, p95 under 1 s (NFR-PERF-1..2)
- [ ] A new consumer subscribes to one namespace subtree with no plant-side change (UC-3)
- [ ] Raw data visible within 5 minutes of connecting a gateway, with no modelling (NFR-UX-1)
- [ ] A tag promoted to a contracted attribute in under 10 interactions (NFR-UX-2)
- [ ] The rig demo runs end to end, including the air-pressure cause-and-effect moment
- [ ] Zero rig-specific identifiers in code — the whole model is configuration (the anti-goal test)

**What the product is:** a credible, reliable UNS gateway and modelling engine with a first-class
namespace. Demonstrable, not yet sellable as a governed platform.

### Phase 0 readiness

What has to be true before work starts, and what each remaining open question actually gates. The
point of the table is that **nothing blocks Task 1** — so the team can start while the partner
questions are still in flight, rather than waiting on them.

| Gate | State | Blocks |
| --- | --- | --- |
| Stack decided | **Done** — Go + TypeScript, two deployables (ADR-0010, ADR-0011) | Task 1 (repo layout, generators, CI) |
| Topic convention frozen | **Done** — three versioned planes (ADR-0003) | Tasks 1, 2, 6, 7, 8, 9 |
| Envelope schemas frozen | **Done** — quality enum (ADR-0007), required `seq` on both planes (OQ-3) | Task 1 |
| Contract versioning decided | **Done** — per-contract semver, major in the topic (ADR-0004) | Plan 2, not Plan 1 |
| OQ-9 test-fixture language | Decided, reversible — Python + `asyncua` | Task 3 only |
| OQ-5 performance baselines | **Open.** Proposed values are safe for the rig; they set `max_queued_messages` (Task 2), the outbox cap (Task 5) and the load-test targets (Task 10) | Task 10's pass marks, not Task 1 |
| OQ-1, OQ-2 partner inputs | **Open.** PLC counters, OPC UA licences, second controller, air-pressure tag and range, measured ideal cycle time | Rig work from week 3; the simulator covers Tasks 1–10 |
| OQ-6 read-only permanence | **Open.** Positioning question; the code is read-only either way | Nothing in Phase 0 |
| OQ-7 commercial model | **Open** | Nothing until Phase 2 |
| OQ-8 i3X conformance level | **Open** | Nothing until Phase 2 |

**Start order:** Task 1 (contracts and codegen) → Task 2 (local stack) → Task 3 (test fixture) →
Tasks 4–8 (gateway) → Task 9 (historian) → Task 10 (drills and load). Tasks 1–3 are the critical
path: nothing else can be tested until the fixture serves a scenario.

**The two things most likely to go wrong**, from the review of Plan 1's own risk list: node IDs with
MQTT-reserved characters (Task 6) and the gateway killed mid-publish with `seq` continuity (Tasks 5
and 7). Both have named tests; neither is discovered late if those tests are written first, which is
what the plan's step order enforces.

---

## Phase 1 — Govern the namespace (10–14 weeks)

**Theme:** The differentiator. Contracts become governed interfaces, and change becomes safe.

| Workstream | Content | Requirements |
| --- | --- | --- |
| Contract registry | Semantic versioning, computed compatibility classification, author escalation | FR-GOV-2 |
| Migration | Lifecycle, dual publication during a window, deliberate retirement clearing retained topics | FR-GOV-8 |
| Subscriber tracking | Broker introspection, client identity, egress configuration, access logs | FR-GOV-7 |
| Lineage | Bidirectional edges, provenance queries, forward impact analysis | FR-GOV-5..6 |
| Review workflow | Approval by a second principal for major publication, retirement, grants, profile change | FR-GOV-11 |
| Data quality rules | Range, rate of change, staleness thresholds expressed in the contract | FR-GOV-9 |
| Identity and authz | OIDC, scoped tokens, namespace-scoped RBAC, generated broker ACLs with drift detection | FR-SEC-1, FR-SEC-3..6 |
| Audit | Append-only hash-chained log, exportable | FR-SEC-8 |
| Certificates | Issuance, rotation, expiry alerting, revocation | FR-SEC-7 |
| Observability | Six SLOs with burn, completeness queries, conformance reporting, derived-value flagging, diagnostic bundle | FR-OBS-6, FR-OBS-8..10, FR-OBS-12 |
| Contextualisation | Context pull adapters, enrichment joins, expression escape hatch, model-correction replay | FR-CONN-7, FR-CTX-5, FR-CTX-9..10 |
| Modelling | Typed associations, inferred draft types | FR-MOD-6..7 |
| Namespace | Custom namespace profiles | FR-NS-8 |
| Fleet | Gateway inventory with version, health, revision and deploy state | FR-MGMT-6 |
| CLI | Export and import, contract compatibility check as a CI gate | FR-API-11 |
| Webhooks | Signed, retried, dead-lettered | FR-API-6 |
| UI | Contract diff and review, lineage view, audit browser, quarantine view | FR-UX-4, FR-UX-6..8 |

**Exit criteria**

- [ ] A major contract change is published, both versions run side by side, subscribers are listed,
      the old version is retired and retained topics are cleared — all with an audit trail (UC-5)
- [ ] A breaking change pushed to a customer CI pipeline fails `uns contract check`
- [ ] Impact analysis on a 10,000-topic namespace returns in under 5 seconds (NFR-PERF-11)
- [ ] Contract validation overhead under 1 ms at p99 (NFR-PERF-10)
- [ ] Provenance of any KPI value traced to its raw samples through the UI in under 5 interactions
- [ ] Broker ACLs generated from grants, with drift detection proven by a manual edit
- [ ] All six SLOs reporting with burn rate (FR-OBS-9)
- [ ] A control-plane restore into a clean environment reconstructs the namespace (NFR-OPS-7)

**What the product is:** the only UNS platform where the namespace is a governed, versioned,
auditable interface. This is the phase the company is actually selling.

---

## Phase 2 — Open the namespace (8–12 weeks)

**Theme:** Anything and anyone can consume it, provably, without lock-in.

| Workstream | Content | Requirements |
| --- | --- | --- |
| i3X server | Required endpoint surface, subscriptions with sequence sync, SSE streaming, graph relationships, capability advertisement | FR-API-2..3 |
| i3X conformance | Public suite passing at Full 1.0 Compliance, in CI | NFR-COMPAT-2 |
| MCP server | Seven read-only tools including `explain_value`; bounded results; rate and volume limits | FR-API-4..5, FR-SEC-10 |
| Kafka egress | Subtree delivery with contracts travelling alongside | FR-API-7 |
| Sparkplug bridge | Documented lossy projection for Ignition and Cirrus Link estates | FR-API-8 |
| Portability | Type and contract bundles as importable YAML | FR-MOD-9 |
| Environments | Promotion of models and contracts via config-as-code | FR-MGMT-7 |
| Kubernetes | Helm chart alongside Compose, never replacing it | — |
| Tracing | OTLP on the control plane | FR-OBS-11 |

**Exit criteria**

- [ ] i3X conformance suite reports **Full 1.0 Compliance**, re-run in CI (gated on OQ-8)
- [ ] The i3X Explorer browses our namespace with no custom work
- [ ] An application written against another i3X platform reads ours unmodified
- [ ] An AI agent answers a plant question through MCP, with every tool call in the audit log, and
      `explain_value` returns correct lineage for the number it reported (UC-7)
- [ ] Namespace data lands in Kafka with its contract, and a downstream schema is derived not
      hand-written (UC-6)
- [ ] A Sparkplug consumer receives bridged data, with the projection's losses documented
- [ ] Models and contracts promoted from staging to production through Git

**What the product is:** a standards-conformant, agent-ready, lock-in-free governed namespace. The
openness claim becomes externally verifiable rather than asserted.

---

## Phase 3 — Scale across sites (12–16 weeks)

**Theme:** The fiftieth line and the fourth plant.

| Workstream | Content | Requirements |
| --- | --- | --- |
| Federation | Filtered outbound bridges, read-only enterprise namespace, generated bridge config, loop prevention, per-site identity | FR-MGMT-8 |
| Central registry | Contract replication to sites, version skew representation | FR-MGMT-9 |
| Fleet at scale | OTA gateway update with rollback | FR-MGMT-10 |
| Protocols | Modbus TCP, EtherNet/IP, S7 native, MTConnect via the connector SDK | FR-CONN-9 |
| Brownfield | Historian and SCADA inbound connectors | FR-CONN-10 |
| OPC UA depth | Companion-specification model import as draft types | FR-CONN-8 |
| Catalog | Contract and lineage export for Collibra, Purview, Unity Catalog | FR-GOV-12 |
| Availability | Broker clustering support, platform replicas | — |
| Air-gapped | Offline installation, offline licensing, no telemetry dependency | NFR-OPS-3 |

**Exit criteria**

- [ ] Four sites federate into one enterprise namespace; each keeps running with the enterprise link
      severed for 24 hours (ADR-0009 rule 1)
- [ ] One contract definition applied at four sites produces comparable KPI values (UC-8)
- [ ] Contract version skew across sites during a staged rollout is represented, not an error
- [ ] A non-OPC-UA protocol adapter built against the SDK by someone outside the team
- [ ] A bridge misconfiguration cannot create a loop, proven by a deliberate attempt
- [ ] Lineage exported into an enterprise catalog

**What the product is:** an enterprise-deployable governed namespace with real protocol coverage.

---

## Phase 4 — Ecosystem (not committed)

Sequenced by evidence of demand, not by plan. Listed so they are visibly deferred rather than
forgotten.

| Candidate | Trigger that would justify it |
| --- | --- |
| Multi-tenancy | A decision to offer a hosted product (OQ-7) |
| Graph query over relationships | A named use case that depth-bounded recursive queries cannot serve (ADR-0002) |
| Contract marketplace / shared type library | The registry proven across several customers, so shared types have value |
| Hosted control plane | OQ-7 |
| Write-back / closed loop | **Recommended never.** Would invalidate ADR-0012 and every security conversation already held |
| GxP validation package | A pharma customer and a commitment to that vertical |
| Advanced analytics in the platform | **Recommended never.** Explicit non-goal; we are the governed input |

---

## Sequencing rationale

Why this order, against the obvious alternatives:

- **Reliability before features (Phase 0).** Store-and-forward correctness, event-time processing
  and idempotent storage cannot be retrofitted, and the research shows they are widely claimed and
  poorly delivered (F-8, F-35). Everything else can be added to a correct pipeline; nothing can fix
  an incorrect one.
- **Governance before openness (Phase 1 before 2).** i3X exposes the namespace; it is worth more
  when there is something governed to expose. Exposing an ungoverned namespace through a standard
  API would advertise the wrong thing.
- **Openness before scale (Phase 2 before 3).** Conformance and MCP are cheap, differentiating and
  independently verifiable. Federation is expensive and only matters to customers who already have
  several sites — which first requires winning one.
- **Protocol breadth last.** It is the most visible gap and the least differentiating. Depth on OPC
  UA plus an SDK scales further than an in-house driver team ever will (F-22).
- **Phase 1 is where the money is.** Phase 0 produces a demo that looks like several competitors'
  demos. Phase 1 produces something none of them has (`../product/competitive-landscape.md` §2).

The commercial counterweight, from the research: the leaders in this market picked a high-value use
case, wired it up, validated it and expanded, rather than designing an ontology first (F-30), and
phased rollout beats cutover (F-34). So Phase 0 must be genuinely useful on its own — a working OEE
and downtime use case on one line — and Phase 1 must be what wins the second line and the fiftieth.

---

## Implementation plans

Plan 1 (`mvp/plan-1-foundations.md`) covers the gateway-to-historian pipeline of Phase 0 in
task-by-task detail. The original document positioned itself as one of five plans and named the
other four; those were never written, and they should be written **at the start of the phase they
serve**, from the requirements above, rather than up front:

| Plan | Covers | Written at |
| --- | --- | --- |
| 1. Foundations | Contracts, local stack, test server, gateway, historian, drills, load tests | Done |
| 2. Modelling and namespace | Type system, transforms, event rules, event-time KPIs, namespace authority, contract v1 | Start of Phase 0 modelling work |
| 3. Control plane and configuration | Revisions, validation, deploy, browse, fleet | Start of Phase 0 control-plane work |
| 4. UI and consumers | Explorer, model and mapping editors, health, control API, webhooks | Start of Phase 0 UI work |
| 5. Governance | Registry, compatibility, subscribers, lineage, review, audit, RBAC | Start of Phase 1 |
| 6. Open interfaces | i3X, MCP, Kafka, Sparkplug bridge | Start of Phase 2 |
| 7. Federation | Bridges, central registry, fleet at scale | Start of Phase 3 |

Writing a detailed task plan more than one phase ahead of the work wastes it: Plan 1 itself needed
revision from this review before any of it was executed.
