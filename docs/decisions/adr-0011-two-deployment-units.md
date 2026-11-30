# ADR-0011: Two deployment units — edge gateway and site platform

**Status:** Accepted 2026-11-30 — signed off by the owner; reverses the four-service split in `../mvp/mvp-design.md` §Components
**Date:** 2026-11-30

## Context

The original design specified four services: edge gateway (Go), modelling engine (Rust), historian
sink (Rust) and control API (Rust) — with the control API already folded into the modelling service
"for the MVP", which was the right instinct applied once. The historian sink is a separate binary
subscribing to `#`, yet shares the engine's workspace and types, which is coupling without
isolation (gap I-5.2).

Against the stated principle of avoiding excessive microservices and abstractions without concrete
justification, four deployables for a product that does not yet exist, built by 2–3 engineers, is
not justified by any requirement in the set.

## Decision

**Two deployment units.**

1. **Edge gateway** — protocol adapters, edge derivation, durable outbox, publisher, config agent,
   health (C1–C6).
2. **Site platform** — the entire data plane, control plane and interface layer (D1–D9, P1–P10,
   I1–I5) as one binary with internal module boundaries.

Plus three pieces of infrastructure we do not build: MQTT broker, Postgres with TimescaleDB, and
optionally Grafana.

Module boundaries inside the platform are enforced by package structure and dependency rules, so a
later split follows a seam that already exists.

## Consequences

- **Accepted:** the platform scales as one unit. At single-site volumes nothing needs independent
  scaling, and when something does, the module boundary is the split point.
- **Accepted:** a crash takes the whole platform down rather than one component. Mitigated by what
  already matters more: the edge outbox keeps buffering throughout, the broker queues for the
  platform's persistent session, and window state is restored from the database on restart. A
  60-second restart with no data loss (NFR-REL-9) is a better property than partial availability
  with unclear state.
- **Accepted:** one release artefact for the platform, so a UI fix and an engine fix ship together.
  For a product at this stage that is a feature, not a cost.
- **Gained:** one build, one image, one Compose service, one set of configuration, one place to look
  in a log. For a plant with no platform team (NFR-OPS-1) this is the difference between deployable
  and not.
- **Gained:** no inter-service RPC, no distributed transaction between the model registry and the
  contract registry, no version skew between control-plane components.
- **Why the gateway split is load-bearing and permanent:** different security zone, different
  failure domain, different upgrade cadence, it must keep buffering when the platform is down, and
  IEC 62443 application partitioning (SR5.4) expects exactly this boundary
  (`../architecture/security-and-governance.md` §1).
- **Split further when:** a component's resource profile genuinely diverges — most plausibly the i3X
  API under many concurrent consumers, or the historian sink at very high ingest. Both are
  measurable, and neither is near at the stated targets.

## Alternatives

| Alternative | Rejected because |
| --- | --- |
| Four services as originally designed | No requirement justifies it; the cost is four deployment surfaces and inter-service coupling for a 2–3 engineer team. |
| One single unit including the gateway | The gateway must be independently deployable into a different security zone with a different lifecycle. This split is required, not chosen. |
| Full microservice decomposition per component | Nineteen components; a distributed system's failure modes in exchange for scaling nobody needs. Directly contrary to the stated engineering principles. |
| Separate the historian sink only | Defensible — it is a namespace consumer like any other — but it shares types, config and release cadence with the engine. Separating it buys isolation we do not need and costs a deployment surface. It is also the most likely first split, and the module boundary is already drawn for it. |
