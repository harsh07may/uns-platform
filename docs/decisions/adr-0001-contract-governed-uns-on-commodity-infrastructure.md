# ADR-0001: Build a contract-governed UNS platform on commodity infrastructure

**Status:** Accepted — confirms and sharpens "Approach B" in `../mvp/mvp-design.md`
**Date:** 2026-11-30

## Context

The repository's original analysis chose to build a core and use open source for the rest, over
assembling open-source components (rejected as weak as a product) and building on an existing
platform (rejected as the wrong positioning). That reasoning was sound but was reached without
market research.

Research since then supports the conclusion for sharper reasons. A UNS is an architectural pattern,
not a product (F-1); the broker beneath it is a commodity and was a baseline expectation rather than
a differentiator at the industry's 2026 showcase event (F-21); and what vendors now compete on is
what happens *after* data lands in the broker (F-21). Three independent sources — an analyst
landscape, a practitioner analysis and an academic governance model — identify the same missing
layer: machine-readable data contracts with validation, versioning, compatibility rules and consumer
tracking (F-4, F-37, F-38). An analyst records that governance, scalability and auditability for
AI-era industrial applications is the question no vendor answered (F-31).

## Decision

Build a platform whose product is the **governed namespace**: modelling, contextualisation,
contracts, lineage and completeness. Consume commodity infrastructure — MQTT broker, time-series
database, identity provider, dashboards — behind replaceable interfaces.

Three defended claims, and only three (`../product/vision-and-positioning.md` §4):

1. The namespace is a governed interface, not a configuration file.
2. Completeness and lineage are provable.
3. Access is open by default — i3X, MCP, plain MQTT.

## Consequences

- **Accepted:** we will never win a feature-count comparison on connectors, dashboards or broker
  capability. Competing there is competing on incumbents' terms with a fraction of their resources.
- **Accepted:** our value depends on a layer customers have not previously bought separately, so
  the sales motion must land on a concrete use case and sell governance upward later
  (`../product/vision-and-positioning.md` §7).
- **Accepted:** infrastructure independence forbids any feature that requires a broker-specific
  extension. Every broker-facing feature must work on Mosquitto (NFR-COMPAT-1).
- **Gained:** a HiveMQ, EMQX or Ignition estate becomes a deployment target rather than a
  competitor.
- **Gained:** a narrow enough scope to build with a small team.

## Alternatives

| Alternative | Rejected because |
| --- | --- |
| Assemble open source (Node-RED, broker, Timescale, Grafana) | Original reasoning holds: nothing proprietary, reads as integration work. Research strengthens it — Crosser and FlowFuse already own flow-authoring ergonomics (F-22), so this would be entering their market with less. |
| Build on UMH Core, Siemens Industrial Edge or similar | Original reasoning holds: inherited roadmap and licence, add-on positioning. |
| Build a broker with modelling built in | Competing with HiveMQ and EMQX on their ground, and it would forfeit infrastructure neutrality, which is a differentiator rather than a limitation. |
| Compete on connector breadth | Kepware and Apache PLC4X already win (F-22). A connector SDK scales further than an in-house driver team. |
| Enter the application layer (dashboards, MES, operator apps) | LNS's third vendor category, where our differentiation does not apply and where the incumbents' applications are mature (F-22). |
