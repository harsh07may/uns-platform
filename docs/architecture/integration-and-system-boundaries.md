# System Boundaries and Integration Points

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30

Every place the platform meets something it does not own: the direction of the dependency, the
mechanism, the failure behaviour, and who owns the contract. `../product/scope-and-boundaries.md`
decides *what* is outside; this document specifies *how* the outside connects.

---

## 1. Boundary inventory

| # | Boundary | Direction | Mechanism | Contract owner |
| --- | --- | --- | --- | --- |
| B1 | OPC UA servers (PLCs, gateways, simulators) | inbound, read-only | OPC UA client, outbound TCP from gateway | External |
| B2 | Other industrial protocols | inbound, read-only | Connector SDK (Phase 3) | External |
| B3 | Context systems (MES, ERP, SQL, REST) | inbound, read-only | Scheduled/triggered pull | External |
| B4 | MQTT broker | bidirectional | MQTT 5 / TLS, we are a client | Standard |
| B5 | Postgres + TimescaleDB | outbound | SQL; schema is ours | **Ours** |
| B6 | Identity provider | inbound | OIDC / OAuth 2.0 | Standard |
| B7 | Streaming consumers | outbound | MQTT subscribe | **Ours** (envelope) |
| B8 | API consumers | outbound | i3X 1.0 REST | Standard (CESMII) |
| B9 | AI agents | outbound, read-only | MCP | Standard |
| B10 | Event-driven consumers | outbound | Signed, retried webhooks | **Ours** |
| B11 | Enterprise data platform | outbound | Kafka egress (Phase 2) | **Ours** (envelope) |
| B12 | Sparkplug B estates | outbound | Sparkplug bridge (Phase 2) | Standard (Eclipse) |
| B13 | Dashboards | outbound | SQL on history, MQTT-WSS live | **Ours** (schema) |
| B14 | Monitoring stack | outbound | Prometheus `/metrics`, JSON logs, OTLP | Standard |
| B15 | Enterprise data catalog | outbound | Contract and lineage export (Phase 3) | External |
| B16 | Secret store | inbound | Env vars, then external store (Phase 2) | External |
| B17 | Certificate authority | bidirectional | X.509 issuance and rotation | External |
| B18 | Git / CI | bidirectional | Config-as-code, `uns contract check` | **Ours** (YAML) |

---

## 2. Inbound boundaries

### B1 — OPC UA servers

| Aspect | Specification |
| --- | --- |
| Direction | Gateway initiates. Never inbound to the OT zone |
| Operations used | `CreateSession`, `Browse`, `CreateSubscription`, `CreateMonitoredItems`, `Read` |
| Operations **never** used | `Write`, `Call`, `AddNodes`, `DeleteNodes` — absent from the binary and verified by test (ADR-0012) |
| Security | `Basic256Sha256` Sign & Encrypt, read-only account, mutual certificate trust |
| Failure behaviour | Reconnect with exponential backoff 1 s → 30 s; re-subscribe; report source state on health; mark affected attributes stale |
| Known external constraints | Tags must be flagged accessible from HMI/OPC UA in the PLC project; the server may need a runtime licence (F-12); older firmware may support only read and subscribe; a server may expose a flattened proprietary view rather than companion-specification models, which limits modelling value (F-11) |
| Our dependency | We tolerate a slow, licence-limited or poorly-modelled server. We do not require the customer to change the PLC program — though asking them to add counters is the more reliable fix where they will |

### B3 — Context systems

| Aspect | Specification |
| --- | --- |
| Direction | Platform pulls. Never a push endpoint we expose for MES |
| Mechanism | SQL query or REST call on a schedule or an event trigger, result cached for enrichment |
| Typical content | Shift schedules, work orders, product and material master, quality codes — the context the market says is where differentiation lies (F-21) |
| Failure behaviour | Enrichment degrades: the attribute publishes without the enrichment field, flagged, rather than blocking the stream. Non-conforming results quarantine like any other contract violation |
| Boundary discipline | Read-only, and strictly enrichment. The moment we write back to an MES we are an integration platform, which is an explicit non-goal |

### B6 — Identity provider

Authorisation decisions are always ours; only authentication is delegated. Group or role claims map
to platform roles. **Failure behaviour:** existing sessions and service certificates continue
working if the IdP is unreachable — a plant must not lose its data platform because a corporate IdP
is down. A local break-glass admin exists for disaster recovery, and its use is alerted loudly
(`security-and-governance.md` §3).

---

## 3. Outbound boundaries

### B7 — Streaming consumers (our most important published contract)

Plain MQTT 5, JSON, the envelope in `namespace-and-contracts.md` §3, authorised by
namespace-scoped grants compiled into broker ACLs. **No consumer has write access to any plane.**

The stability promise: the envelope is versioned by the `uns/v1` plane prefix and the payload shape
by the contract's major version in the topic. A consumer that subscribes to
`uns/v1/.../state/conveyor_v1/#` is guaranteed that nothing under that prefix changes shape
incompatibly — which is the whole point of the design.

### B8 — API consumers

i3X 1.0, Full Compliance target, per `api-and-extensibility.md` §3. The two optional write endpoints
return HTTP 501 and `/info` advertises `update.current: false`, so a client knows before it tries.

### B11 — Enterprise data platform

Kafka egress, Phase 2. The architectural note worth repeating: there is **no direct OT-to-lakehouse
path**, because that route recreates reverse ETL at plant scale. The namespace is the integration
point and Kafka is the highway (F-10 boundary discussion). Contracts travel with the data so the
downstream schema is derived rather than hand-maintained.

### B12 — Sparkplug B estates

A bridge, not our canonical model. Sparkplug's `spBv1.0/group/msgtype/node/device` layout gives two
usable hierarchy levels against our eight, and Protobuf payloads against our debuggable JSON
(F-13, F-14). The bridge maps a namespace subtree into group and edge-node identifiers with a
documented, lossy, configurable projection — and the lossiness is stated plainly rather than
glossed. Justification: Ignition and Cirrus Link estates are large and are a distribution channel
(ADR-0006).

### B13 — Dashboards

Two paths, both deliberate: SQL directly on the history schema for historical panels, and MQTT over
WebSockets for live values. SQL access is an acknowledged escape hatch — it bypasses our
authorisation model and is invisible to subscriber tracking
(`namespace-and-contracts.md` §4.5). It stays because forbidding it would make the platform
less useful than a historian, and because it is a genuine lock-in answer. The history schema is
therefore a **published contract** with a documented migration policy, not an internal detail.

---

## 4. Infrastructure boundaries

### B4 — MQTT broker

| Aspect | Specification |
| --- | --- |
| Our role | Client only. We never embed or fork a broker |
| Required features | MQTT 5, TLS with client certificates, ACLs, persistence, retained messages, last-will, persistent sessions with configurable expiry, bounded queueing for disconnected sessions |
| Features we must not require | Clustering, a rule engine, bridging (until Phase 3), or any vendor-specific extension |
| Supported | Mosquitto (single site), EMQX and HiveMQ (scale and clustering) |
| ACL management | Generated from grants (`security-and-governance.md` §4.4), with drift detection against the running configuration |
| Failure behaviour | Gateway buffers; platform reconnects with persistent session; retained state recovered from broker persistence; completeness record shows no gap if recovery was clean |
| Portability test | Every broker-facing feature must work on Mosquitto. If it does not, it is not a platform feature |

### B5 — Postgres and TimescaleDB

Two logical schemas in one instance: `control` (models, contracts, mappings, revisions, grants,
lineage, audit, quarantine) and `history` (hypertables). One instance because a single site should
not operate two databases and the control plane is small; separable by configuration when scale
demands.

The history schema is published (see B13). The control schema is private — the API is its contract.

### B14 — Monitoring

Export only. We expose `/metrics`, structured logs and control-plane OTLP traces, and ship Grafana
dashboard definitions. We run no monitoring server, store no metrics long-term beyond the
`sys/v1/metrics` samples the historian captures for the MVP, and define SLOs without routing their
alerts (`observability-and-operations.md` §3.6).

---

## 5. Failure behaviour summary

What happens when each boundary fails. The table is the real test of whether the architecture is
sound: nothing external should be able to cause data loss.

| Boundary fails | Platform behaviour | Data loss |
| --- | --- | --- |
| B1 OPC UA server down | Reconnect with backoff; source marked disconnected; attributes marked stale; completeness record notes the gateway was present and the source was not | None — there was nothing to collect |
| B4 Broker unreachable from gateway | Outbox absorbs, ordered replay on recovery | **None**, until the cap is reached — then oldest dropped, counted, alerted, and recorded honestly in the completeness record |
| B4 Broker unreachable from platform | Persistent session queues; reconnect; retained state recovered | None |
| B5 Database unreachable | Sink stops acknowledging MQTT, so the broker queues; back-pressure propagates; control plane returns 503 | None |
| B3 Context system down | Enrichment field omitted and flagged; stream continues | None |
| B6 IdP down | Existing sessions and service certificates continue; new human logins fail | None |
| B10/B11 Consumer or sink down | Retry with backoff, then dead-letter with an alert; the namespace is unaffected | None in the namespace |
| B17 CA unreachable | Existing certificates continue; rotation blocked; expiry alerts escalate | None, until a certificate expires |
| Platform process crashes | Restart; window state restored from the database; persistent session resumes; outbox at the edge was buffering throughout | None |

The single row where loss is possible is a gateway outbox cap exhausted by an outage longer than
its sizing — which is a physics problem, not a design flaw. The design requirement is that it is
bounded, counted, alerted and **reported honestly**, because a completeness record that hides its
own gaps is worse than none.
