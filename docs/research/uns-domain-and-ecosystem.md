# Research Notes: The UNS Domain and Its Ecosystem

**Compiled:** 2026-11-30
**Purpose:** Evidence base for every product and architecture decision in this repository. Each
finding is tagged `[F-n]` and cited from the architecture, requirements and decision documents, so
that any claim in the blueprint can be traced back to a source.

**How to read the source quality column:** `standard` = standards body or specification text.
`primary` = vendor's own product documentation. `analyst` = independent analyst or practitioner
with no vendor payment disclosed. `vendor` = vendor marketing or blog, useful for positioning but
not for neutral fact. Where only `vendor` sources exist for a claim, the finding says so.

---

## 1. What a UNS is, and what it is not

| # | Finding | Source quality |
| --- | --- | --- |
| F-1 | A Unified Namespace is an **architectural pattern, not a product and not a protocol**. It is a single, hierarchically organised source of current plant data that every producer publishes into once and every consumer reads from, so no application needs a direct connection to any other. | analyst, multiple |
| F-2 | **Raw values on a broker are not a UNS.** Without contextualisation, a broker is a message bus. The namespace earns the name when data arrives modelled, named and self-describing. | analyst |
| F-3 | The economic argument is connection count: point-to-point OT integration couples every application to every source, so each new consumer multiplies connections. In a UNS, adding the tenth consumer costs the same as adding the second. | analyst, multiple |
| F-4 | **Data contracts are the named maturity step beyond contextualisation**: machine-readable schemas that let the namespace validate payloads and evolve safely across sites, teams and vendors. | analyst |
| F-5 | A UNS does **not** replace a historian. UNS holds real-time contextualised state and messaging; a historian holds long-term time series. They are complementary. A widely-repeated corollary: the UNS should determine the historian schema, not the reverse. | vendor (HiveMQ, TigerData), contested by UMH |
| F-6 | A UNS does **not** wholesale replace ISA-95. ISA-95 remains suited to transactional Level 3/4 flows; the UNS carries real-time state. Treating UNS as a wholesale ISA-95 replacement is described as a common and expensive mistake. | vendor/analyst mix |
| F-7 | Retained MQTT messages hold **current state only**. They are not a time-series store and will not replay history. | standard + vendor |
| F-8 | **Store-and-forward, QoS, persistent sessions and retained messages solve four different problems** and are routinely conflated. QoS covers in-flight retransmission per hop; persistent sessions cover short disconnects; store-and-forward covers durable retention across long outages; retained covers current-state delivery to new subscribers. A persistent session is not an application buffer. | vendor, consistent across several |

## 2. Standards landscape

| # | Finding | Source quality |
| --- | --- | --- |
| F-9 | **ISA-95 role-based equipment hierarchy**: Enterprise > Site > Area > Work Center > Work Unit. A Work Center may be a process cell, production unit, production line or storage zone; a Work Unit may be a unit, work cell or storage unit. Work units are the lowest elements typically scheduled by Level 3 functions. Depth therefore varies by plant type — a fixed five-level tree is a simplification, not the standard. | standard (IEC 62264 / OPC 10030 reference) |
| F-10 | **OPC UA and MQTT are not alternatives.** The practical 2026 pattern is OPC UA at the equipment interface, contextualisation in a DataOps layer, and MQTT as the distribution fabric. A vendor forcing a choice between them is describing its product boundary, not the architecture. | analyst |
| F-11 | **The OPC UA portability test is not "does the vendor support OPC UA"** — nearly all do. It is whether the server exposes real companion-specification models or a flattened proprietary view with its own variables. An OPC UA server with custom variables is connected, not interoperable. | analyst |
| F-12 | **Standards carry a bill.** On some controllers OPC UA is a per-CPU runtime licence, and a standards-based read can cost up to two orders of magnitude more in latency and controller load than the native protocol on the same wire. How a client asks often matters more than which protocol it speaks. | analyst |
| F-13 | **Sparkplug B's topic namespace is `spBv1.0/<group>/<msgtype>/<node>/<device>`** — effectively two hierarchy levels plus an optional device. It does not mirror a deep ISA-95 tree. Practitioners either overload `group_id`/`edge_node_id`, push hierarchy into metric names, or run a separate plain-MQTT layer for the UNS. Opinion is split on whether this is acceptable practice or a misuse. | vendor/integrator, split |
| F-14 | Sparkplug B payloads are Protobuf-encoded, with a defined session lifecycle (NBIRTH/DBIRTH birth certificates, death certificates). Sparkplug 3.0 added broker-side storage and retained republication of birth certificates under `$sparkplug/certificates/...`. | standard (Eclipse) + vendor summary; verify against spec PDF before implementing |
| F-15 | **ISO 22400-2:2014** defines KPIs for manufacturing operations management, including OEE as availability x effectiveness(performance) x quality, with precise definitions of the input quantities. An annex gives an alternative loss-time-model calculation. Using it avoids inventing a local OEE definition that nobody can reconcile. | standard (paywalled; formulas above from vendor summaries, verify before coding) |
| F-16 | **IEC 62443** structures OT security as zones (assets with common security requirements) and conduits (communication channels between zones), derived from a risk assessment (62443-3-2) with Target Security Levels. 62443-3-3 FR5 "Restricted Data Flow" covers SR5.1 network segmentation, SR5.2 zone boundary protection and SR5.4 application partitioning. Purdue levels give functional hierarchy; security boundaries must also reflect process dependency and risk. | standard (normative text paywalled; structure from vendor/implementer guides) |
| F-17 | **CESMII i3X 1.0** (released June 2026, MIT licensed, 44+ participating technology providers) is an open REST API for contextualised manufacturing information, with an Implementation Guide, OpenAPI spec, automated conformance test suite, Python client, i3X Explorer and a reference MCP server. | standard + primary |
| F-18 | **i3X 1.0 required surface:** `GET /info` (unauthenticated, advertises capabilities), `GET /namespaces`, `GET /objecttypes` + `POST /objecttypes/query`, `GET /relationshiptypes` + `POST /relationshiptypes/query`, `GET /objects`, `POST /objects/list`, `POST /objects/related`, `POST /objects/value`, `POST /objects/history`, and subscriptions (`POST /subscriptions`, `/list`, `/delete`, `/register`, `/unregister`, `/sync` with sequence-number acknowledgement). Optional: `PUT /objects/value`, `PUT /objects/history`, SSE `POST /subscriptions/stream`, and non-hierarchical graph relationships. | primary (i3X SDK) |
| F-19 | **i3X object model:** object types are based on OPC UA information models; hierarchy is expressed via `parentId`, composition via an `isComposition` flag, and anything beyond those two is an optional graph relationship. Data quality is one of `Good`, `GoodNoData`, `Bad`, `Uncertain`. Responses use a `{success, result}` envelope with RFC 9457 problem details on failure; HTTP 206 signals a server-imposed depth or queue limit; HTTP 501 (not 404) signals an unimplemented optional endpoint. | primary (i3X SDK) |
| F-20 | i3X is explicitly designed for platforms that have **already** contextualised and unified their information model. It assumes type-safe mapping, time-series retrieval, at least hierarchical relationships, and its own access control. It is a consumption API, not a modelling or configuration API. | primary (i3X SDK) |

## 3. Market structure and where vendors compete

| # | Finding | Source quality |
| --- | --- | --- |
| F-21 | **"The shared MQTT broker connecting 50+ vendors was a baseline expectation, not a differentiator. What vendors are competing on now is what happens after the data lands in the broker."** Differentiation lies in conditioning and contextualising with metadata from material flow, shift schedules, machine states, work orders, quality codes and domain business rules, pushed as close to the edge as possible. | analyst (LNS Research, ProveIt! 2026) |
| F-22 | LNS groups the market in three: **pureplay industrial DataOps** (Flow Software, FlowFuse, HighByte, HiveMQ, Litmus, MaestroHub, Thred) whose USP is a neutral data layer with no preference for where data ends up; **DataOps inside a larger platform** (MachineMetrics, Fuuz, AVEVA) which feeds its own applications first; and **application providers** (Tulip, MaintainX, Inductive Automation) which consume DataOps. | analyst |
| F-23 | **The categories are converging.** HiveMQ moved a broker into contextualisation; Litmus moved DataOps into governance; Ignition moved SCADA into native Kafka event distribution. Expect overlap in every shortlist. | analyst |
| F-24 | **Graph-based data models had unexpected momentum** at ProveIt! 2026 — several vendors demonstrated graph modelling and node/edge visualisation. The appeal is legitimate: graphs model many-to-many relationships that flat hierarchies cannot. The analyst caveat is that vendors should lead with the business problem, not the technology. | analyst |
| F-25 | **MCP came up in nearly every vendor conversation** as the emerging interface for exposing industrial data to AI agents. Verdantix published a 2026 report profiling ten industrial software vendors building MCP servers. Most implementations are early or preview-stage (e.g. PTC ThingWorx's is beta). | analyst + primary |
| F-26 | On i3X: *"the first interoperability standard to launch in the agentic AI era, when openness through APIs and MCP servers matters more to a platform's value than its features or user interface."* | analyst (LNS) |
| F-27 | **OT metadata is joining enterprise governance.** OT data catalogs are the newest category on the landscape, connecting plant assets, tags and lineage to Collibra, Purview and Unity Catalog. | analyst |
| F-28 | **The cloud providers retreated from the industrial application layer.** Between 2023 and 2027 Google, AWS and Microsoft retired or are retiring eight IoT application services. What survives is infrastructure: ingestion, storage, compute. | analyst |
| F-29 | Ownership churn is heavy: Kepware, ThingWorx and Proficy consolidated into Velotic (TPG-backed); Cumulocity left Software AG via management buyout; Schneider Electric agreed in October 2026 to acquire PTC for $22.6bn. Private equity is building focused independents while automation majors buy context. | analyst |
| F-30 | Analyst advice to buyers, relevant to how we should sell: **do not wait for the perfect data model.** The leaders picked a high-value use case, wired it up, validated it and expanded — they did not spend 18 months designing an enterprise ontology before connecting a machine. | analyst |
| F-31 | An open question nobody answered at ProveIt! 2026: what happens when AI-assisted, quickly-built apps must clear the governance, scalability and auditability bar that industrial software demands. This is a direct opportunity for a platform whose selling point *is* governance and auditability. | analyst |

## 4. Competitor capability notes

Sources are each vendor's own documentation unless marked otherwise. Treat positioning claims as
positioning.

### HighByte Intelligence Hub — pureplay industrial DataOps, closest functional competitor
- Layered design: **Connections** (OPC UA, MQTT, REST, SQL, PI System, InfluxDB, AWS IoT and more,
  with address-space browsing to create input items), **Models** (definition of information, e.g. a
  Motor model with volts/amps/state), **Instances** (one per physical asset; 100 motors = 100
  instances), **Pipelines** (input to one or more targets, event- or interval-triggered, staged, and
  markable "callable" for reuse), **Namespaces** (design and govern a UNS or any hierarchical
  destination), and a **REST Data Server** exposing connections, models, instances, pipelines and
  values. A **UNS Client** visually discovers and interrogates the contents of any MQTT broker.
- ISA-95 is used as the organising hierarchy for both payloads and internal models (per HighByte's
  own data modelling guidebook).
- v4.4 (2026) added **federated namespaces** (a central hub maps remote hubs' nodes into a central
  namespace, and pipelines draw from remote sources as if local), a Databricks Zerobus connection,
  an **i3X connector**, and an AI pipeline agent.
- IDC named HighByte a Leader in its 2026 Industrial DataOps MarketScape (analyst).
- **Read-across:** models/instances/pipelines/namespaces is the proven conceptual vocabulary. The
  gap we can attack is that the model is a mapping definition rather than a *published, versioned
  contract with enforced compatibility* — see F-4, F-21, F-31.

### HiveMQ — broker moving into contextualisation
- Enterprise MQTT broker with clustering; HiveMQ Edge for edge protocol adaptation with offline
  disk buffering; Bridge Extension lets a UNS span network topology by bridging brokers.
- **HiveMQ Pulse** (announced 2025/26) is positioned as a distributed data intelligence platform
  adding a structured view over operational data, with assets created centrally and pushed to Edge
  instances for mapping, and a **Semantic Graph** mapping relationships between assets, processes
  and data streams. No public field-level asset-descriptor schema found at time of writing.
- **Read-across:** the broker vendor is annexing the modelling layer from below. Competing on
  broker features is futile; competing on contract governance and openness is not.

### Litmus — edge platform moving into governance
- **DeviceHub** for device connectivity, **DataHub** managing a built-in NoSQL time-series store,
  local retention of time series and events for resilience over unreliable networks, containerised
  edge analytics with no-code flow design, and **Litmus Edge Manager** for bootstrapping,
  configuration/modelling, remote management, OTA updates and mass configuration.
- Deploys as VM or physical appliance; integrations to Cloudera, AWS IoT SiteWise Edge and others.
- **Read-across:** strongest fleet/lifecycle management of the comparison set. Our multi-site story
  must eventually reach this bar; it is a Phase 3 concern, not an MVP one.

### Inductive Automation Ignition (+ Cirrus Link) — application platform, not a UNS product
- A standard Ignition UNS stack is Historian + Cirrus Link **MQTT Transmission** (publish on
  change), **MQTT Engine** (auto-creates and updates Ignition tags from Sparkplug payloads) and
  **MQTT Distributor** (broker), plus OPC UA and Perspective/Vision.
- MQTT Engine gained the ability to organise Sparkplug messages into a UNS format from v4.0.23.
  Community reports note tags still land under a single tag provider, which complicates multi-site
  separation (forum, may be dated — verify against current release notes).
- Ignition 8.3 publishes and consumes Kafka topics natively.
- LNS classifies Ignition as an **application provider** that consumes DataOps rather than produces
  it (analyst).
- **Read-across:** Ignition estates are a huge installed base and a distribution channel, not a
  head-to-head competitor. Interoperating with them cleanly (Sparkplug egress) is worth more than
  out-featuring them.

### United Manufacturing Hub (UMH) — open source, the most directly comparable design
- UMH Core is a single lightweight container bundling **benthos-umh** (a Redpanda Connect/Benthos
  fork with 50+ industrial connectors) as its stream processor. Pipelines are **Data Flow
  Components**; a **Protocol Converter** ingests into the UNS; **bridges** are the only way data
  enters or leaves the namespace, which guarantees every message gets context and validation.
  Historian stores to TimescaleDB with plain SQL access.
- **Topic convention** (the single most useful artefact found in this research):
  `umh.v1.<location path>._<contract>_v<n>.<virtual path>.<name>`, e.g.
  `umh.v1.acme.cologne.packaging.line_1._pump_v1.motor.current`. Five parts: a required `umh.v1`
  convention prefix; a **variable-depth** location path whose levels the user defines (ISA-95, KKS
  or anything else); a required **data contract** segment, always prefixed `_` and version-pinned
  (`_pump_v1`), with built-in `_raw` for unvalidated exploration and `_historian`; an optional
  virtual path; and a required name. Segments are `[A-Za-z0-9_-]` only.
- A data contract is a config entry naming a data model and the one version it enforces.
- Progression model: use `_raw` temporarily to understand a device, then apply device models in
  bridges for production, then build business models by aggregating device models via stream
  processors or connecting directly to ERP/MES.
- **Read-across:** UMH has independently arrived at contract-in-the-topic with version pinning,
  which is strong validation of F-4. Two design points worth adopting: a **convention version
  prefix** and a **variable-depth location path**. The product gap is governance depth — a config
  entry is not a registry with compatibility checking, consumer tracking and audited migration.

### Crosser and FlowFuse — flow-based specialists
- Crosser positions against Node-RED on **central management of distributed edge runtimes** and
  lifecycle simplicity; its edge node is .NET-based against Node-RED's Node.js (vendor).
- FlowFuse is an industrial data platform built on Node-RED, deploying at edge, on-prem or cloud,
  and stresses that anything built in FlowFuse runs in plain Node-RED (vendor).
- **Read-across:** both compete on *flow authoring ergonomics*. Neither leads with namespace
  governance. Their existence is also the clearest evidence for the MVP anti-goal already in this
  repository — a hand-wired flow integration is not a sellable platform.

### Others worth tracking
- **N3uron** — lean edge platform combining DataOps and web SCADA, described as a pragmatic UNS
  building block gaining traction (analyst).
- **EMQX, Mosquitto, NATS, Solace, Zenoh** — broker/transport layer. Mosquitto for single site;
  EMQX/HiveMQ for clustering. Zenoh and NATS worth watching as robotics brings its own protocols.
- **MaestroHub, Flow Software, Thred, ThinkIQ, Cybus, i-flow, Factry** — other pureplay or
  near-pureplay entrants named across sources.
- **Apache PLC4X, Eclipse Milo, Eclipse Tahu, Eclipse Ditto** — open source that changed
  connectivity economics and provide reference implementations.
- **AWS IoT Core / SiteWise, Azure IoT Operations** — what the hyperscalers kept after F-28.

## 5. Patterns and pitfalls carried into the design

| # | Finding | Source quality |
| --- | --- | --- |
| F-32 | **Multi-site federation is broker bridging plus hard governance.** Site brokers forward selected topics to a central enterprise broker. The real design work is authentication, authorisation and topology across many partly-trusted sites, plus per-site/per-tenant isolation of who may see and publish what. There is no canonical standard; topic filters, loop prevention and the auth model vary by implementation. | vendor/analyst mix, consistent |
| F-33 | A broker covers hierarchical namespace and pub/sub well; **persistence, replay, request/reply and secure federation have to be added** around it. | analyst (Synadia) |
| F-34 | Phased rollout advice that matches F-30: start with an empty site broker and change no existing connections, rather than a big-bang cutover. | vendor |
| F-35 | A documented real-world failure: a UNS publisher that did not use the Sparkplug store-and-forward path, so its tag changes never entered the offline queue. **Which publish path actually buffers must be verified per gateway, not assumed.** | vendor knowledge base |
| F-36 | Replay after an outage can flood the broker and the downstream consumer. Buffer sizing, ordering guarantees and burst behaviour need explicit load testing. | vendor, consistent |
| F-37 | A schema registry for industrial data should be the authoritative source for schemas, keep version history, check proposed changes against compatibility rules, and **track which consumers use each version**; semantic versioning with patch for documentation, minor for additive change, major for breaking change, and typically a 3–6 month window for consumers to migrate before a major change takes effect. | academic (arXiv governance paper) |
| F-38 | Practitioner critique that defines our scope precisely: **a UNS mainly solves connectivity; meaning, units and ranges need extra layers** — schema contracts with SLAs covering types, versioning and failure handling, plus a data catalog recording the owner and consumers of each topic. | practitioner opinion |

---

## 6. Synthesis: what the evidence says to build

1. **Do not build a broker or a historian engine.** Both are commodity and well served (F-1, F-5,
   F-22). Own the schema and the sink, not the storage engine.
2. **The product is what happens after the broker** (F-21). Modelling, contextualisation,
   contracts, governance and lineage are the value.
3. **Make contracts the spine of the product, not a feature.** F-4, F-37 and F-38 independently
   identify contracts as the missing layer; UMH's convention (section 4) shows the topic-level
   mechanics work; F-31 says governance and auditability is the unanswered question in the market.
4. **Adopt i3X 1.0 and MCP rather than inventing an API.** F-17 to F-20 and F-26 make this a
   low-cost, high-credibility interop decision with a conformance suite to prove it.
5. **Plain MQTT for the canonical namespace; Sparkplug B as an egress bridge.** F-13's structural
   mismatch is real, and F-14's Protobuf payloads work against debuggability, but Sparkplug estates
   (F-22's application providers) are too large to ignore.
6. **Variable-depth, ISA-95-profiled location paths with a convention version prefix** (F-9, UMH).
   A hard-coded five-level tree misrepresents the standard and will not survive the second customer.
7. **Reliability must be a tested claim.** F-7, F-8, F-35 and F-36 show this is the area where the
   market is weakest and most confused — and it is the one thing that cannot be retrofitted.
8. **Model the edges, defer the graph engine.** F-24's momentum is real and typed relationships are
   cheap to store, but a graph query layer without a business problem is exactly what the analyst
   warns against.
9. **Frame security with IEC 62443 zones and conduits** (F-16) rather than ad-hoc TLS notes, and
   treat read-only as a security property.
10. **Sell the first use case, not the ontology** (F-30, F-34). The product must make a single
    high-value use case work in days and still be the right foundation at fifty sites.
