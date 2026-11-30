# Industrial UNS Platform

Product and architecture blueprint for an industrial **Unified Namespace** platform: software that
turns raw signals from plant equipment into a governed, contracted, queryable namespace that any
consumer — a dashboard, an MES, a cloud model, an AI agent — can trust without asking the person
who built it.

**This repository contains planning artefacts only.** No implementation yet.

---

## What we are building

> A plant's data should be as dependable as its electricity: addressable, documented,
> version-controlled, and provably complete.

A Unified Namespace is an architectural pattern, and the MQTT broker underneath it is a commodity.
The wiring problem it solves is already solved; the meaning problem is not. A broker full of raw tag
values is a message bus, not a namespace — and what the market now competes on is what happens after
the data lands in the broker.

So the product is the layer above the broker, and it defends exactly three claims:

1. **The namespace is a governed interface, not a configuration file.** Every topic is backed by a
   versioned, machine-readable contract. Publishing is validated against it. Breaking changes are
   detected, classified, reviewed, and land on a new version path rather than silently reshaping an
   existing one.
2. **Completeness and lineage are provable.** Not "we don't lose data" — a queryable record of every
   interval, with gaps attributed, and lineage from any KPI back to the raw sample that produced it.
3. **Access is open by default.** CESMII [i3X 1.0](https://i3x.dev/) conformance, an MCP server for
   agents, and plain MQTT with JSON. Verified by a public conformance suite, not asserted.

What we deliberately do not build: a broker, a historian engine, SCADA, MES, dashboards, a flow
canvas, an analytics platform, or any path that writes to a controller.

---

## Where to start

| If you are… | Read |
| --- | --- |
| New to the project | [`docs/product/vision-and-positioning.md`](docs/product/vision-and-positioning.md), then [`docs/architecture/reference-architecture.md`](docs/architecture/reference-architecture.md) |
| Wondering why, not what | [`docs/research/uns-domain-and-ecosystem.md`](docs/research/uns-domain-and-ecosystem.md) — the evidence base every decision cites |
| Here to build | [`docs/mvp/mvp-design.md`](docs/mvp/mvp-design.md), then [`docs/mvp/plan-1-foundations.md`](docs/mvp/plan-1-foundations.md) |
| Reviewing the architecture | [`docs/decisions/`](docs/decisions/README.md) — twelve ADRs with alternatives and trade-offs |
| Looking for the full map | [`docs/README.md`](docs/README.md) |

---

## Current state

- **Phase 0** (prove the pipeline, 12–14 weeks) is specified down to task level and ready to start.
- **All twelve ADRs are accepted.** The stack is **Go** for the gateway, engine, historian sink and
  control API, **TypeScript** for the UI, in **two deployables** —
  [ADR-0010](docs/decisions/adr-0010-go-and-typescript.md),
  [ADR-0011](docs/decisions/adr-0011-two-deployment-units.md).
- **Open questions remaining:** partner inputs (OQ-1, OQ-2), performance baselines (OQ-5), whether
  read-only is permanent (OQ-6), the commercial model (OQ-7) and the i3X conformance level (OQ-8).
  OQ-3, OQ-4 and OQ-9 are closed. **Nothing blocks Phase 0 Task 1** — see the readiness table in
  [`docs/roadmap.md`](docs/roadmap.md) §Phase 0 readiness. Tracked in
  [`docs/product/scope-and-boundaries.md`](docs/product/scope-and-boundaries.md) §6.
- The blueprint was built by researching the domain and the vendor landscape first, then auditing the
  two original planning documents against it. What changed and why is in
  [`docs/research/gap-analysis.md`](docs/research/gap-analysis.md).
