# ADR-0005: Adopt i3X 1.0 as the consumption API; own only the control-plane API

**Status:** Accepted 2026-11-30 — the adoption is settled; the conformance *level* remains gated on OQ-8
**Date:** 2026-11-30

## Context

The original design specified "Webhook and REST read API, both authenticated (API keys for the
MVP)" — no resource model, no schema, no pagination, no subscription semantics, no versioning
policy (gap I-3.7).

CESMII released **i3X 1.0** in June 2026: an open, MIT-licensed REST API for contextualised
manufacturing information, backed by 44+ technology providers, shipping an Implementation Guide, an
OpenAPI specification, an automated conformance test suite, an i3X Explorer, a Python client and a
reference MCP server (F-17). Its required surface covers discovery, object types, relationships,
objects, current values, history and managed subscriptions with sequence-number acknowledgement
(F-18); its object model uses OPC-UA-based types with hierarchy via `parentId`, composition via
`isComposition` and optional graph relationships (F-19). It is explicitly a consumption API for
platforms that have already contextualised their data, and does not cover modelling or configuration
(F-20). An analyst assessment: *"the first interoperability standard to launch in the agentic AI
era, when openness through APIs and MCP servers matters more to a platform's value than its features
or user interface"* (F-26).

## Decision

**Adopt i3X 1.0 for consumption; design our own API only for configuration.**

- **i3X 1.0 server** for discovery, typed reads, history and subscriptions. Target **Full 1.0
  Compliance**, verified by the public conformance suite and re-verified in CI on every release
  (FR-API-2).
- **MCP server** for agent access, read-only, matching the CESMII reference server's tool shapes
  where they overlap (FR-API-4).
- **Control REST API** of our own for models, contracts, mappings, gateways, revisions and reviews
  (FR-API-9).
- The two optional i3X write endpoints return **HTTP 501**, and `/info` advertises
  `update.current: false` — which is how a read-only platform should declare itself.
- The domain model was designed against i3X's object model so the projection is mechanical rather
  than a translation layer (`../architecture/domain-model.md` §6).

## Consequences

- **Accepted:** we inherit i3X's design choices — POST-based query endpoints, flat subscription
  endpoints with `subscriptionId` in the body rather than per-subscription URLs, its response
  envelope. Some are not what we would have chosen. Conformance is worth more than taste.
- **Accepted:** a dependency on an external specification's evolution, and on its adoption holding.
  The risk is asymmetric: if i3X stalls we still have a well-specified REST API and lose only the
  badge (`../product/vision-and-positioning.md` §8).
- **Accepted:** Full Compliance requires subscription management with sequence-number sync, which is
  real work. Starting at "1.0 Compatible" is the fallback, but the badge is most of the value, so
  the gap should close within the same phase (OQ-8).
- **Gained:** the lock-in objection has a verifiable answer, not a marketing one. A conformance
  badge is issued by someone else.
- **Gained:** applications built against any i3X platform work against ours, including the i3X
  Explorer on day one — a free, credible demo surface.
- **Gained:** significantly less API design work than inventing an equivalent, and no bikeshedding
  about resource shapes.
- **Gained:** the quality enum, relationship kinds and depth-limit semantics are decided for us,
  consistently (ADR-0007, ADR-0002).

## Alternatives

| Alternative | Rejected because |
| --- | --- |
| Bespoke REST API | Strictly worse on cost, credibility and lock-in. Every competitor has one, which is the problem i3X exists to solve (F-17 problem statement). |
| GraphQL | A second read API splits effort and forfeits conformance. No consumer in the target set asked for it. |
| OPC UA server exposing the namespace | Would make us a source as well as a namespace, inverting the architecture, and imposes OPC UA's complexity on consumers who are mostly IT systems. |
| MQTT only, no REST | Excludes every consumer that cannot hold a subscription — which is most enterprise software — and gives no discovery or history path. |
| Wait for i3X to prove adoption | The cost of adopting now is low, the API is good design regardless, and early conformance is itself a differentiator while the field is small. |
