# Product Scope and Boundaries

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30

This document is the artefact to point at when someone asks for a feature. It defines what is in
the platform, what is deliberately outside it, and how the things outside it connect.

---

## 1. The product boundary in one sentence

**We own the path from an industrial signal to a governed, contracted, queryable namespace — and
nothing on either side of it.** Below us: controllers, sensors and their protocols. Above us:
applications, dashboards, analytics, MES and AI. Beside us: the broker that distributes and the
database that stores.

```
   OUTSIDE (below)          INSIDE (ours)                      OUTSIDE (above)
 ┌──────────────────┐  ┌──────────────────────────────┐  ┌──────────────────────┐
 │ PLCs, sensors,   │  │ Edge gateway                 │  │ Dashboards (Grafana) │
 │ drives, meters   │─▶│   protocol adapters, outbox  │  │ MES / MOM / ERP      │
 │ OPC UA servers   │  │ Modelling and context engine │─▶│ Analytics, ML, BI    │
 │ SCADA historians │  │ Contract registry + registry │  │ AI agents (via MCP)  │
 │ MES / ERP (read) │  │   governance and audit       │  │ Lakehouse via Kafka  │
 └──────────────────┘  │ Namespace (topic authority)  │  │ Operator apps        │
                       │ i3X / MCP / MQTT interfaces  │  └──────────────────────┘
                       │ Historisation schema + sink  │
                       └───────────┬──────────────────┘
                                   │ BESIDE (pluggable infrastructure, not built)
                                   ▼
                       MQTT broker (Mosquitto / EMQX / HiveMQ)
                       TimescaleDB (Postgres)  ·  Grafana  ·  OIDC provider
```

---

## 2. In scope — the platform's own capabilities

Grouped as in `docs/architecture/capability-model.md`, which records the core-versus-integrate
decision and the dependencies for each.

| Area | In scope |
| --- | --- |
| **Connectivity** | OPC UA client (deep and correct, including security, browsing, subscriptions, reconnect); a connector SDK and a small set of first-party adapters beyond OPC UA from Phase 3; pull adapters for SQL and REST as context sources. |
| **Ingestion** | Edge subscription and sampling, edge-side derivation (counters from signal edges), durable on-disk outbox, ordered replay, per-source sequencing, clock-skew detection. |
| **Namespace** | The topic convention and its authority: reserved planes, namespace profiles (ISA-95 by default), variable-depth location paths, reservation and collision prevention, discovery, and a browsable namespace index. |
| **Information modelling** | Asset types with inheritance and composition, attributes with data types, units and engineering ranges, event and KPI definitions, typed relationships, instances bound to location paths. |
| **Contextualisation** | Declarative transforms (scale, offset, unit conversion, enum and bit decoding, expression), event rules (edge, threshold, counter delta), event-time windowed aggregation and KPIs including ISO 22400 definitions, enrichment joins from pulled context sources, staleness marking. |
| **Governance** | Contract registry with semantic versioning and compatibility classification; publish-time validation and quarantine; consumer tracking per contract version; migration and retirement workflow; lineage graph both directions; immutable revisions with diff, review and rollback; audit log. |
| **Distribution** | Publication into the namespace with correct retention semantics per class; namespace-scoped subscription authorisation; signed, retried webhooks; egress connectors to Kafka and cloud sinks. |
| **Security** | OIDC for humans, X.509 for services, scoped tokens for programmatic access; RBAC with namespace-scoped grants; broker ACL generation from those grants; secret handling; certificate lifecycle; audit trail; IEC 62443-shaped deployment guidance. |
| **Platform management** | Configuration as immutable revisions; desired/reported config distribution to gateways; last-good fallback; gateway fleet inventory and deploy status; environment promotion; config export and import as code. |
| **Observability** | Service metrics and health; data observability (freshness, completeness, conformance, gaps) as SLOs; structured logs; control-plane tracing; a defined alerting surface. |
| **Developer experience** | i3X 1.0 server; MCP server; control-plane REST API; CLI; config-as-code; generated client types from contracts; published OpenAPI. |
| **User experience** | Namespace explorer, model and contract editor, mapping editor with live preview, contract diff and review, gateway and fleet health, audit browser, lineage view. |
| **Historisation** | The time-series schema, the idempotent ingest sink, retention and compaction policy, and the history read path. **Not the storage engine.** |

---

## 3. Out of scope — permanent non-goals

These are not "later". They are architectural boundaries, and crossing one is a strategy change
requiring an ADR.

| Not building | Why | What to use instead |
| --- | --- | --- |
| **MQTT broker** | Commodity, well served, and a broker is a hard product to get right. Staying broker-agnostic also makes a HiveMQ or EMQX estate a deployment target rather than a competitor (F-22, F-23). | Mosquitto, EMQX, HiveMQ |
| **Time-series storage engine** | Commodity. We add value in the schema and the ingest guarantees, not the B-tree. | TimescaleDB; ClickHouse or QuestDB if scale demands |
| **SCADA / HMI** | Deep, mature, licensed market. We are the data layer such systems read (F-22's application providers). | Ignition, Siemens, AVEVA, Rockwell |
| **MES / MOM** | Different product, different buyer, different implementation cycle. We consume work orders, shift schedules and quality codes as *context*; we do not own them (F-21). | Customer's existing MES |
| **BI / dashboards / charting** | A product in itself, and the customer already has one. | Grafana, Power BI, the corporate stack |
| **Flow-authoring canvas** | Node-RED, FlowFuse and Crosser compete on exactly this and it is a full product (F-22). It also pulls us toward "integration tool" rather than "governed namespace". | Node-RED / FlowFuse alongside us |
| **Analytics / ML platform** | We are the governed input to one. | Databricks, Snowflake, Seeq, TrendMiner |
| **OT security monitoring** | A separate discipline with its own regulatory drivers (F-16). | Claroty, Nozomi, Dragos |
| **Protocol driver breadth as a headline** | Kepware and Apache PLC4X win on count. Depth on OPC UA plus an SDK is the better use of our engineering. | Kepware, PLC4X, or our connector SDK |
| **Device management / provisioning** | Fleet management of *our gateway* is in scope; managing the customer's devices is not. | Customer's OT asset management |
| **Closed-loop control or PLC write-back** | Read-only is a security property, a liability boundary and a deployment accelerant. Revisiting it is a company-level decision (OQ-6, ADR-0012). | Not offered |

---

## 4. Deferred — in the roadmap, not in the MVP

Distinguished from section 3: these are intended, just not yet. Full sequencing in
`docs/roadmap.md`.

| Deferred | Target phase | Why not now |
| --- | --- | --- |
| Protocols beyond OPC UA (Modbus TCP, EtherNet/IP, S7 native, MTConnect) | Phase 3 | The MVP's equipment speaks OPC UA. Breadth before depth produces a shallow adapter layer that is hard to fix later. |
| Sparkplug B egress bridge | Phase 2 | Needed to interoperate with Ignition and Cirrus Link estates, which are large (F-22). Not needed to prove the product, and its topic model fights ours (F-13, ADR-0006). |
| Multi-site federation and enterprise namespace | Phase 3 | The governance and authorisation models must be federation-shaped from the start (they are), but the bridging, central registry and fleet UI are substantial (F-32). |
| Multi-tenancy | Phase 4 / not committed | Needed only for a hosted offering. Namespace-scoped RBAC is the forward-compatible foundation. |
| High availability and broker clustering | Phase 3 | A single site tolerates a restart if no data is lost — which the outbox already guarantees. HA is an operational requirement at enterprise scale. |
| Graph query over relationships | Phase 4 / not committed | Typed relationships are modelled from Phase 1 because edges are cheap to store. A query engine without a named business problem is what the analyst explicitly warns against (F-24). |
| Cloud-hosted SaaS | Not committed | The data is in a plant behind a firewall. Self-hosted first; hosted control plane is a commercial decision (OQ-7). |
| Contract marketplace / shared library | Phase 4 | Attractive network effect, but worthless until the registry and versioning are proven in production. |

---

## 5. Integration points — how the outside connects

Detailed contracts in `docs/architecture/integration-and-system-boundaries.md`. Summary of the
direction and mechanism of every boundary crossing:

| Boundary | Direction | Mechanism |
| --- | --- | --- |
| Controllers and OPC UA servers | inbound, read-only | OPC UA client; outbound TCP from gateway, never inbound to the OT zone |
| Context systems (MES, ERP, SQL, REST) | inbound, read-only | Scheduled or triggered pull adapters; enrichment joins |
| MQTT broker | bidirectional | Plain MQTT 5 over TLS; we are a client, the broker is infrastructure |
| Applications and dashboards | outbound | MQTT subscribe, i3X REST, SQL on the historian |
| AI agents | outbound, read-only | MCP server, RBAC-scoped, audited |
| Enterprise data platform | outbound | Egress connectors to Kafka, then the customer's lakehouse (never OT direct to lakehouse) |
| Event-driven systems | outbound | Signed, retried webhooks |
| Identity provider | inbound | OIDC / OAuth 2.0 |
| Monitoring stack | outbound | Prometheus `/metrics`, structured JSON logs, OTLP traces on the control plane |
| Configuration source of truth | bidirectional | Platform database is authoritative; full export/import as code for GitOps |

---

## 6. Open questions

Owner decisions that affect scope. Carried from the MVP design plus those raised by the review in
`docs/research/gap-analysis.md` §8.

| # | Question | Blocks | Owner |
| --- | --- | --- | --- |
| OQ-1 | Partner: will they add part and reject counters in the PLC? Confirm the OPC UA runtime licence on both PLCs. | Phase 0 counting accuracy | Harsh |
| OQ-2 | Partner: second station's controller model and firmware; air-pressure tag, units and normal range; measured ideal cycle time. | Phase 0 demo content | Harsh |
| ~~OQ-3~~ | ~~Does the "no duplicates" guarantee extend to the UNS plane?~~ **Closed 2026-11-30: yes, and it is required rather than optional.** Without a per-publisher sequence, a recomputed KPI collides with the original on the dedup key and is silently discarded — a correctness bug, not a weaker guarantee. Reasoning in [`../architecture/namespace-and-contracts.md`](../architecture/namespace-and-contracts.md) §3.1. | — | — |
| ~~OQ-4~~ | ~~Accept the single-language recommendation (Go + TypeScript, dropping Rust)?~~ **Closed 2026-11-30: accepted.** [ADR-0010](../decisions/adr-0010-go-and-typescript.md) applied throughout, including Plan 1. | — | — |
| ~~OQ-5~~ | ~~Target customer site size?~~ **Closed 2026-11-30: a mid-tier plant** — 10,000 tags, 1,000 changes/s, 90-day retention, 2–4 gateways. The baselines were derived from exactly this assumption, so they are confirmed rather than changed. See [`../requirements/non-functional-requirements.md`](../requirements/non-functional-requirements.md) §1.1. | — | — |
| OQ-6 | Is read-only permanent or a Phase 4+ capability? | Positioning, ADR-0012 | Harsh |
| OQ-7 | Commercial model: open core, source-available, or closed? Affects the value of the i3X/MCP bet and whether the connector SDK is a community play. | Phase 2 | Harsh |
| OQ-8 | Do we commit to i3X **Full 1.0 Compliance** (including subscriptions with sequence-number sync) in Phase 2, or start at "1.0 Compatible" and close the gap in Phase 3? | Phase 2 scope, ADR-0005 | Harsh |
| OQ-9 | The scripted OPC UA test server is Python + `asyncua` — a mature server, no compiled toolchain, and it ships in no artefact. Alternatives: keep it in Rust with `async-opcua-server` as one isolated CI-only crate, or move to `gopcua`'s server package once it stabilises. Low stakes; the scenario format, CLI and tests are identical either way. | Phase 0 Task 3 | Harsh |
