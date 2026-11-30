# Product Vision and Positioning

**Status:** Accepted 2026-11-30 — supersedes the "Intent" section of `docs/mvp/mvp-design.md`
**Last updated:** 2026-11-30
**Evidence:** `docs/research/uns-domain-and-ecosystem.md` (findings `F-n`)

---

## 1. The problem

A plant's data is trapped in the systems that produced it. A PLC knows a conveyor is running; a
historian knows a tag changed; nobody knows that *this* reject belongs to *that* batch on *that*
line during *that* shift. Every new consumer of plant data — a dashboard, an MES, a cloud model, an
AI agent — gets wired directly to the sources, so integration cost grows with the product of
sources and consumers, and every change breaks something downstream (F-3).

The Unified Namespace is the accepted answer to the wiring problem: publish once, subscribe
independently (F-1). It has become the dominant integration pattern inside the plant, and the
broker underneath it is now a commodity — a shared MQTT broker connecting fifty vendors was the
baseline expectation at ProveIt! 2026, not a differentiator (F-21).

**The wiring problem is solved. The meaning problem is not.** A broker full of raw tag values is a
message bus, not a namespace (F-2). Meaning, units, ranges and relationships need a layer above it
(F-38), and the thing that makes that layer trustworthy at scale is a data contract: a
machine-readable schema that lets the namespace validate what is published and evolve safely across
sites, teams and vendors (F-4).

That layer is where the market now competes (F-21) and it is where the market is weakest. Three
specific failures recur:

1. **Contracts are documentation, not enforcement.** Models exist as mapping configuration. Nothing
   stops a publisher from changing a payload shape, a unit, or the meaning of a value under a topic
   that consumers already depend on. Compatibility is a convention and a conversation.
2. **Completeness is a claim, not a record.** Store-and-forward, QoS, persistent sessions and
   retained messages are four different mechanisms solving four different problems, and they are
   routinely conflated (F-8). Deployments ship believing they lose no data; a documented case exists
   of a publisher whose path silently bypassed the offline queue entirely (F-35).
3. **Access is proprietary.** Each platform exposes its own REST API, so applications are built
   against one vendor and cannot move (F-17 problem statement). This now costs more than it used to:
   openness through APIs and MCP servers has started to matter more to a platform's value than its
   feature list or its user interface (F-26).

And one unanswered question, recorded by an analyst at the industry's own showcase event: what
happens when quickly-built applications and AI agents must clear the governance, scalability and
auditability bar that industrial software demands (F-31). Nobody had a good answer.

## 2. Vision

> **A plant's data should be as dependable as its electricity: addressable, documented,
> version-controlled, and provably complete — so any consumer, human or machine, can trust it
> without asking the person who built it.**

## 3. Positioning statement

**For** plant automation and data engineers who need machine data to reach other systems reliably,
**our product is** a Unified Namespace platform **that** turns raw industrial signals into a
governed namespace where every topic is backed by a versioned contract, every value is traceable to
the sample that produced it, and completeness is a tested guarantee rather than a promise.

**Unlike** industrial DataOps tools that treat the data model as mapping configuration, **we treat
the namespace as a published interface with the same discipline a software team applies to an API**
— schemas, semantic versions, compatibility rules, consumer tracking, review and audited migration
— and we expose it through the open i3X standard rather than a proprietary API.

**Category:** Industrial DataOps / Unified Namespace platform — a pureplay neutral data layer in
LNS's first category (F-22), with no preference for where the data ends up.

## 4. The three things we are actually better at

These are the only claims we defend. Everything else in the product exists to make them true.

### 4.1 The namespace is a governed interface, not a configuration file

Every published topic belongs to a **contract**: a named, semantically versioned schema defining
attributes, types, units, engineering ranges, events, KPIs and relationships. The contract is
addressable in the topic itself, so a consumer subscribes to a version and a breaking change
arrives on a new path instead of silently reshaping an old one. Publishing is validated against the
contract; non-conforming data is quarantined and counted, never silently accepted and never allowed
to block the stream. Changes go through compatibility checking, show their affected subscribers
before publication, and leave an audit trail.

*Why we can win here:* the need is independently identified by a practitioner analysis (F-38), an
analyst landscape (F-4) and an academic governance model (F-37). The nearest implementation, UMH's
open-source topic convention, proves the topic mechanics work — contract in the topic, version
pinned — but ships a config entry naming a model version, not a registry with compatibility rules,
consumer tracking and audited migration. HighByte's models and instances are the most mature
modelling layer in the market and are a mapping definition, not a published contract. No vendor
leads with governance as the product promise, and governance is the question the market admits it
has not answered (F-31).

### 4.2 Completeness and lineage are provable

Per-source sequence numbers, a durable on-disk outbox at the edge, acknowledgement only after the
database commit, idempotent writes, event-time processing so late data lands in its correct window,
and refusal to let a replay overwrite newer state. On top of that machinery, two things the
machinery alone does not give you:

- **A completeness record.** Gap detection per source per interval, exposed as a queryable
  guarantee and an SLO, not a debug counter. "Show me every minute of the last quarter where this
  line's data was incomplete" is a question with an answer.
- **Lineage in both directions.** Backwards: this OEE figure came from these raw samples, through
  this model revision, under this contract version. Forwards: changing this tag affects these
  topics and these subscribers.

*Why we can win here:* this is the hardest property to retrofit and the easiest to get subtly
wrong (F-8, F-35, F-36). The existing engineering plan in this repository already specifies the
correctness machinery and the failure drills that prove it — broker outage, network cut, process
kill mid-publish, buffer exhaustion — as named tests with pass criteria. That work is a genuine
head start, and no competitor publishes a comparable guarantee.

### 4.3 Open access on day one

The namespace is readable through **i3X 1.0** — CESMII's open, MIT-licensed, conformance-tested
REST API for contextualised manufacturing information, backed by 44+ technology providers (F-17) —
with Full 1.0 Compliance proven by the public conformance suite rather than asserted. Alongside it:
an **MCP server** so AI agents can browse and query the namespace under the same role-based
permissions as any other consumer, and plain MQTT 5 with JSON payloads so anything that speaks MQTT
can subscribe without an SDK.

*Why we can win here:* adopting a standard with a conformance suite converts an unverifiable
marketing claim into a testable one, costs far less than designing a bespoke API, and removes
lock-in as a buying objection. F-26 says this now matters more than features. Incumbents have an
installed base of applications built against their proprietary APIs and therefore a reason to move
slowly; we have none.

## 5. What we are deliberately not

Stated here because a clear boundary is the product decision (full detail in
`scope-and-boundaries.md`):

- **Not a broker.** Mosquitto for a single site, EMQX or HiveMQ at scale. Pluggable, never built.
- **Not a historian engine.** TimescaleDB. We own the schema and the ingest path, not the storage.
- **Not a SCADA, HMI or MES.** We publish the namespace those systems read.
- **Not a BI or dashboard tool.** Grafana and the customer's existing stack. We build the namespace
  governance surface, not charts.
- **Not a flow-authoring canvas.** Node-RED, FlowFuse and Crosser own that, and it is a product in
  itself (F-22). Declarative transforms with a sandboxed script escape hatch is the boundary.
- **Not a protocol breadth play.** Kepware and Apache PLC4X win on driver count. OPC UA deep and
  correct first, then a connector SDK.
- **Not an analytics or ML platform.** We are the governed input to one.
- **Not an OT security product.** Claroty, Nozomi and Dragos territory.
- **Not a control system.** Read-only by design, enforced in code and tested (see OQ-6).

## 6. Why this is a product and not an integration project

The MVP design document names the right anti-goal: "a demo that is really a hand-wired Node-RED
integration we cannot sell." The test of whether we have escaped it is not how the demo looks, it
is whether these three statements are true:

1. **The second plant costs a fraction of the first.** Contracts, models and namespace profiles are
   portable artefacts; connecting a new site is configuration, not code. The anti-goal "models
   hard-coded to this rig, so the next plant means rewriting code" is defeated by a real type
   system with versioned contracts, not by a table of type names.
2. **A consumer we have never met can use the namespace without us.** i3X conformance and published
   contracts mean an integrator or an AI agent can discover, understand and consume the namespace
   from its own documentation.
3. **A change to the namespace is reviewable.** Diff, impact analysis, approval, audit. This is
   what makes it an engineering product rather than a configuration tool, and it is what F-31 says
   the market is missing.

## 7. How we sell it

Per F-30 — the leaders in this market picked a high-value use case, wired it up, validated it and
expanded; they did not spend eighteen months designing an enterprise ontology first — and per F-34,
phased rollout beats cutover.

The sales motion must therefore be **one line, one use case, two weeks**, on a namespace design
that is still correct at fifty sites. Land with a single contract (OEE and downtime on one line),
expand by adding lines and contracts, and only then sell the governance story upward to the
architect who has to live with fifty sites. The governance differentiation is what wins the
*second* and *fiftieth* line, not the first — but it has to be in the architecture from the first,
because it cannot be retrofitted.

System integrators are a channel, not just a competitor: the contract registry and i3X conformance
make their work repeatable across customers, which is their business model.

## 8. Risks to this position

| Risk | Assessment | Response |
| --- | --- | --- |
| A broker vendor absorbs contract governance from below | Live and credible. HiveMQ Pulse is already a broker moving into contextualisation with a semantic graph (F-23). | Our advantage is depth of governance and standards neutrality, not proximity to the broker. Stay broker-agnostic so a HiveMQ estate is a deployment target, not a competitor. |
| HighByte adds a real contract registry | Plausible; they have the modelling vocabulary and an i3X connector already (section 4, competitor notes). | Ship the governance workflow — diff, impact, review, audit, migration — not just the schema store. The workflow is the harder half and is where their installed base of existing mappings slows them down. |
| i3X fails to achieve adoption | Possible but asymmetric. 44+ providers, MIT, conformance suite, analyst endorsement (F-17, F-26). | Cost of adopting it is low and the API surface is good design regardless. If it stalls we still have a well-specified REST API and we lose only the conformance badge. |
| Contracts are seen as friction by the people doing the work | The real risk. An OT engineer connecting a machine on a Tuesday does not want a schema review. | The `_raw` exploration path must be frictionless and contracts must be *inferred* from observed data as a first draft, then promoted. Governance applies at publish, not at exploration. This is a UX requirement, not a policy one — see `docs/design/ux-principles.md`. |
| Scope creep into MES/analytics under customer pressure | Near-certain; every customer will ask. | The non-goals list in `scope-and-boundaries.md` is the artefact to point at, and integration points exist precisely so the answer is "yes, through this interface" rather than "yes, we will build it". |
| Single-vendor lock-in objection turned against us | Fair objection to any platform. | i3X conformance, plain MQTT, JSON payloads, SQL-accessible history and full config export are the answer: every artefact a customer creates is readable without us. |
