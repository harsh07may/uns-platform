# Target Users and Industrial Use Cases

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30

---

## 1. Who the product is for

### 1.1 Primary user — the namespace owner

**Who:** A controls engineer, plant automation engineer, or OT/IT hybrid engineer who has been made
responsible for "getting the data out". Often one person per site, sometimes a two-person team at a
company with several plants. At a system integrator, the same role is a consultant doing it for
many customers.

**Context:** Knows PLCs, tags, OPC UA and the plant's equipment intimately. Is not a software
engineer but reads JSON, writes SQL and is comfortable in a terminal. Has been burned by a
spreadsheet of tag mappings that nobody can read a year later. Under pressure to deliver a
dashboard this month, and will inherit the consequences for five years.

**Jobs:**
- Connect a new machine and find out what its tags actually mean.
- Turn tags into something a colleague in another department can understand without a phone call.
- Answer "why is this number wrong?" quickly, including when it was wrong last Tuesday.
- Add a line without redoing the previous one.
- Hand the namespace to a successor, or to an integrator, without a knowledge transfer meeting.

**What makes them choose us:** exploration is fast and requires no modelling up front; promoting a
discovered tag into a contracted attribute is a few keystrokes; and when someone asks where a
number came from, the answer is a query rather than an investigation.

**What would make them reject us:** having to define a schema before seeing any data. This is the
principal product risk and drives a hard requirement (FR-NS-3, FR-MOD-7).

### 1.2 Primary user — the data consumer

**Who:** An analytics engineer, data scientist, application developer, or increasingly an AI agent
acting on their behalf. Sits in IT, a central digital team, or a vendor's application.

**Context:** Does not know the plant. Does not want to know which PLC a value came from. Needs to
know what a field means, what unit it is in, how fresh it is, whether it is trustworthy, and
whether it will still be there next quarter.

**Jobs:**
- Discover what data exists without asking an OT engineer.
- Understand a field's meaning, unit and valid range from the data itself.
- Subscribe to a stable interface and not be broken by an upstream change.
- Pull history for a model or a report with the same semantics as the live stream.
- Know when data is missing rather than silently averaging over a gap.

**What makes them choose us:** self-describing contracts, i3X so their code is portable, honest
quality and staleness signalling, and version pinning so an upstream change is a migration they
schedule rather than an outage they discover.

### 1.3 Secondary user — the platform operator

**Who:** An IT or OT infrastructure engineer who deploys, secures, monitors and upgrades the thing.
At a small plant this is the same person as 1.1. At an enterprise it is a different team with
different priorities and a security review.

**Jobs:** deploy it inside the plant's network rules; prove it to a security review; monitor it;
upgrade it without losing data; manage certificates and identities; roll back a bad change.

**What makes them choose us:** IEC 62443-shaped network story, outbound-only from the OT zone,
read-only by design, no inbound connections to the control network, standard identity integration
(OIDC), a real audit log, and container-based deployment that fits existing tooling.

### 1.4 Buyer — the plant digital lead

**Who:** Head of manufacturing IT, plant manager with a digital mandate, or a corporate Industry
4.0 / operational excellence function.

**Buys on:** time to the first working use case, cost of the second and tenth line, whether the
architecture survives an audit and a vendor change, and whether it unblocks the AI pilot that is
currently stuck on data quality.

**Does not buy on:** protocol count, number of connectors, or dashboard screenshots.

### 1.5 Channel — the system integrator

Not a user of the product so much as a multiplier. An SI's economics depend on repeatability.
Portable contracts, exportable configuration and a standard API let them build once and deploy
across customers, which is the opposite of what a proprietary platform does for them. Treat SI
enablement as a Phase 2+ product concern (connector SDK, config-as-code export, multi-customer
templates), not an afterthought.

### 1.6 Non-users — people we are explicitly not serving

- **Machine operators.** They need an HMI or an operator app. We publish the data those read.
- **Process engineers doing analysis.** They need Seeq, TrendMiner or a notebook. We are the input.
- **Maintenance technicians.** They need a CMMS. We feed it.
- **Executives.** They need a BI dashboard. Grafana or the corporate stack reads from us.

Serving any of these groups directly would pull us into the application layer, where LNS's third
category of vendors already competes (F-22) and where our differentiation does not apply.

---

## 2. Industrial use cases

Ordered by whether they justify the MVP, the near roadmap, or later. Each names the contracts and
capabilities it needs, which is the trace from use case to requirement.

### 2.1 UC-1 — Machine and line effectiveness (OEE and downtime) — **MVP**

**Situation:** A line's output is known at the end of the shift from a manual count. Nobody knows
where the time went, and the three people who could guess disagree.

**Need:** Availability, performance and quality per machine and line, continuously, with downtime
attributed to a cause and a timestamp, computed the same way at every site.

**What the platform does:** counts parts and rejects from signal edges or PLC counters; derives
state (running, stopped, starved, blocked) from signals; computes availability, performance,
quality and OEE on a rolling and shift window, using ISO 22400-2 definitions (F-15) so the numbers
reconcile with anyone else's; publishes them as contracted KPIs; retains window state across
restarts so a redeploy does not zero the shift.

**Contracts:** `machine_v1`, `line_v1`. **Capabilities:** connectivity, edge counting, event-time
windowing, KPI engine, namespace, historisation. **Why first:** it is the use case every plant
wants, it exercises the whole pipeline end to end, and it is the demo already designed in
`docs/mvp/mvp-design.md`.

### 2.2 UC-2 — Cause and effect across subsystems — **MVP**

**Situation:** Rejects rise. Somebody eventually notices the compressed air pressure was low.

**Need:** Correlate a process variable with a quality outcome on one timeline, without building a
bespoke integration to do it.

**What the platform does:** publishes both the utility measurement and the quality event into the
same namespace with aligned, event-time-correct timestamps and a shared asset hierarchy, so the
correlation is a query rather than a project.

**Contracts:** `machine_v1`, `utility_v1`. **Capabilities:** multi-source ingestion, time
alignment, clock-skew detection, historisation. **Why first:** it is the demo moment that proves
the namespace is more than a tag relay, and it is already in the demo storyline.

### 2.3 UC-3 — Serving a new consumer without touching the plant — **MVP**

**Situation:** A new dashboard, a cloud model or a corporate analytics team needs plant data. Today
this means a new OPC UA client on the control network, a change window, and a risk conversation.

**Need:** Add a consumer in minutes with no change to PLCs, no new connection into the OT zone, and
no involvement from the controls engineer.

**What the platform does:** the consumer subscribes to an MQTT subtree, calls i3X, or receives a
webhook, authorised by a namespace-scoped role. Nothing upstream changes. This is the core UNS
value proposition (F-3) and the thing the buyer is actually buying.

**Capabilities:** namespace, pub/sub distribution, RBAC, i3X API, webhooks.

### 2.4 UC-4 — Surviving the network — **MVP**

**Situation:** The link between the plant and the server room drops for an hour. A shift's data is
gone, or worse, half gone and nobody knows which half.

**Need:** No loss, no duplicates, and a record proving it.

**What the platform does:** durable edge outbox, ordered replay, idempotent storage, gap detection,
and a completeness record that can be queried after the fact (differentiator 4.2).

**Capabilities:** store-and-forward, dedup, completeness SLO. **Why first:** it cannot be
retrofitted and it is the claim competitors make loosely (F-8, F-35).

### 2.5 UC-5 — Governed change to a live namespace — **Phase 1**

**Situation:** A model needs a new field, a unit was wrong, or an attribute must be renamed. Six
consumers depend on the topic and nobody knows who they are.

**Need:** Make the change, know who it affects, let them migrate, and keep a record.

**What the platform does:** contract diff with compatibility classification; the list of current
subscribers to the affected version; additive changes published in place; breaking changes
published to a new version path with both live during a migration window; retirement that clears
retained state deliberately; full audit trail.

**Contracts:** all. **Capabilities:** contract registry, compatibility checking, consumer tracking,
audit. **Why this is the differentiator:** it is the use case nobody else designs for, and the one
that decides whether the namespace is still trustworthy in year three (F-4, F-37, F-31).

### 2.6 UC-6 — Feeding the enterprise data platform — **Phase 2**

**Situation:** The lakehouse team wants plant data. The current answer is a nightly CSV export, or
a direct historian query that nobody is comfortable with.

**Need:** Continuous, schema-stable delivery into Kafka, a lakehouse or a cloud service, with the
same semantics as the namespace.

**What the platform does:** egress connectors from namespace subtrees, with the contract travelling
with the data so the downstream schema is derived rather than hand-maintained. Note the boundary
from F-10 and the landscape's own warning: there is no direct OT-to-lakehouse path that is not
reverse ETL at plant scale — the namespace is the integration point, and Kafka is the highway.

**Capabilities:** egress connectors, contract export, back-pressure handling.

### 2.7 UC-7 — Governed AI and agent access — **Phase 2**

**Situation:** An AI pilot is stuck because the model cannot be trusted with plant data: the agent
either has no context and hallucinates, or has a database credential and nobody can say what it
touched.

**Need:** Let an agent discover and query the namespace, scoped by role, with every access logged
and no write path.

**What the platform does:** an MCP server exposing namespace browse, contract lookup, current value
and history as tools, authorised by the same RBAC as a human, read-only, fully audited. Contracts
are what give the agent its context — units, ranges, meaning — which is precisely the
"context engineering" gap the analysts name (F-25, F-31).

**Capabilities:** MCP server, RBAC, audit, contract registry.

### 2.8 UC-8 — Multi-site comparison — **Phase 3**

**Situation:** Four plants each report OEE. The numbers are not comparable because each site
defines availability differently.

**Need:** One contract definition applied at every site, with site-level namespaces federated into
an enterprise view.

**What the platform does:** central contract registry replicated to sites; per-site namespaces
bridged into an enterprise namespace with filtered subtrees; comparison is possible because the
contract, not the convention, is shared. Note F-32: the hard part is authorisation and topology
across partly-trusted sites, not the bridging.

**Capabilities:** federation, central registry, per-site identity and isolation.

### 2.9 UC-9 — Energy and sustainability reporting — **Phase 3**

Energy per unit produced, per line, per product. Needs utility metering contracts and the
production context to divide by — which the namespace already has, making this mostly a contract and
a KPI rather than new platform capability. Included because it is a common budget source and
increasingly a regulatory one.

### 2.10 Use cases we decline

| Use case | Why not |
| --- | --- |
| Closed-loop control / write-back to PLCs | Read-only is a security property and a liability boundary (OQ-6). A different product with a different risk profile. |
| Predictive maintenance models | We are the governed input. Model training and serving is an analytics platform's job. |
| Operator work instructions / e-SOP | Application layer. Tulip's territory. |
| Scheduling, dispatch, work orders | MES/MOM. We consume this context to enrich, we do not own it. |
| Quality management records, batch genealogy | MES and LIMS. We can publish the signals they need. |
| OT asset inventory and vulnerability management | OT security products. Adjacent discipline (F-16 note). |

---

## 3. Traceability

| Use case | Phase | Primary requirements |
| --- | --- | --- |
| UC-1 Effectiveness | MVP | FR-CONN-1..4, FR-CTX-1..6, FR-NS-1..6, FR-OBS-1 |
| UC-2 Cause and effect | MVP | FR-CONN-1, FR-CTX-2, FR-CTX-7, NFR-REL-5 |
| UC-3 New consumer | MVP | FR-NS-1, FR-API-1, FR-SEC-3..5 |
| UC-4 Surviving the network | MVP | NFR-REL-1..6, FR-OBS-4..6 |
| UC-5 Governed change | Phase 1 | FR-GOV-1..8, FR-UX-4 |
| UC-6 Enterprise platform | Phase 2 | FR-API-6..8 |
| UC-7 AI and agents | Phase 2 | FR-API-4..5, FR-SEC-4, FR-SEC-8 |
| UC-8 Multi-site | Phase 3 | FR-MGMT-6..8, FR-SEC-6 |
| UC-9 Energy | Phase 3 | FR-MOD-1, FR-CTX-5 |
