# ADR-0002: Typed asset model in a relational store; single inheritance; no graph database

**Status:** Accepted 2026-11-30
**Date:** 2026-11-30

## Context

The original design specified the asset model in one sentence: types such as Station and Conveyor
held in Postgres. That is insufficient to defeat the design's own stated anti-goal — models
hard-coded to one rig — and leaves no basis for contracts, which need a typed schema to generate
(gap I-3.3).

Graph modelling had notable momentum at ProveIt! 2026, with several vendors demonstrating node and
edge visualisation, because graphs express many-to-many relationships that flat hierarchies cannot.
The analyst's caveat was that vendors should lead with the business problem, not the technology
(F-24). Separately, i3X distinguishes exactly three relationship kinds: hierarchical via `parentId`,
compositional via `isComposition`, and anything else as an optional graph relationship (F-19).

## Decision

A full type system — asset types with attributes (data type, UCUM unit, engineering range, required
flag, description), event definitions, KPI definitions and typed relationships — stored
relationally in Postgres alongside the rest of the control plane.

- **Single inheritance** between asset types. An inherited element may be constrained, never removed.
- **Three relationship kinds** — hierarchy, composition, association — matching i3X exactly so the
  projection needs no translation layer.
- **Associations are stored from Phase 1; no graph query engine is built.**
- The **location path is the address**; relationships are the graph. The two are never conflated.

## Consequences

- **Accepted:** single inheritance will occasionally be limiting. Composition is the answer where it
  is, and that is the better model anyway for "a thing that is also a network device".
- **Accepted:** relationship queries are depth-bounded recursive CTEs, matching i3X's own `maxDepth`
  and HTTP 206 truncation semantics (F-19). Unbounded-depth traversal is not supported.
- **Gained:** one datastore for the control plane. Adding a graph database would violate the
  simplicity constraint without a requirement to justify it (NFR-MAINT-4).
- **Gained:** the edges exist, so if a use case later demands graph queries we have the data, not a
  migration.
- **Revisit when:** a named use case requires unbounded-depth or pattern-matching traversal that
  recursive CTEs cannot serve at acceptable latency. That is a query-layer decision, not a
  re-modelling one.

## Alternatives

| Alternative | Rejected because |
| --- | --- |
| Graph database (Neo4j, or Postgres + Apache AGE) for the asset model | Relationship count is bounded by equipment count — thousands, not millions — and the queries are shallow and depth-bounded. A second datastore in the control plane is unjustified complexity today. |
| Multiple inheritance | Diamond conflicts over units and engineering ranges have no good automatic resolution, and the real need is served by composition. |
| Document store with schema-per-type | Loses the relational integrity that contracts, revisions, subscriber indexes and lineage all depend on. |
| Adopt OPC UA information models as the native model | Attractive — i3X's object types are OPC-UA-based (F-19) and companion specifications are the best available default types (F-11). But it imposes OPC UA's full variant and node-class complexity on every type, including those sourced from SQL or REST. Decision: our own model, with companion-specification *import* deferred to Phase 3 (FR-CONN-8). |
| Flat tags with metadata, no type system | What the market already has, and what makes the namespace a message bus (F-2). |
