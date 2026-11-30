# Architectural Decision Records

Each record states the decision, the context that forced it, the consequences accepted, and the
alternatives rejected with their reasons. Where a decision reverses an earlier one in this
repository, the original reasoning is preserved in the alternatives section rather than deleted.

**Status values:** `Accepted` — the design proceeds on this basis. `Proposed` — the design proceeds
on this basis but the decision has not been signed off by the owner. `Proposed, reverses prior
decision` — as Proposed, and it contradicts a documented earlier choice, so it needs explicit
sign-off.

| ADR | Decision | Status |
| --- | --- | --- |
| [0001](adr-0001-contract-governed-uns-on-commodity-infrastructure.md) | Build a contract-governed UNS platform on commodity infrastructure | Accepted |
| [0002](adr-0002-relational-typed-asset-model.md) | Typed asset model in a relational store; single inheritance; no graph database | Proposed |
| [0003](adr-0003-topic-convention.md) | Three reserved planes, a convention version prefix and variable-depth location paths | Proposed, reverses prior decision |
| [0004](adr-0004-contracts-as-versioned-interfaces.md) | Contracts are versioned published interfaces with the major version in the topic | Proposed |
| [0005](adr-0005-adopt-i3x-for-consumption.md) | Adopt i3X 1.0 as the consumption API; own only the control-plane API | Proposed |
| [0006](adr-0006-plain-mqtt-canonical-sparkplug-bridge.md) | Plain MQTT with JSON is canonical; Sparkplug B is an egress bridge | Proposed |
| [0007](adr-0007-quality-and-staleness.md) | i3X-aligned quality enum with staleness as an orthogonal flag | Proposed, reverses prior decision |
| [0008](adr-0008-rbac-generates-broker-acls.md) | Namespace-scoped RBAC is the single source of truth; broker ACLs are generated | Proposed |
| [0009](adr-0009-autonomous-sites.md) | Sites are autonomous; the enterprise layer aggregates and never gates | Proposed |
| [0010](adr-0010-go-and-typescript.md) | Go for services, TypeScript for the UI; drop Rust from the MVP | **Proposed, reverses prior decision** |
| [0011](adr-0011-two-deployment-units.md) | Two deployment units: edge gateway and site platform | Proposed, reverses prior decision |
| [0012](adr-0012-read-only-toward-the-plant.md) | No code path writes to a controller | Accepted |

**Open questions** that would change a decision here are tracked in
`../product/scope-and-boundaries.md` §6. ADR-0010 is gated on OQ-4, ADR-0005 on OQ-8, and
ADR-0012's permanence on OQ-6.
