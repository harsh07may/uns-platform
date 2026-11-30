# API and Extensibility Strategy

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30
**Replaces:** "Webhook and REST read API, both authenticated (API keys for the MVP)" in
`docs/mvp/mvp-design.md` §Components 4 (gap I-3.7)

---

## 1. Strategy

**Adopt the standard for consumption; own only the configuration surface.**

Four interfaces, each with one job and no overlap:

| Interface | Job | Origin |
| --- | --- | --- |
| **MQTT 5** | Real-time streaming to anything that can subscribe | Standard |
| **i3X 1.0 REST** | Discovery, typed reads, history, managed subscriptions | **Adopted standard** (CESMII) |
| **MCP** | Agent access: browse, look up, query — read-only, audited | **Adopted standard** (reference server from CESMII) |
| **Control REST** | Configuration: models, contracts, mappings, gateways, revisions, reviews | Ours |

The strategic point is the split. i3X is explicitly a consumption API for platforms that have
already contextualised their data, and does not cover modelling or configuration (F-20). So
consumption — where portability and lock-in objections live — runs on an open standard with a
public conformance suite, and configuration — where our differentiation lives — is ours to design.

Why adopt rather than invent: i3X 1.0 is production-ready, MIT-licensed, backed by 44+ technology
providers, and ships an Implementation Guide, OpenAPI specification, automated conformance test
suite, Python client and reference MCP server (F-17). Writing a bespoke REST API would cost more,
convince fewer buyers, and forfeit the one thing that cannot be self-asserted: a conformance badge
issued by someone else. An analyst assessment puts it sharply — openness through APIs and MCP
servers now matters more to a platform's value than its features or interface (F-26).

Recorded as ADR-0005.

---

## 2. MQTT — the streaming interface

Plain MQTT 5, JSON payloads, the envelope in `namespace-and-contracts.md` §3. No SDK required, no
proprietary extension, no broker-specific feature.

| Property | Choice |
| --- | --- |
| Protocol | MQTT 5. MQTT 3.1.1 clients work for subscription but lose reason codes and session expiry control |
| Payload | JSON. Debuggable with `mosquitto_sub` and readable without tooling, which matters more at this scale than bytes on the wire. Revisit per-plane only if profiling shows it matters |
| QoS | 1 for all publication. QoS 2 doubles round trips to solve a problem our sequence numbers and idempotent writes already solve |
| Retention | By class (`namespace-and-contracts.md` §2.5) |
| Authorisation | Namespace-scoped grants compiled to broker ACLs (`security-and-governance.md` §4.4) |
| Browser access | MQTT over WebSockets, short-lived read-only token |

Consumers subscribe by contract version — `uns/v1/acme/lab/+/+/state/conveyor_v1/#` — which is the
practical payoff of putting the major version in the topic.

---

## 3. i3X 1.0 — the consumption API

### 3.1 Conformance target

**Full 1.0 Compliance**, verified by the public conformance test suite and re-verified in CI on
every release. Starting at "1.0 Compatible" is the fallback if subscription work slips, but the
badge is most of the value, so the gap should be closed inside the same phase (OQ-8).

### 3.2 Endpoint mapping

Our implementation of the i3X required surface (F-18):

| i3X endpoint | Required | Our implementation |
| --- | --- | --- |
| `GET /info` | yes, unauthenticated | `specVersion` 1.0, server name and version, capability flags per §3.3 |
| `GET /namespaces` | yes | One entry per namespace profile root the caller may read |
| `GET /objecttypes` | yes | Asset types, schema from the published contract |
| `POST /objecttypes/query` | yes | By `elementId`, bulk |
| `GET /relationshiptypes` | yes | `hierarchy`, `composition`, and each declared association name |
| `POST /relationshiptypes/query` | yes | By `elementId`, bulk |
| `GET /objects` | yes | Assets within the caller's scope |
| `POST /objects/list` | yes | By `elementId`, bulk |
| `POST /objects/related` | yes | Relationship traversal, depth-bounded, HTTP 206 when the server limit truncates |
| `POST /objects/value` | yes | Current attribute values with `quality`, `timestamp`, `isComposition`, honouring `maxDepth` |
| `POST /objects/history` | yes | Time-ranged values from TimescaleDB |
| `POST /subscriptions` + `/list` `/delete` `/register` `/unregister` | yes | Backed by broker subscriptions, `clientId` required |
| `POST /subscriptions/sync` | yes | Sequence-number acknowledgement; HTTP 206 on queue overflow |
| `POST /subscriptions/stream` | optional | SSE. Implement — we already have the stream |
| `PUT /objects/value` | optional | **Not implemented.** HTTP 501. Read-only platform (ADR-0012) |
| `PUT /objects/history` | optional | **Not implemented.** HTTP 501 |
| graph relationships | optional | **Implemented.** Associations are first-class in our model (`domain-model.md` §3.5) |

Note the two 501s: i3X requires HTTP 501 rather than 404 for an unimplemented optional endpoint
(F-19), which is exactly how a read-only platform should advertise itself — the capability flags in
`/info` tell a client before it tries.

### 3.3 Capability advertisement

```json
{
  "specVersion": "1.0",
  "serverName": "<platform name>",
  "serverVersion": "<semver>",
  "capabilities": {
    "query":     { "history": true },
    "update":    { "current": false, "history": false },
    "subscribe": { "stream": true },
    "relationships": { "graph": true }
  }
}
```

### 3.4 Conventions we inherit, and the quality mapping

Response envelope `{success, result}`; failures as RFC 9457 problem details in `responseDetail`;
bulk responses as `{success, results: [...]}` with top-level `success` false if any item failed and
results matching request order and size; HTTP 206 for server-imposed truncation; semantic versioning
with `/v1` changing only on a breaking change (F-19).

Our domain model was designed against this surface so the projection is mechanical
(`domain-model.md` §6). One translation is needed, for staleness, which i3X has no concept of:

| Our state | i3X `quality` | Reasoning |
| --- | --- | --- |
| `good`, not stale | `Good` | Direct |
| `good`, stale | `Uncertain` | Honest projection of "possibly valid, currency unknown" into the available vocabulary — reporting `Good` would hide a disconnected source |
| `uncertain` | `Uncertain` | Direct |
| `bad` | `Bad` | Direct |
| `good_no_data` | `GoodNoData` | Direct |

The richer `(quality, stale, reason)` triple remains available on MQTT and in the control API, so
nothing is lost for consumers that want it.

---

## 4. MCP — the agent interface

Read-only, scoped by the same RBAC as any other consumer, every invocation audited
(`security-and-governance.md` §7).

| Tool | Purpose |
| --- | --- |
| `browse_namespace` | List assets and topics under a location path within scope |
| `describe_asset` | Asset, its type, its contract, its attributes with units, ranges and descriptions |
| `get_contract` | Full contract schema and version for an asset type |
| `read_current` | Current values for named attributes |
| `read_history` | Time-ranged history with aggregation |
| `find_assets` | Search by type, location, attribute presence or relationship |
| `explain_value` | Lineage for a value: contract, model revision, transform chain, raw source |

`explain_value` is the one with no obvious equivalent elsewhere, and the one that makes agent output
checkable: an agent that reports a number can also report where it came from.

Design notes that make this work rather than merely exist:

- **Contracts are the agent's context.** Units, engineering ranges and descriptions come from the
  contract, which is what stops an agent misreading a value — the "context engineering" gap the
  analysts identify as the real problem (F-25).
- **No tool mutates anything.** Not configurable.
- **Results are bounded.** Row and byte caps per call, with pagination, so an agent cannot pull the
  whole historian into a context window by accident.
- **Narrow default scope.** No "all namespaces" default grant.

The CESMII reference MCP server (F-17) is the compatibility baseline: where its tool shapes overlap
ours, match them, so an agent written against one i3X platform works against ours.

---

## 5. Control REST API — ours

The configuration surface i3X does not cover. REST, JSON, OpenAPI-documented, versioned at `/api/v1`.

| Resource | Operations |
| --- | --- |
| `/asset-types` | CRUD on drafts; validate; show resolved inherited shape |
| `/asset-types/{id}/contracts` | List versions; **classify** a proposed diff; publish; deprecate; retire |
| `/contracts/{id}/subscribers` | Observed consumers of a version |
| `/contracts/{id}/impact` | Impact analysis for a proposed change |
| `/assets` | CRUD; bulk import |
| `/relationships` | CRUD on typed edges |
| `/bindings` | CRUD; **preview** against live data |
| `/namespace-profiles` | CRUD; validate a location path |
| `/namespace/topics` | The namespace index with freshness and staleness |
| `/gateways` | Inventory, health, config revision, deploy state |
| `/gateways/{id}/browse` | Browse a source's address space through the gateway |
| `/gateways/{id}/config` | Revisions; deploy; rollback |
| `/revisions` | History, diff, review, approve, roll back — any artefact |
| `/quarantine` | List, inspect, replay |
| `/lineage` | Backwards provenance and forwards impact |
| `/audit` | Query and export |
| `/slo` | Current state and burn |
| `/principals`, `/grants` | Identity and authorisation administration |

Conventions, chosen to match i3X where it is reasonable so one client library style works across
both: bearer-token auth; cursor pagination; RFC 9457 problem details; `If-Match` on mutations of
versioned artefacts to prevent lost updates; `Idempotency-Key` on publish and deploy.

Two endpoints carry disproportionate product weight. `/bindings/preview` is what makes contracts
feel like assistance rather than bureaucracy, by showing the transformed value before anything is
published — the mitigation for the principal adoption risk
(`../product/vision-and-positioning.md` §8). `/contracts/{id}/impact` is the governance
differentiator in API form.

---

## 6. Webhooks

For systems that cannot subscribe to MQTT, which is most enterprise software.

| Property | Specification |
| --- | --- |
| Subscription | Namespace topic pattern plus optional contract version filter |
| Delivery | HTTP POST, JSON array of envelopes, batched by size or time |
| Signing | HMAC-SHA256 over the raw body in a signature header, with a timestamp to prevent replay |
| Retry | Exponential backoff with jitter, bounded attempts, then dead-letter with an alert |
| Ordering | Per topic within a batch; not guaranteed across batches — stated plainly, because a consumer that needs strict order should subscribe to MQTT |
| At-least-once | Duplicates possible on retry; `(topic, ts, seq)` lets the receiver deduplicate |

Deliberately thin. Webhooks are a delivery mechanism, not an integration platform
(`capability-model.md` §6).

---

## 7. CLI and config-as-code

Every control-plane artefact exports to and imports from YAML. This is simultaneously the GitOps
story, the environment-promotion mechanism, the integrator's repeatability tool and the concrete
answer to the lock-in objection: everything a customer creates is readable without us.

```
uns contract diff conveyor@1.2.0 conveyor@2.0.0   # classification + impact
uns contract check ./contracts/                   # CI gate: fails on undeclared breaking change
uns export --all > site.yaml
uns apply -f site.yaml --dry-run
uns gateway browse gw1 plc1 --filter Conveyor
uns binding preview --asset conveyor1 --attribute speed
uns lineage explain uns/v1/acme/lab/assembly/line1/kpi/line_v1/oee
uns slo status
```

`uns contract check` in the customer's CI is the highest-leverage command: it moves contract
governance left, so a breaking change fails a pipeline instead of breaking a consumer.

---

## 8. Extensibility

Where third parties may extend the platform, and where they may not.

| Extension point | Mechanism | Status |
| --- | --- | --- |
| **Protocol adapters** | Connector SDK against a stable gateway adapter interface; out-of-process, so a faulty adapter cannot destabilise the outbox | Phase 3 |
| **Transforms** | Declarative kinds first; sandboxed expressions as the escape hatch | Phase 1 |
| **Egress sinks** | Sink interface: webhooks and Kafka first-party, others pluggable | Phase 2 |
| **Context sources** | Pull adapter interface for SQL, REST, MES | Phase 1 |
| **Type libraries** | Asset types and contracts as importable YAML bundles | Phase 2 |
| **Dashboards** | Grafana dashboards as shipped definitions, not code | Phase 1 |
| **Arbitrary code in the data plane** | **Not offered.** A reliability and security liability in a hot path whose guarantee is the product | Rejected |
| **Database schema extension** | **Not offered.** The schema is ours; the API is the contract | Rejected |

The connector SDK is the strategic one: breadth is where Kepware and Apache PLC4X already win
(F-22), and an SDK scales further than an in-house driver team ever will.

---

## 9. Versioning and deprecation

| Surface | Versioning | Deprecation |
| --- | --- | --- |
| i3X | `/v1`, per the spec | Follows the spec |
| Control REST | `/api/v1`; additive changes unversioned | 6 months' notice, `Deprecation` and `Sunset` headers |
| MQTT envelope | `uns/v1` plane prefix | A breaking envelope change is a new plane version, both published during migration |
| Contracts | Semantic version per contract | `namespace-and-contracts.md` §4.3 |
| CLI | Tracks the platform | Flags deprecated for one minor release before removal |
| Connector SDK | Independent semantic version | N-2 adapter compatibility |

---

## 10. What we deliberately do not build

| Not built | Why |
| --- | --- |
| GraphQL API | i3X is the standard; a second read API splits effort and conformance |
| gRPC API | Nothing in the consumer set asks for it; MQTT covers low-latency streaming |
| OPC UA server exposing the namespace | Would make us a source as well as a namespace, inverting the architecture |
| Language SDKs beyond generated types | i3X already ships a Python client; our value is conformance, not another SDK |
| Plugin marketplace | Attractive network effect, worthless before the registry is proven in production |
| Embedded scripting runtime | See §8 |
