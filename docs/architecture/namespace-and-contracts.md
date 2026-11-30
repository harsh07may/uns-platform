# Namespace Design and Data Contracts

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30
**Supersedes:** `docs/mvp/mvp-design.md` §Topics and payloads (fixes gaps I-1 to I-5, I-9)

This is the specification of the product's central mechanism. If only one document in this
repository is read closely, it should be this one.

---

## 1. Design goals

| Goal | Consequence |
| --- | --- |
| Every topic has a governing contract | No path publishes into `uns/` without validation (principle 2) |
| A consumer can pin a version and not be broken | The contract's major version is addressable in the topic |
| The convention itself can evolve | A version prefix on every plane |
| ISA-95 by default, not by constraint | Variable-depth location paths governed by a namespace profile |
| Broker ACLs expressible by prefix | Reserved, fixed top-level planes |
| Plane classification is deterministic | Three reserved prefixes, never classification by elimination |
| Exploration before modelling | A frictionless raw plane, separately addressed |
| Reversible addressing | Node IDs percent-encoded, decodable back to the original |

---

## 2. Topic structure

### 2.1 Three reserved planes

```
raw/v1/…     what a gateway observed, verbatim.    Addressed by gateway/source/node.
uns/v1/…     what the model means.                 Addressed by plant hierarchy. Contracted.
sys/v1/…     how the platform itself is doing.     Config, health, metrics.
```

The plane names are reserved; a namespace profile may not define a location level that collides
with one. This replaces the previous four roots — `raw/`, a customer-defined `<enterprise>`,
`config/` and `_meta/` — one of which was customer-defined, which made prefix-based broker ACLs and
generic namespace subscriptions impossible to express (gap I-5) and forced the historian to
classify topics by elimination (gap I-9).

### 2.2 The raw plane

```
raw/v1/<gateway-id>/<source-id>/<encoded-node-id>
```
Not retained. QoS 1. One topic per tag. `<encoded-node-id>` percent-encodes `%`, `/`, `+`, `#` and
bytes below 0x20, so an S7 node ID such as `ns=3;s="DB_Main"."Station/1"` becomes a single valid,
unique, reversible segment — the topic always has exactly five levels. This behaviour and its tests
are carried unchanged from the existing plan (Task 6), with only the `v1` prefix added.

Keeping the raw plane separate and gateway-addressed is deliberate and is retained from the original
design: it allows a corrected model to be re-run over historical raw data, and it gives lineage a
stable anchor. It is also the exploration surface — a tag can be seen before anything is modelled,
which is the answer to the principal adoption risk (`../product/vision-and-positioning.md` §8).

### 2.3 The namespace plane

```
uns/v1/<location-path>/<class>/<contract>/<signal-path>
         1..8 segments   │        │          1..n segments
                         │        └─ <asset_type>_v<major>
                         └─ state | event | kpi
```

| Part | Rule |
| --- | --- |
| `uns/v1` | Convention version. Changed only for a breaking change to the convention itself. |
| `<location-path>` | 1 to 8 segments, validated against the site's namespace profile. ISA-95 default: `enterprise/site/area/line/cell`, first two required. The asset's own id is the last segment. |
| `<class>` | `state` — retained, current value. `event` — not retained, one message per occurrence. `kpi` — retained, republished on recomputation. |
| `<contract>` | `<asset_type_id>_v<major>`, e.g. `conveyor_v1`. The major version only; minor and patch changes are compatible by definition and do not change the address. |
| `<signal-path>` | The attribute, event or KPI name, optionally nested for grouping: `motor/current`. |

Examples:
```
uns/v1/acme/lab/assembly/line1/conveyor1/state/conveyor_v1/running
uns/v1/acme/lab/assembly/line1/conveyor1/state/conveyor_v1/speed
uns/v1/acme/lab/assembly/line1/sorter1/event/sorter_v1/part_sorted
uns/v1/acme/lab/assembly/line1/kpi/line_v1/oee
uns/v1/acme/lab/air1/state/utility_v1/pressure
```

Segments are lowercase `[a-z0-9][a-z0-9_-]*`. Lowercase-only because MQTT topics are
case-sensitive and mixed case is a reliable source of near-duplicate topics.

**Why the contract is in the topic.** The alternative is to carry the contract identity in the
payload and keep the topic stable across versions. That is worse in the one case that matters: a
breaking change then silently reshapes the payload under a topic consumers already depend on, which
is precisely the failure a contract exists to prevent. With the major version in the path, a
breaking change arrives on a new address, both versions can be published during a migration window,
and a consumer's subscription expresses the version it was written against. UMH reached the same
conclusion independently (research §4), which is useful corroboration. Recorded as ADR-0004.

**Why only the major version.** Including minor and patch would churn addresses for changes that
are compatible by construction, defeating the purpose. The exact version a message was produced
against travels in the envelope.

### 2.4 The system plane

```
sys/v1/config/<gateway-id>/desired      retained — written by the control plane
sys/v1/config/<gateway-id>/reported     retained — written by the gateway
sys/v1/health/<service-id>              retained — also the registered last-will
sys/v1/metrics/<service-id>             not retained — every 10 s
```

### 2.5 Retention semantics

Retention is a property of the class, not a per-topic choice, because getting it wrong is a
correctness bug rather than a preference. Retained messages carry current state only and are not a
history mechanism (F-7).

| Class | Retained | Why |
| --- | --- | --- |
| `state` | yes | A new subscriber must obtain current state immediately without a history query. |
| `event` | no | An occurrence is not a state; replaying a stale event to a new subscriber would be wrong. |
| `kpi` | yes | Current value of a window. |
| `sys/config/*` | yes | Desired state must survive a gateway restart. |
| `sys/health/*` | yes | A dead service's last-will must be visible to a subscriber that connects afterwards. |
| `sys/metrics/*` | no | A sample, not a state. |

---

## 3. Message envelope

One envelope for the namespace plane, so a consumer writes one parser.

```json
{
  "value": 0.042,
  "quality": "good",
  "stale": false,
  "ts": "2026-11-30T10:15:02.120Z",
  "unit": "ratio",
  "contract": "line@1.2.0",
  "model_rev": 47,
  "seq": 918244,
  "source": ["raw/v1/gw1/plc1/ns%3D3%3Bs%3DDB10.RejectCount"]
}
```

| Field | Required | Notes |
| --- | --- | --- |
| `value` | yes | Scalar or null. Arrays and structures are modelled as composed assets, not nested values. |
| `quality` | yes | `good \| uncertain \| bad \| good_no_data`. See 3.1. |
| `stale` | yes | True when this is a last-known value whose source is disconnected. See 3.1. |
| `ts` | yes | Event time: the source timestamp, RFC 3339, UTC. |
| `unit` | numeric only | UCUM code. Present on the message as well as the contract so a consumer reading one message in isolation is not guessing. |
| `contract` | yes | Full semantic version that produced this message, e.g. `line@1.2.0`. Replaces the previous global `"model": "v3"` (gap I-2). |
| `model_rev` | yes | The control-plane revision, for exact reproducibility. |
| `seq` | yes | Per-publisher monotonic sequence on this topic. Required, not optional — see below. |
| `source` | yes | Raw topics this value derived from. An array, because computed attributes have several. |

The raw envelope is unchanged from the existing plan (`value`, `type`, `quality`, `ts`, `gw_ts`,
`seq`) except that `quality` takes the new enum.

### 3.1 Why `seq` is required on the namespace plane

This resolves OQ-3, and the answer turned out not to be a preference. The original design carried
`seq` only on the raw plane and stored `-1` for everything else, with a dedup key of
`(topic_id, time, seq)`.

That is not merely a weaker guarantee — it is a correctness bug. A KPI window legitimately
**recomputes** when late data arrives, republishing the same topic with the same window timestamp and
a *different, corrected* value. With `seq` fixed at `-1`, that corrected value collides with the
original on the dedup key and `ON CONFLICT DO NOTHING` discards it. The historian would silently keep
the wrong number and drop the correction — in a system whose event-time design exists precisely so
that late data lands correctly.

With a per-publisher sequence, the corrected value is stored as a new row, the original is retained,
and the correction history is visible. Deduplication of genuine QoS-1 redeliveries still works,
because a redelivery carries the sequence it was first published with.

The cost is one integer per message and a counter per topic in the publisher. The alternative —
stating the no-duplicates guarantee as raw-plane-only (NFR-REL-2) — would have left the product claim
quietly true of half the data and the recomputation bug unfixed.

### 3.2 Quality and staleness

The previous enum `good | stale | bad` conflicted with both OPC UA (Good/Uncertain/Bad) and i3X
(Good/GoodNoData/Bad/Uncertain), and the existing plan mapped OPC UA Uncertain to `bad`, which
discards information and labels usable data as faulty (gap I-1).

Canonical enum for `quality`, whose value set matches i3X's exactly — only the casing differs, since our payloads
are lowercase throughout and i3X uses `Good`, `GoodNoData`, `Bad`, `Uncertain` (F-19). So the
projection is a case change for three of four values, with one real mapping for staleness:

| Quality | Meaning | From OPC UA |
| --- | --- | --- |
| `good` | The value is valid. | Good |
| `uncertain` | The value may be valid; the source flagged doubt. | Uncertain |
| `bad` | The value is not valid. | Bad |
| `good_no_data` | The request was valid but no value exists — an unwritten attribute, a window with no samples. | — (i3X concept) |

**Staleness is orthogonal.** A retained `good` value from a gateway that went offline two minutes
ago is not of bad quality; its currency is unknown. Conflating the two forces a choice between
lying about quality and losing the staleness signal. So `stale` is a separate boolean, set when the
source's health indicates disconnection and cleared on recovery, with the reason available on the
`sys/v1/health` topic.

For i3X consumers, which have no staleness concept, a stale `good` value is reported as
`Uncertain` — the honest projection of "possibly valid, currency unknown" into the available
vocabulary. The full mapping table is in `api-and-extensibility.md` §3.4.

---

## 4. Contracts

### 4.1 What a contract is

A contract is the published, immutable, semantically versioned JSON Schema generated from one
AssetType version, plus its governance metadata: compatibility classification, status, publication
record, deprecation window and observed subscribers. It is the artefact a consumer validates
against, generates types from, and reads to learn what a field means.

The distinction from the model is the point of the product: **an AssetType is an editable draft; a
contract is a published interface.** Editing a type changes nothing in the namespace. Publishing a
contract does, under rules that are checked rather than trusted.

### 4.2 Versioning and compatibility

Semantic versioning, with the classification **computed from the diff, not asserted by the author**
— the mechanism that turns safe evolution from a judgement call into a check. Rules follow the
industrial governance model in F-37.

| Change | Class | Effect on the namespace |
| --- | --- | --- |
| Description, display name or `standard_ref` edited | **patch** | None. Same topics. |
| Attribute, event or KPI added as optional | **minor** | None. Same topics. Existing consumers unaffected. |
| Engineering range widened | **minor** | None. |
| Optional attribute made required | **major** | New `_v<n+1>` topic path. |
| Attribute, event or KPI removed or renamed | **major** | New path. |
| Data type changed | **major** | New path. |
| Unit changed | **major** | New path. A silent unit change is the most dangerous possible edit; it must never be compatible. |
| Enum value removed | **major** | New path. |
| Enum value added | **minor** | Consumers must tolerate unknown enum members — stated in the contract. |
| Engineering range narrowed | **major** | Previously valid values would now fail validation. |
| Semantic meaning changed with the shape kept | **major** | Not automatically detectable. Requires author declaration, and the review step exists for exactly this case. |

The last row is the honest limitation: a diff engine cannot see that "temperature" now means the
outlet rather than the inlet. Classification is therefore *at least* as strict as the computed
class, and the author may escalate but never reduce it. The review workflow is where a human
catches the undetectable case.

### 4.3 Lifecycle

```
draft ──publish──▶ published ──deprecate──▶ deprecated ──retire──▶ retired
  │                    │                        │                      │
  │                    │                        │                      └─ retained topics
  │                    │                        │                         cleared; history kept
  │                    │                        └─ still published; subscribers notified;
  │                    │                           retire_after date set
  │                    └─ validation active; subscribers tracked
  └─ editable; validated on save but publishes nothing
```

A **major** publication does not deprecate its predecessor automatically. Both versions are
published side by side for a migration window — default 90 days, configurable, within the 3–6 month
range F-37 identifies as typical — during which the registry shows who is still on the old version.
Retirement is explicit, requires either zero remaining subscribers or an override with a recorded
reason, and clears retained topics deliberately so consumers see absence rather than a frozen value.

### 4.4 Validation and quarantine

Every candidate publication is validated against the contract version governing its topic:
structure, required attributes present, data types, enum membership, unit match, engineering range.

A failure is **quarantined, never dropped and never allowed to block the stream** (principle 9):

1. The payload, topic, contract version, failing rule and timestamp are written to the quarantine
   store (D8).
2. A per-contract, per-rule counter increments and feeds the conformance SLO.
3. The namespace topic keeps its previous value; it is not overwritten with bad data.
4. The stream continues. One malformed publisher cannot stall the pipeline.
5. After the cause is fixed, quarantined records can be replayed.

This is a deliberate contrast with both alternatives in the market: dropping silently (trust in the
namespace erodes invisibly) and passing through unvalidated (the contract is documentation).

### 4.5 Subscriber tracking

A migration window is meaningless without knowing who is on the old version (F-37). Subscribers are
observed, not registered:

| Source | What it gives |
| --- | --- |
| Broker subscription introspection | MQTT clients subscribed to a contract's topic patterns, by client identity |
| i3X client identity | `clientId` is required on subscription creation, so API consumers are attributable |
| Webhook and egress configuration | Explicitly configured, therefore known |
| Access logs | Last-seen per identity per contract version, for consumers that poll rather than subscribe |

The registry presents, per contract version: current subscribers, last-seen time, and whether a
newer version exists. Caveat recorded honestly: a consumer that subscribes with a wildcard spanning
versions is attributed to all of them, and one that reads history via SQL is invisible. The second
is a known hole; SQL access is a documented escape hatch and the i3X history endpoint is the
attributable path.

### 4.6 Impact analysis

Before publishing, the author sees:

- **Topics affected** — created, unchanged, or moved to a new version path.
- **Subscribers affected** — per affected contract version, with last-seen.
- **Bindings affected** — mappings that become invalid, e.g. a removed attribute's binding.
- **KPIs affected** — derived values whose inputs changed, transitively.
- **Downstream contracts affected** — contracts of types that compose or extend this one.

This is the forward direction of the lineage graph, and it is what makes a change reviewable rather
than hopeful.

---

## 5. Lineage

Recorded as edges in the control plane (P6), queryable in both directions.

```
Gateway ──▶ Source ──▶ Signal (raw topic)
                           │
                           ▼
                        Binding ──(transform chain)──▶ Attribute of Asset
                                                             │
                                          ┌──────────────────┼──────────────────┐
                                          ▼                  ▼                  ▼
                                   state topic          Event rule          KPI formula
                                                             │                  │
                                                             ▼                  ▼
                                                       event topic          kpi topic
```

**Backwards (provenance):** given a namespace topic or a stored sample, return the contract version,
model revision, binding, transform chain, raw topics, source and gateway that produced it. The
envelope's `source`, `contract` and `model_rev` fields make this answerable for a single message
without a database; the graph makes it answerable for a topic over a time range, including across
model revisions.

**Forwards (impact):** given a raw tag, an attribute or a contract, return everything derived from
it — the query behind §4.6.

Both directions are exposed through the control API and the UI, and the forward direction is the one
with no equivalent in any competitor product reviewed (`../product/competitive-landscape.md` §2).

---

## 6. Completeness record

The observable form of the reliability guarantee, and the second product differentiator
(`../product/vision-and-positioning.md` §4.2).

| Mechanism | What it establishes |
| --- | --- |
| Per-source sequence on the raw plane | Gaps are detectable as sequence discontinuities, independent of timestamps |
| Per-publisher sequence on the namespace plane | The same for derived data (gap I-10, pending OQ-3) |
| Gateway health with last-will | Distinguishes "source produced nothing" from "gateway was absent" — the two look identical in the data otherwise |
| Expected-rate metadata per source | A source that should change every 2 s and did not for 60 s is a gap, not a constant value |
| Interval completeness rollup | Per source per minute: samples received, sequence range, gaps, duplicates dropped, quarantined |

That rollup is what makes "show me every minute of the last quarter where this line's data was
incomplete" a query. It is stored alongside the time series and exposed as an SLO
(`observability-and-operations.md` §3).

---

## 7. Namespace profiles

A profile is a site's declaration of what its location levels mean (`domain-model.md` §3.9). It is
what makes the location path variable-depth but still validated — the remedy for a fixed five-level
tree that contradicts ISA-95's actual variable-depth hierarchy (F-9, gap I-3).

```yaml
profile: isa95                 # the default
levels:
  - { name: enterprise, required: true }
  - { name: site,       required: true }
  - { name: area,       required: false }
  - { name: line,       required: false }   # ISA-95 work center
  - { name: cell,       required: false }   # ISA-95 work unit
min_depth: 2
max_depth: 8
```

A plant using KKS, a process plant with process cells and units rather than lines and cells, or a
customer with a bespoke scheme defines its own profile. The platform validates against whichever is
declared; it does not assume ISA-95. This directly implements the research finding that ISA-95
remains the lingua franca without being a constraint, and that a UNS does not wholesale replace it
(F-6, F-9).

---

## 8. Reserved names and collision prevention

| Reserved | Reason |
| --- | --- |
| `raw`, `uns`, `sys` as level-0 segments | Plane prefixes |
| `state`, `event`, `kpi` as the class segment | Structural |
| Leading `_` on any segment | Reserved for future structural use |
| `$`-prefixed topics | Broker-internal, e.g. Sparkplug 3.0's `$sparkplug/certificates/…` (F-14) |

The namespace authority (P3) rejects at publish time: a location path that violates its profile; an
asset id that would produce a topic already owned by a different asset; a contract whose signal
names would collide with an existing topic under the same path; and any attempt to publish a topic
whose contract segment does not resolve to a published contract.

---

## 9. What this design does not do

| Not done | Why |
| --- | --- |
| Sparkplug B as the canonical payload | Two usable hierarchy levels against our eight, Protobuf against debuggable JSON (F-13, F-14). Supported as an egress bridge, ADR-0006. |
| Contract identity in the payload only | A breaking change would silently reshape an existing topic — the exact failure contracts prevent (§2.3). |
| Full semantic version in the topic | Address churn for changes that are compatible by construction. |
| Arbitrary topic depth | Bounded at 8 location segments. Unbounded depth makes ACLs, wildcards and UI navigation unpredictable. |
| Per-topic retention override | Retention is a correctness property of the class, not a preference (§2.5). |
| Automatic semantic-change detection | Undetectable by diff. Handled by author declaration plus review (§4.2). |
| A graph query language over lineage | Depth-bounded queries in both directions cover the named use cases; a query language awaits one that does not (F-24). |
