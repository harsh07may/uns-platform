# Functional Requirements

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30

**Priority:** `MVP` Phase 0 · `P1` Phase 1 · `P2` Phase 2 · `P3` Phase 3 · `P4` Phase 4 or
uncommitted. Phases are defined in `../roadmap.md`.
**Trace:** every requirement names its component (`../architecture/reference-architecture.md` §4)
and the use case it serves (`../product/users-and-use-cases.md` §2).

---

## FR-CONN — Connectivity

| ID | Requirement | Priority | Component | UC |
| --- | --- | --- | --- | --- |
| FR-CONN-1 | Connect to an OPC UA server using `Basic256Sha256` Sign & Encrypt with a username/password or certificate credential, and reject an insecure connection unless an explicit insecure-mode flag is set. | MVP | C1 | 1,2 |
| FR-CONN-2 | Browse an OPC UA server's address space and present it for selection, so tags are chosen rather than typed. | MVP | C1, I4 | 1 |
| FR-CONN-3 | Subscribe to monitored items with a configurable sampling interval and per-item queue size, retaining transitions shorter than the sampling interval. | MVP | C1 | 1 |
| FR-CONN-4 | Reconnect automatically with exponential backoff and re-subscribe, reporting per-source connection state throughout. | MVP | C1, C6 | 4 |
| FR-CONN-5 | Contain no OPC UA write, call or node-management code path, verified by an automated test. | MVP | C1 | — |
| FR-CONN-6 | Connect to multiple OPC UA servers from one gateway, each with independent credentials, configuration and state. | MVP | C1 | 1,2 |
| FR-CONN-7 | Pull context from SQL and REST sources on a schedule or trigger, and cache the result for enrichment. | P1 | D7 | 1,9 |
| FR-CONN-8 | Import OPC UA companion-specification information models as draft asset types. | P3 | C1, P1 | 1 |
| FR-CONN-9 | Support additional protocols — Modbus TCP, EtherNet/IP, S7 native, MTConnect — through a documented connector SDK. | P3 | C1 | all |
| FR-CONN-10 | Ingest from an existing historian or SCADA system as a source, for brownfield sites. | P3 | D7 | all |

## FR-ING — Ingestion and delivery

| ID | Requirement | Priority | Component | UC |
| --- | --- | --- | --- | --- |
| FR-ING-1 | Persist every observed sample to a durable local outbox before acknowledging it internally and before any transformation. | MVP | C3 | 4 |
| FR-ING-2 | Assign a per-source monotonic sequence number that survives process restart and does not reset. | MVP | C3 | 4 |
| FR-ING-3 | Publish from the outbox in sequence order at QoS 1 with bounded in-flight messages, acknowledging the outbox entry only after PUBACK. | MVP | C4 | 4 |
| FR-ING-4 | Resume publication from the oldest unacknowledged entry after any disconnection or restart. | MVP | C4 | 4 |
| FR-ING-5 | Bound the outbox by configured size; on reaching it, discard the oldest entries, count the discards, continue operating and raise an alert. | MVP | C3, P10 | 4 |
| FR-ING-6 | Derive values at the edge that the controller does not expose, including counts from rising and falling signal edges, with configurable debounce. | MVP | C2 | 1 |
| FR-ING-7 | Record both the source timestamp and the gateway receipt time on every sample, and measure and report the skew between them. | MVP | C1, C6 | 2 |
| FR-ING-8 | Rate-limit replay after an outage so recovery does not overwhelm the broker or the downstream sink. | MVP | C4 | 4 |
| FR-ING-9 | Process all ingestion by event time, so late-arriving data lands in its correct window. | MVP | D1 | 4 |
| FR-ING-10 | Discard a state update whose event time precedes the currently published value for that topic. | MVP | D1, D5 | 4 |

## FR-NS — Namespace

| ID | Requirement | Priority | Component | UC |
| --- | --- | --- | --- | --- |
| FR-NS-1 | Publish into three reserved planes — `raw/v1`, `uns/v1`, `sys/v1` — whose prefixes are fixed and cannot be redefined by a namespace profile. | MVP | P3, D5 | 3 |
| FR-NS-2 | Construct namespace topics as `uns/v1/<location-path>/<class>/<contract>/<signal-path>`, with the contract's major version in the path. | MVP | P3, D5 | 3,5 |
| FR-NS-3 | Make raw-plane data visible and browsable before any model exists, so a tag can be inspected without modelling it first. | MVP | C4, I4 | 1 |
| FR-NS-4 | Validate every location path against the site's namespace profile, supporting variable depth from 1 to 8 levels with ISA-95 as the default profile. | MVP | P3 | 1,8 |
| FR-NS-5 | Apply retention by class: `state` and `kpi` retained, `event` not retained. | MVP | D5 | 3 |
| FR-NS-6 | Reject at publish time any topic that collides with an existing topic owned by a different asset, or whose contract segment does not resolve to a published contract. | MVP | P3, D4 | 5 |
| FR-NS-7 | Expose a browsable namespace index listing every topic with its contract, last value, age and staleness. | MVP | P3, I4 | 1,3 |
| FR-NS-8 | Allow a site to define its own namespace profile with named levels, depth bounds and a segment pattern. | P1 | P3 | 8 |
| FR-NS-9 | Percent-encode reserved characters in source node identifiers so a topic segment is always valid, unique and reversible. | MVP | C4 | 1 |

## FR-MOD — Information modelling

| ID | Requirement | Priority | Component | UC |
| --- | --- | --- | --- | --- |
| FR-MOD-1 | Define asset types with named attributes carrying a data type, unit (UCUM), engineering range, required flag and description. | MVP | P1 | 1,9 |
| FR-MOD-2 | Support single inheritance between asset types, where an inherited element may be constrained but not removed. | MVP | P1 | 1 |
| FR-MOD-3 | Define events on an asset type with a typed payload and a trigger rule: rising edge, falling edge, threshold, counter delta or bounded expression. | MVP | P1, D3 | 1 |
| FR-MOD-4 | Define KPIs on an asset type with a formula, window, unit, per-instance parameters and, where one exists, a reference to the standard that defines it. | MVP | P1, D3 | 1 |
| FR-MOD-5 | Instantiate assets from a type, bound to one location path, with a single hierarchy parent and free-form uncontracted metadata. | MVP | P1 | 1 |
| FR-MOD-6 | Represent relationships in three kinds — hierarchy, composition and association — where associations are typed, directed and many-to-many. | P1 | P1 | 8 |
| FR-MOD-7 | Infer a draft asset type from observed raw data, as a starting point for modelling. | P1 | P1, I4 | 1 |
| FR-MOD-8 | Bind one or more raw signals to an attribute through an ordered transform chain, defined as data rather than code. | MVP | P4 | 1 |
| FR-MOD-9 | Import and export asset types and contracts as portable YAML bundles. | P2 | P1, I5 | 8 |

## FR-CTX — Contextualisation

| ID | Requirement | Priority | Component | UC |
| --- | --- | --- | --- | --- |
| FR-CTX-1 | Apply declarative transforms: scale, offset, unit conversion, enum mapping, bit decoding, clamp and deadband. | MVP | D2 | 1,2 |
| FR-CTX-2 | Normalise values to the attribute's declared canonical unit, treating a unit mismatch as a contract violation. | MVP | D2, D4 | 2,8 |
| FR-CTX-3 | Evaluate event rules and publish events with their defined payloads, with definition-level deduplication of chattering signals. | MVP | D3 | 1 |
| FR-CTX-4 | Compute KPIs over event-time windows — rolling, shift, calendar or continuous — and republish on recomputation. | MVP | D3 | 1 |
| FR-CTX-5 | Enrich published values by joining cached context from pulled sources, degrading to an omitted and flagged field when the context is unavailable. | P1 | D2, D7 | 1,9 |
| FR-CTX-6 | Persist window and counter state so a restart resumes rather than resets. | MVP | D3 | 1 |
| FR-CTX-7 | Derive machine state — running, stopped, starved, blocked, planned down — from configured signals and rules. | MVP | D3 | 1,2 |
| FR-CTX-8 | Mark attributes stale when their source disconnects and clear the mark on recovery, without altering the value's quality. | MVP | D5 | 4 |
| FR-CTX-9 | Provide a bounded, side-effect-free expression evaluator as the escape hatch for bespoke transforms, with no I/O and enforced time and memory limits. | P1 | D2 | 1 |
| FR-CTX-10 | Recompute derived values over stored raw data after a model correction, and record which revision produced each result. | P1 | D1, D6, P6 | 5 |

## FR-GOV — Governance

| ID | Requirement | Priority | Component | UC |
| --- | --- | --- | --- | --- |
| FR-GOV-1 | Publish an asset type version as an immutable contract containing a machine-readable schema and its governance metadata. | MVP | P2 | 5 |
| FR-GOV-2 | Classify a proposed contract change as patch, minor or major by computing the diff, allowing the author to escalate the classification but never to reduce it. | P1 | P2, P5 | 5 |
| FR-GOV-3 | Validate every candidate publication against the contract version governing its topic: structure, required attributes, data types, enum membership, unit and engineering range. | MVP | D4 | 5 |
| FR-GOV-4 | Quarantine a failed publication with its payload, the violated rule and a timestamp; leave the previous topic value intact; increment a counter; continue processing; and support replay after a fix. | MVP | D4, D8 | 5 |
| FR-GOV-5 | Record lineage as queryable edges from gateway and source through binding and transform to attribute, topic, event and KPI. | P1 | P6 | 5 |
| FR-GOV-6 | Answer impact queries in the forward direction: given a tag, attribute or contract, list the topics, bindings, KPIs, downstream contracts and subscribers affected by a change to it. | P1 | P6, P2 | 5 |
| FR-GOV-7 | Track observed subscribers per contract version from broker subscriptions, i3X client identities, configured egress and access logs, and present them with last-seen times. | P1 | P2 | 5 |
| FR-GOV-8 | Support a contract lifecycle of draft, published, deprecated and retired, publishing both versions during a configurable migration window and clearing retained topics on retirement. | P1 | P2, D5 | 5 |
| FR-GOV-9 | Express data quality rules — range, rate of change, staleness threshold — within the contract, so they are versioned and governed like the schema. | P1 | P2, D4 | 5 |
| FR-GOV-10 | Record every control-plane artefact as an immutable revision with author, timestamp, parent revision and computed diff, and support rollback by redeploying an earlier revision. | MVP | P5 | 5 |
| FR-GOV-11 | Require approval by a principal other than the author for a major contract publication, a contract retirement, a grant change and a namespace profile change. | P1 | P5, P7 | 5 |
| FR-GOV-12 | Export contracts and lineage in a form an enterprise data catalog can ingest. | P3 | P2, P6 | 6 |

## FR-SEC — Security

| ID | Requirement | Priority | Component | UC |
| --- | --- | --- | --- | --- |
| FR-SEC-1 | Authenticate people through OIDC against the customer's identity provider, mapping group claims to platform roles. | P1 | P7 | 3 |
| FR-SEC-2 | Authenticate services and gateways with mutual TLS using X.509 client certificates, taking identity from the certificate subject. | MVP | P7 | 3 |
| FR-SEC-3 | Issue scoped, expiring bearer tokens for programmatic access, individually revocable. | P1 | P7 | 3,7 |
| FR-SEC-4 | Authorise every action as a (role, namespace scope) grant, denying by default and taking the union of a principal's grants. | P1 | P7 | 3,7 |
| FR-SEC-5 | Generate broker ACLs from grants as the single source of truth, and detect drift against the running broker configuration. | P1 | P7 | 3 |
| FR-SEC-6 | Scope every grant to a namespace subtree, so a principal's reach is bounded by location path. | P1 | P7 | 3,8 |
| FR-SEC-7 | Manage the certificate lifecycle: issuance, rotation with overlap, expiry alerting at 30, 14 and 7 days, and revocation. | P1 | P7, P10 | — |
| FR-SEC-8 | Record an append-only, hash-chained, exportable audit log of every control-plane change, authentication event, authorisation denial, token lifecycle event, configuration deploy and agent tool invocation. | P1 | P9 | 5,7 |
| FR-SEC-9 | Exclude secrets structurally from configuration revisions and exports, sourcing them from environment variables or an external secret store. | MVP | P5, P7 | — |
| FR-SEC-10 | Expose no mutating operation to an AI agent, as a property of the interface rather than a configuration option. | P2 | I2 | 7 |

## FR-API — Interfaces

| ID | Requirement | Priority | Component | UC |
| --- | --- | --- | --- | --- |
| FR-API-1 | Publish the namespace over plain MQTT 5 with JSON payloads, usable by any MQTT client without an SDK or broker-specific feature. | MVP | D5 | 3 |
| FR-API-2 | Implement the i3X 1.0 required endpoint surface and pass the public conformance test suite at Full 1.0 Compliance, re-verified in CI on every release. | P2 | I1 | 3,6 |
| FR-API-3 | Advertise capabilities through i3X `GET /info` without authentication, returning HTTP 501 for unimplemented optional endpoints. | P2 | I1 | 3 |
| FR-API-4 | Provide an MCP server exposing namespace browse, asset description, contract lookup, current value, history, asset search and value explanation as read-only tools. | P2 | I2 | 7 |
| FR-API-5 | Bound every MCP result by row and byte limits with pagination, and apply per-token rate and volume limits. | P2 | I2 | 7 |
| FR-API-6 | Deliver namespace subtrees by HTTP webhook with HMAC signing, timestamped replay protection, exponential backoff retry and dead-lettering with an alert. | P1 | D9 | 6 |
| FR-API-7 | Deliver namespace subtrees to Kafka with the governing contract travelling with the data. | P2 | D9 | 6 |
| FR-API-8 | Bridge a namespace subtree to Sparkplug B for interoperability with existing estates, documenting the projection's lossiness. | P2 | D9 | 6 |
| FR-API-9 | Provide a control-plane REST API for all configuration, documented by a published OpenAPI specification. | MVP | I3 | 1,5 |
| FR-API-10 | Preview a binding's transformed output against live data before publishing it. | MVP | I3, I4 | 1 |
| FR-API-11 | Provide a CLI that exports and imports every control-plane artefact as YAML, and that checks contract compatibility as a CI gate. | P1 | I5 | 5,8 |

## FR-MGMT — Platform management

| ID | Requirement | Priority | Component | UC |
| --- | --- | --- | --- | --- |
| FR-MGMT-1 | Distribute gateway configuration as a versioned desired state, with the gateway reporting applied, rejected or failed status. | MVP | P5, C5 | 1 |
| FR-MGMT-2 | Validate a configuration revision before publication: schema, tag existence against the last browse, topic collisions and rule syntax. | MVP | P5 | 1 |
| FR-MGMT-3 | Keep the previously running configuration in effect when a new revision fails to apply, and report the error. | MVP | C5 | 4 |
| FR-MGMT-4 | Cache the last successfully applied configuration locally at the gateway and start from it when the broker is unreachable. | MVP | C5 | 4 |
| FR-MGMT-5 | Accept configuration at a gateway only over the configuration channel, never from a hand-edited local file. | MVP | C5 | — |
| FR-MGMT-6 | Maintain a gateway fleet inventory showing version, health, configuration revision and deploy state. | P1 | P8 | 1,8 |
| FR-MGMT-7 | Support environment promotion of models and contracts through config-as-code export and import, excluding per-environment identities and endpoints. | P2 | I5 | 8 |
| FR-MGMT-8 | Federate site namespaces into a read-only enterprise namespace by bridging filtered subtrees, with generated bridge configuration, loop prevention and per-site identity. | P3 | P3, P7 | 8 |
| FR-MGMT-9 | Replicate contract definitions from a central registry to sites, so one definition applies everywhere and version skew during rollout is representable. | P3 | P2 | 8 |
| FR-MGMT-10 | Update gateways remotely over the air, with rollback. | P3 | P8 | — |

## FR-OBS — Observability

| ID | Requirement | Priority | Component | UC |
| --- | --- | --- | --- | --- |
| FR-OBS-1 | Expose Prometheus-format metrics from every component, and publish a metrics snapshot to the system plane every 10 s. | MVP | P10, C6 | 4 |
| FR-OBS-2 | Publish retained component health to the system plane and register it as the MQTT last-will, so a lost component is visible without polling. | MVP | C6, P10 | 4 |
| FR-OBS-3 | Emit structured JSON logs carrying service, site or gateway identity and, where applicable, source, topic, contract and revision. | MVP | all | — |
| FR-OBS-4 | Record per-source interval completeness: samples received, sequence range, gaps, duplicates dropped, quarantined records and gateway connection state. | MVP | P10 | 4 |
| FR-OBS-5 | Detect gaps from sequence discontinuity rather than from timestamps, and additionally from silence beyond a source's declared expected rate. | MVP | P10 | 4 |
| FR-OBS-6 | Make interval completeness queryable over an arbitrary time range. | P1 | P10, I3 | 4 |
| FR-OBS-7 | Report per-topic freshness and staleness alongside the value wherever a value is displayed. | MVP | P10, I4 | 1,3 |
| FR-OBS-8 | Report contract conformance per version: attempts, failures by rule, quarantine depth and the publishers producing failures. | P1 | P10 | 5 |
| FR-OBS-9 | Define and expose six SLOs — freshness, completeness, conformance, durability, namespace availability and control-plane availability — with their current state and burn rate. | P1 | P10 | 4 |
| FR-OBS-10 | Flag a derived value whose inputs are stale or incomplete, rather than publishing it as if sound. | P1 | D3, P10 | 1 |
| FR-OBS-11 | Emit OTLP traces for control-plane requests. | P2 | I3 | — |
| FR-OBS-12 | Produce a diagnostic bundle in one command, excluding values and secrets. | P1 | P10 | — |

## FR-UX — User experience

| ID | Requirement | Priority | Component | UC |
| --- | --- | --- | --- | --- |
| FR-UX-1 | Provide a namespace explorer showing the hierarchy, each topic's contract, current value, unit, age and staleness, with live updates. | MVP | I4 | 1,3 |
| FR-UX-2 | Provide a model editor for asset types, attributes, events, KPIs and relationships, validating as the author works. | MVP | I4 | 1 |
| FR-UX-3 | Provide a mapping editor that browses a live address space, binds tags to attributes, composes transforms and previews the result before publishing. | MVP | I4 | 1 |
| FR-UX-4 | Provide a contract diff and review surface showing the computed classification, the affected topics, the affected subscribers and the impact analysis before publication. | P1 | I4 | 5 |
| FR-UX-5 | Provide a gateway and fleet view showing connectivity, outbox depth, message rate, deploy state, stale attributes and SLO burn. | MVP | I4 | 1,4 |
| FR-UX-6 | Provide a lineage view navigable in both directions from any topic, attribute or tag. | P1 | I4 | 5 |
| FR-UX-7 | Provide an audit browser with filtering and export. | P1 | I4 | 5 |
| FR-UX-8 | Provide a quarantine view listing rejected publications with their reason, and allow replay after a fix. | P1 | I4 | 5 |

## FR-HIST — Historisation

| ID | Requirement | Priority | Component | UC |
| --- | --- | --- | --- | --- |
| FR-HIST-1 | Store both the raw and namespace planes, keyed so that duplicates from QoS 1 redelivery or replay are stored once. | MVP | D6 | 1,4 |
| FR-HIST-2 | Acknowledge an inbound message only after its database commit. | MVP | D6 | 4 |
| FR-HIST-3 | Log, count and acknowledge an undecodable message so a single malformed payload cannot block the queue. | MVP | D6 | 4 |
| FR-HIST-4 | Apply configurable compression and retention policies, and expose history through SQL and through the i3X history endpoint. | MVP | D6, I1 | 1,6 |
