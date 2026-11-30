# Reference Architecture

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30
**Companions:** `capability-model.md` (core vs integrate per capability), `domain-model.md`,
`namespace-and-contracts.md`, `deployment-architecture.md`, `security-and-governance.md`,
`observability-and-operations.md`, `api-and-extensibility.md`

---

## 1. Architectural principles

These are the rules that settle arguments. Each is testable against a proposed change.

1. **Two planes, one authority.** A *data plane* moves values with minimal logic and maximal
   durability. A *control plane* decides what the data means. The control plane is the single
   authority for models, contracts, mappings and policy; the data plane never holds configuration
   that is not derived from it.
2. **The namespace is an interface, not a side effect.** Nothing publishes into the namespace except
   through a contract. There is no path that writes an uncontracted topic into `uns/`.
3. **Durability before cleverness.** On every path, a value is persisted locally before it is
   acknowledged upstream and before any transformation. Loss is unrecoverable; latency is not.
4. **Read-only toward the plant.** No component contains a write, call or node-management path
   toward a controller. Enforced in code and tested, not merely intended (ADR-0012).
5. **Infrastructure is replaceable.** Broker, database, identity provider and dashboard are
   dependencies behind interfaces. No feature may require a specific vendor's extension.
6. **Event time, not arrival time.** All aggregation, windowing and ordering use the source
   timestamp. Arrival time is recorded for diagnosis only.
7. **Boundaries where the deployment forces them.** Processes are split when they must deploy, scale
   or fail independently — not to express a diagram. Two deployables today (ADR-0011).
8. **Every stateful decision is a revision.** Models, contracts, mappings and gateway configuration
   are immutable revisions with an author, a time, a diff and a rollback.
9. **Degrade loudly.** Non-conforming or late data is quarantined and counted, never silently
   dropped and never allowed to block the stream. Staleness is published, not hidden.
10. **Simplicity is a constraint, not a preference.** A new service, language, datastore or
    abstraction requires a recorded decision naming the requirement it satisfies.

---

## 2. System context

```
                            ┌─────────────────────────────────────┐
                            │           PEOPLE                    │
                            │  namespace owner · data consumer    │
                            │  platform operator                  │
                            └──────────────┬──────────────────────┘
                                           │ HTTPS (OIDC)
┌──────────────────┐                       ▼
│   OT ZONE        │        ┌──────────────────────────────────────┐
│                  │        │        SITE PLATFORM                 │
│  PLCs / sensors  │        │                                      │        ┌──────────────────┐
│  OPC UA servers  │        │  control plane · data plane · UI     │◀──────▶│  MQTT BROKER     │
│         ▲        │        │  i3X · MCP · REST · webhooks         │  MQTT5 │  (Mosquitto/     │
│         │ OPC UA │        └───────┬───────────────────┬──────────┘  /TLS  │   EMQX/HiveMQ)   │
│         │ (read) │                │                   │                   └────────┬─────────┘
│  ┌──────┴──────┐ │   MQTT 5/TLS   ▼                   ▼                            │
│  │ EDGE        │─┼───────────▶ Postgres          TimescaleDB                        │
│  │ GATEWAY     │ │  outbound   (control plane)    (history)                         │
│  └─────────────┘ │  only                                                            │
└──────────────────┘                                                                  │
                                                                                      ▼
   ┌──────────────────────────────────────────────────────────────────────────────────────────┐
   │  CONSUMERS: Grafana · MES/ERP · lakehouse via Kafka · AI agents via MCP · custom apps    │
   └──────────────────────────────────────────────────────────────────────────────────────────┘

   Trust direction: the OT zone initiates every connection outward. Nothing connects inward.
```

---

## 3. Component architecture

```
┌───────────────────────────────── EDGE GATEWAY (OT zone) ───────────────────────────────────┐
│                                                                                            │
│  ┌──────────────┐   ┌──────────────┐   ┌───────────────┐   ┌──────────────┐  ┌───────────┐ │
│  │ C1 Protocol  │──▶│ C2 Edge      │──▶│ C3 Durable    │──▶│ C4 Ordered   │  │ C5 Config │ │
│  │    adapters  │   │    derivation│   │    outbox     │   │    publisher │  │    agent  │ │
│  │ OPC UA, SDK  │   │ edge counts, │   │ WAL, per-src  │   │ QoS1, resume │  │ desired/  │ │
│  │              │   │ debounce     │   │ seq, cap+count│   │ from unacked │  │ reported  │ │
│  └──────────────┘   └──────────────┘   └───────────────┘   └──────┬───────┘  └─────┬─────┘ │
│  ┌───────────────────────────────────────────────────────────────┐│                │       │
│  │ C6 Gateway health: last-will, source state, clock skew, metrics│                │       │
│  └───────────────────────────────────────────────────────────────┘│                │       │
└───────────────────────────────────────────────────────────────────┼────────────────┼───────┘
                                                      raw/v1/…     │   sys/v1/config│
                                            ┌─────────────────────▼────────────────▼────────┐
                                            │              MQTT BROKER (infrastructure)     │
                                            │   planes: raw/v1 · uns/v1 · sys/v1            │
                                            └──┬─────────────────────┬───────────────────┬──┘
                                               │ raw/v1              │ uns/v1            │
┌──────────────────────────────────────────────▼─────────────────────▼───────────────────▼───┐
│                                   SITE PLATFORM                                            │
│  ── DATA PLANE ─────────────────────────────────────────────────────────────────────────── │
│  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐  │
│  │ D1 Ingest &  │─▶│ D2 Transform │─▶│ D3 Event &   │─▶│ D4 Contract  │─▶│ D5 Namespace │  │
│  │    decode    │  │    engine    │  │    KPI engine│  │    validator │  │    publisher │  │
│  │ raw→samples, │  │ scale, unit, │  │ edge rules,  │  │ validate vs  │  │ retention    │  │
│  │ event-time   │  │ enum, expr   │  │ event-time   │  │ contract;    │  │ class, stale │  │
│  │ ordering     │  │ enrichment   │  │ windows, ISO │  │ quarantine   │  │ marking      │  │
│  └──────────────┘  └──────┬───────┘  │ 22400, state │  └──────┬───────┘  └──────┬───────┘  │
│                           │          └──────────────┘         │                 │          │
│  ┌──────────────┐  ┌──────▼───────┐                    ┌──────▼───────┐  ┌──────▼───────┐  │
│  │ D6 Historian │  │ D7 Context   │                    │ D8 Quarantine│  │ D9 Egress    │  │
│  │    sink      │  │    pull      │                    │    store     │  │    connectors│  │
│  │ idempotent   │  │ SQL/REST/MES │                    │ rejects +    │  │ webhooks,    │  │
│  │ batch COPY   │  │ cache        │                    │ reason       │  │ Kafka, cloud │  │
│  └──────┬───────┘  └──────────────┘                    └──────────────┘  └──────────────┘  │
│         │                                                                                  │
│  ── CONTROL PLANE ──────────────────────────────────────────────────────────────────────── │
│  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐  │
│  │ P1 Model     │  │ P2 Contract  │  │ P3 Namespace │  │ P4 Mapping   │  │ P5 Revision  │  │
│  │    registry  │  │    registry  │  │    authority │  │    registry  │  │    store     │  │
│  │ types, attrs,│  │ versions,    │  │ profiles,    │  │ tag→attribute│  │ immutable,   │  │
│  │ events, KPIs,│  │ compat rules,│  │ reservation, │  │ transforms,  │  │ diff, review,│  │
│  │ relationships│  │ subscribers  │  │ collisions   │  │ bindings     │  │ rollback     │  │
│  └──────────────┘  └──────────────┘  └──────────────┘  └──────────────┘  └──────────────┘  │
│  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐  │
│  │ P6 Lineage   │  │ P7 Identity  │  │ P8 Fleet     │  │ P9 Audit log │  │ P10 Observ-  │  │
│  │    graph     │  │  & authz     │  │    manager   │  │ append-only, │  │  ability     │  │
│  │ both         │  │ OIDC, RBAC,  │  │ inventory,   │  │ who/what/    │  │ metrics,     │  │
│  │ directions   │  │ ACL generator│  │ deploy state │  │ when/diff    │  │ SLOs, health │  │
│  └──────────────┘  └──────────────┘  └──────────────┘  └──────────────┘  └──────────────┘  │
│  ── INTERFACES ────────────────────────────────────────────────────────────────────────── │
│  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐  │
│  │ I1 i3X 1.0   │  │ I2 MCP       │  │ I3 Control   │  │ I4 Web UI    │  │ I5 CLI /     │  │
│  │    server    │  │    server    │  │    REST API  │  │              │  │  config-as-  │  │
│  │ (read/sub)   │  │ (read, RBAC) │  │ (config)     │  │              │  │  code        │  │
│  └──────────────┘  └──────────────┘  └──────────────┘  └──────────────┘  └──────────────┘  │
└────────────────────────────────────────────────────────────────────────────────────────────┘
```

---

## 4. Component responsibilities

### 4.1 Edge gateway

| ID | Component | Purpose | Why necessary | Core / integrate | Depends on |
| --- | --- | --- | --- | --- | --- |
| C1 | Protocol adapters | Connect to OPC UA servers (and later other protocols) with security, browse the address space, subscribe to monitored items with per-item queues, reconnect with backoff. | The only component that touches the control network. Browsing is what makes tag selection a UI action rather than a typing exercise. | **Core** for OPC UA; **SDK** for breadth (F-11, F-12: depth and companion-spec awareness matter more than count) | — |
| C2 | Edge derivation | Derive values the controller does not expose: counts from signal edges, debounce, rate limiting. | Many PLCs keep no counters (the MVP rig does not), and short pulses are lost if derivation happens after transport. Pushing domain logic to the edge is the explicit market direction (F-21). | **Core** | C1 |
| C3 | Durable outbox | Write-ahead queue on local disk; assign a per-source monotonic sequence; cap by size, dropping oldest and counting drops. | The single mechanism that makes "no loss" true. Distinct from QoS, persistent sessions and retained messages, which are routinely confused (F-8, F-35). | **Core** | C1, C2 |
| C4 | Ordered publisher | Publish from the outbox in sequence order at QoS 1, bounded in-flight, acknowledging the outbox only after PUBACK, resuming from the oldest unacknowledged entry. | Ordering plus ack-after-PUBACK is what turns a buffer into a guarantee. Replay must also be rate-aware (F-36). | **Core** | C3, broker |
| C5 | Config agent | Receive the desired configuration, validate it, apply it, report status, and keep the last good configuration locally. | No hand-edited files at the edge; a bad config must not take a gateway offline. | **Core** | P5, broker |
| C6 | Gateway health | Registered last-will; per-source connection state; clock-skew measurement; metrics endpoint. | A lost gateway must be visible immediately, and source timestamps cannot be trusted without skew detection. | **Core** | C1, broker |

### 4.2 Site platform — data plane

| ID | Component | Purpose | Why necessary | Core / integrate | Depends on |
| --- | --- | --- | --- | --- | --- |
| D1 | Ingest and decode | Subscribe to `raw/v1`, decode envelopes, order by event time, drop values older than already-published state. | Event-time correctness is what makes a replay land in the right window instead of corrupting history (principle 6). | **Core** | broker, P4 |
| D2 | Transform engine | Apply the declarative transform chain bound to each attribute: scaling, offset, unit conversion, enum and bit decoding, expressions; join enrichment from D7. | This is the contextualisation layer that turns a tag into meaning — the capability the market competes on (F-2, F-21). | **Core** | D1, D7, P4 |
| D3 | Event and KPI engine | Evaluate event rules (rising/falling edge, threshold, counter delta); maintain event-time windows; compute KPIs including ISO 22400 definitions; derive machine state; persist window state across restarts. | KPIs must be computed once, consistently, close to the source — not recomputed differently by five consumers. Using ISO 22400 makes numbers reconcilable (F-15). | **Core** | D2, P1 |
| D4 | Contract validator | Validate every candidate publication against the contract version that governs its topic; route failures to D8 with a reason. | The mechanism that makes the namespace an enforced interface rather than documentation (principle 2, F-4). | **Core** | P2, D2, D3 |
| D5 | Namespace publisher | Publish to `uns/v1` with the retention semantics of the topic's class; mark attributes stale when a source disconnects and good on recovery; refuse to overwrite newer state during replay. | Retention semantics per class is what lets a new subscriber get current state without a history query (F-7). | **Core** | D4, broker |
| D6 | Historian sink | Subscribe to `raw/v1` and `uns/v1`, batch, and write idempotently into TimescaleDB; acknowledge MQTT only after the commit. | History of the raw plane is what allows a corrected model to be re-run over the past. Ack-after-commit is what prevents loss on sink restart. | **Core** sink and schema; **integrate** the storage engine | broker, TimescaleDB |
| D7 | Context pull | Scheduled or triggered reads from SQL, REST and MES/ERP sources; cache for enrichment. | Shift schedules, work orders, product and quality codes are the context that makes plant data useful, and they live in other systems (F-21). | **Core** adapters; **integrate** the systems | — |
| D8 | Quarantine store | Durably record every rejected publication with its payload, the contract it violated and the reason; expose for review and replay after a fix. | "Degrade loudly" (principle 9). Silent drops are how trust in a namespace dies. | **Core** | D4 |
| D9 | Egress connectors | Deliver namespace subtrees onward: signed and retried webhooks, Kafka, cloud sinks, and (Phase 2) a Sparkplug B bridge. | Consumers that cannot subscribe to MQTT still need the data; Kafka is the accepted highway to the enterprise (F-10 boundary note). | **Core** webhooks and Kafka; **integrate** destinations | D5 |

### 4.3 Site platform — control plane

| ID | Component | Purpose | Why necessary | Core / integrate | Depends on |
| --- | --- | --- | --- | --- | --- |
| P1 | Model registry | Store asset types: attributes with data types, units and ranges; event and KPI definitions; typed relationships; inheritance and composition. | A real type system is what defeats the recorded anti-goal of per-rig hard-coded models. Relationship typing maps directly onto i3X's hierarchy / composition / graph distinction (F-19). | **Core** | — |
| P2 | Contract registry | Publish model versions as contracts; classify proposed changes as patch/minor/major; track subscribers per version; drive migration and retirement. | The differentiator (F-4, F-37, F-38). The one place where building rather than integrating a registry is justified, because industrial contracts need unit, range and ISA-95 semantics. | **Core** | P1, P5 |
| P3 | Namespace authority | Own the topic convention: reserved planes, per-site namespace profiles, location-path validation, reservation and collision prevention, namespace index for discovery. | Without a single authority, two teams publish to the same path with different meanings and the namespace silently stops being unified. | **Core** | P1 |
| P4 | Mapping registry | Bind raw tags to model attributes with a transform chain; hold event-rule and KPI parameters per instance. | The bridge between what the gateway saw and what the model means; must be data, not code, or the anti-goal returns. | **Core** | P1, P3 |
| P5 | Revision store | Immutable revisions of every control-plane artefact with author, time, diff, review state and rollback. | Already present in the existing design for gateway config; extending it to models and contracts is what makes change governable. | **Core** | — |
| P6 | Lineage graph | Record and query the derivation relation in both directions: namespace topic ← attribute ← transform ← raw tag ← source ← gateway. | Answers "where did this number come from" and "what breaks if I change this" — the second being the question that makes change safe (gap I-5). | **Core** | P4, D2 |
| P7 | Identity and authorisation | OIDC for people, X.509 for services, scoped tokens for programmatic access; RBAC with namespace-scoped grants; **generate broker ACLs from those grants**. | One policy, one source of truth. Hand-maintained broker ACLs alongside platform roles will drift (gap I-6). | **Core** policy; **integrate** the identity provider | — |
| P8 | Fleet manager | Gateway inventory, desired/reported configuration state, deploy status, version and health per gateway. | Needed from the first multi-gateway site; Litmus Edge Manager is the bar for Phase 3. | **Core** | C5, P5 |
| P9 | Audit log | Append-only record of every control-plane change and authorisation event, with actor, time and diff; exportable. | What a security review asks for, and what F-31 says the market cannot answer. | **Core** | P5, P7 |
| P10 | Observability | Service metrics and health; data observability — freshness, completeness, gap detection, conformance rate — as SLOs; alerting surface. | Service health alone does not tell a plant whether its data is trustworthy. | **Core**; **integrate** Prometheus/Grafana | all |

### 4.4 Interfaces

| ID | Component | Purpose | Why necessary | Core / integrate | Depends on |
| --- | --- | --- | --- | --- | --- |
| I1 | i3X 1.0 server | Implement the i3X required surface for discovery, types, objects, relationships, current values, history and subscriptions. | Portable applications, no lock-in objection, and a public conformance suite that turns a claim into a test (F-17 to F-20, F-26). | **Core** (standard, not invented) | P1, P2, P3, D5, D6 |
| I2 | MCP server | Expose namespace browse, contract lookup, current value and history as read-only tools under the same RBAC. | The emerging interface for agent access (F-25), and the governed half is the unanswered question (F-31). | **Core** | P7, I1 |
| I3 | Control REST API | Configuration: models, contracts, mappings, gateways, revisions, reviews. | i3X is deliberately a consumption API and does not cover configuration (F-20), so this surface is ours. | **Core** | P1–P9 |
| I4 | Web UI | Namespace explorer, model and contract editor, mapping editor with live preview, contract diff and review, fleet health, audit and lineage browsers. | The governance surface *is* the product for the namespace owner. | **Core** | I3 |
| I5 | CLI and config-as-code | Export and import every control-plane artefact; scriptable operations; CI integration for contract compatibility checks. | Makes the platform reviewable in Git and repeatable for integrators; also the lock-in answer. | **Core** | I3 |

---

## 5. Primary data flows

### 5.1 Steady-state ingestion
```
PLC tag change
  → C1 OPC UA subscription notification (source timestamp preserved)
  → C2 edge derivation (optional: edge count, debounce)
  → C3 outbox append, per-source seq assigned, durable before return
  → C4 publish raw/v1/<gw>/<source>/<node> @QoS1 → PUBACK → outbox ack
  → D1 decode, event-time order, staleness check
  → D2 transform chain + enrichment join
  → D3 event rules / window update / KPI recompute
  → D4 validate against governing contract version
       ├─ conforms → D5 publish uns/v1/… with class retention → consumers
       └─ fails    → D8 quarantine with reason, counter incremented, SLO affected
  → D6 historian sink batches both planes, writes idempotently, acks after commit
```

### 5.2 Outage and recovery
```
Broker unreachable
  → C4 publish fails; C3 keeps appending; depth and bytes rise
  → cap reached → oldest dropped and counted (never newest: recent data is more useful)
  → broker returns → C4 resumes from oldest unacked key, in order, rate-aware
  → D1 receives out-of-order-by-arrival but in-order-by-event-time data
  → D3 recomputes affected windows; D5 refuses to overwrite newer retained state
  → D6 idempotent write drops QoS-1 duplicates on the dedup key
  → P10 gap detection confirms completeness for the interval, or records the shortfall
```

### 5.3 Governed model change
```
Author edits a model draft in I4
  → P1 validates the type; P2 classifies the diff (patch | minor | major)
  → P3 checks the resulting topics for collisions and profile conformance
  → P2 lists current subscribers of the affected contract version
  → review and approval recorded in P5; P9 writes the audit entry
  → publish:
      patch/minor → same major-version topics; consumers unaffected
      major       → new <model>_v<n+1> topic path; both versions published during
                    the migration window; retirement later clears retained topics
  → P4 mappings revalidated; D2/D3/D4 pick up the new revision
  → P6 lineage updated
```

---

## 6. What this architecture deliberately omits

| Omitted | Reason |
| --- | --- |
| A message broker implementation | Commodity; replaceable infrastructure (principle 5) |
| A time-series storage engine | Commodity; we own the schema and the sink only |
| A separate stream-processing framework (Flink, Kafka Streams) | The windowing required is modest and bounded; a framework would add an operational dependency and a deployment surface disproportionate to the need |
| A graph database | Typed relationships are stored relationally and exposed through i3X's relationship endpoints. A query engine awaits a named use case (F-24) |
| A workflow or orchestration engine | Outside the boundary; the landscape places orchestration as a separate layer |
| A rules engine for alarms | Plants have alarm systems. We publish the state and events they act on |
| Microservice decomposition of the control plane | Ten components, two deployables. Split when deployment forces it, not before (principle 7, ADR-0011) |
| A plugin runtime inside the data plane | Declarative transforms plus a sandboxed expression evaluator cover the need; arbitrary in-process code in the hot path is a reliability and security liability |

---

## 7. Component-to-requirement trace

| Component | Requirements |
| --- | --- |
| C1–C2 | FR-CONN-1..6, FR-CTX-1 |
| C3–C4 | NFR-REL-1..4 |
| C5, P5, P8 | FR-MGMT-1..8 |
| C6, P10 | FR-OBS-1..9 |
| D1–D3 | FR-CTX-1..8 |
| D4, D8, P2 | FR-GOV-1..8 |
| D5, P3 | FR-NS-1..7 |
| D6 | FR-HIST-1..4 |
| D7 | FR-CTX-5 |
| D9 | FR-API-6..8 |
| P1, P4 | FR-MOD-1..9 |
| P6 | FR-GOV-5..6 |
| P7, P9 | FR-SEC-1..9 |
| I1–I3, I5 | FR-API-1..5, FR-API-9 |
| I4 | FR-UX-1..7 |
