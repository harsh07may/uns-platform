# Architectural Decision Records

Each record states the decision, the context that forced it, the consequences accepted, and the
alternatives rejected with their reasons. Where a decision reverses an earlier one in this
repository, the original reasoning is preserved in the alternatives section rather than deleted.

**Status values:** `Accepted` — signed off; the design proceeds on this basis. `Proposed` — the
design proceeds on this basis but the owner has not signed it off.

All twelve were accepted on 2026-11-30. Four of them reverse a decision in the original MVP design
and are marked as such in their own status line, so the reversal stays visible rather than becoming
invisible history: **0003** (topic convention), **0007** (quality enum), **0010** (language) and
**0011** (deployment units).

| ADR | Decision | Status |
| --- | --- | --- |
| [0001](adr-0001-contract-governed-uns-on-commodity-infrastructure.md) | Build a contract-governed UNS platform on commodity infrastructure | Accepted |
| [0002](adr-0002-relational-typed-asset-model.md) | Typed asset model in a relational store; single inheritance; no graph database | Accepted |
| [0003](adr-0003-topic-convention.md) | Three reserved planes, a convention version prefix and variable-depth location paths | Accepted *(reverses)* |
| [0004](adr-0004-contracts-as-versioned-interfaces.md) | Contracts are versioned published interfaces with the major version in the topic | Accepted |
| [0005](adr-0005-adopt-i3x-for-consumption.md) | Adopt i3X 1.0 as the consumption API; own only the control-plane API | Accepted *(level: OQ-8)* |
| [0006](adr-0006-plain-mqtt-canonical-sparkplug-bridge.md) | Plain MQTT with JSON is canonical; Sparkplug B is an egress bridge | Accepted |
| [0007](adr-0007-quality-and-staleness.md) | i3X-aligned quality enum with staleness as an orthogonal flag | Accepted *(reverses)* |
| [0008](adr-0008-rbac-generates-broker-acls.md) | Namespace-scoped RBAC is the single source of truth; broker ACLs are generated | Accepted |
| [0009](adr-0009-autonomous-sites.md) | Sites are autonomous; the enterprise layer aggregates and never gates | Accepted |
| [0010](adr-0010-go-and-typescript.md) | Go for services, TypeScript for the UI; drop Rust from the MVP | **Accepted** *(reverses)* |
| [0011](adr-0011-two-deployment-units.md) | Two deployment units: edge gateway and site platform | Accepted *(reverses)* |
| [0012](adr-0012-read-only-toward-the-plant.md) | No code path writes to a controller | Accepted |

**Open questions** that would still change a decision here are tracked in
`../product/scope-and-boundaries.md` §6: ADR-0005's conformance *level* on OQ-8, ADR-0012's
permanence on OQ-6, and ADR-0010's test-fixture language on OQ-9. OQ-4 is closed.
