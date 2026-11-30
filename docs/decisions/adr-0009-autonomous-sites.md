# ADR-0009: Sites are autonomous; the enterprise layer aggregates and never gates

**Status:** Accepted 2026-11-30
**Date:** 2026-11-30

## Context

Multi-site was correctly an MVP non-goal, but nothing in the original design was checked against it,
and two choices actively obstructed it: a single global model version, and a fixed-depth path rooted
at a literal `<enterprise>` segment (gap I-3.8).

Research shows federation is implemented by bridging site brokers to a central enterprise broker,
and that the hard parts are authentication, authorisation and topology across partly-trusted sites,
plus per-site isolation, loop prevention and topic filters, with no canonical standard (F-32). A
broker covers hierarchical namespace and pub/sub, but persistence, replay, request/reply and secure
federation must be added around it (F-33). Separately, cross-site KPI comparison only works if the
*contract* is shared, not merely the convention (UC-8).

## Decision

**A site is autonomous. The enterprise layer aggregates and must never be a dependency.**

1. A site keeps acquiring, modelling, validating, publishing and historising with the enterprise
   link down, indefinitely.
2. **Contracts flow down, data flows up.** A central contract registry is authoritative for
   definitions, replicated to sites. Data moves the other way, filtered.
3. Bridges are **outbound and filtered** — a selected `uns/v1` subtree only, never the raw or system
   planes, never `#`.
4. The **enterprise namespace is read-only**. Nothing publishes into it but site bridges.
5. **Loop prevention is explicit**: topic filters plus a site identity segment, with bridge
   configuration generated from the site registry rather than hand-written.
6. **Per-site identity and isolation**: each bridge is a distinct principal scoped to its own
   subtree, so a compromised site cannot publish into another's namespace.

Phase 3 (FR-MGMT-8, FR-MGMT-9). Design detail and the remaining open questions in
`../architecture/deployment-architecture.md` §4.

## Consequences

- **Accepted:** contract version skew between sites during a staged rollout is a first-class state
  the registry must represent, not an error. Site A on `conveyor@2.0.0` while Site B is on `1.3.0`
  must be expressible, and the enterprise namespace must carry both.
- **Accepted:** the enterprise layer cannot enforce a contract change at a site. It can only
  publish the definition and report conformance. Central enforcement would make the enterprise a
  dependency, violating rule 1.
- **Accepted:** whether the enterprise layer historises or only aggregates current state is still
  open. Historising duplicates storage; not historising makes cross-site historical queries a
  federated query problem. Recorded as a Phase 3 design question rather than guessed now.
- **Gained:** a plant never loses its data platform because a WAN link or a corporate service is
  down — the requirement that matters most to the people who run the plant.
- **Gained:** cross-site comparison is meaningful, because the contract rather than the convention
  is shared.
- **Consequence for today:** this is why `enterprise` and `site` are the two required namespace
  profile levels (ADR-0003) — it makes location paths globally unique without injecting a prefix at
  the bridge — and why contracts are versioned per type rather than globally (ADR-0004).

## Alternatives

| Alternative | Rejected because |
| --- | --- |
| Central platform, thin edge collectors | A plant stops working when the WAN does. Unacceptable in manufacturing, and it is the failure mode that discredited the first wave of cloud IoT platforms (F-28). |
| Peer-to-peer mesh of sites | No authoritative contract registry, so cross-site comparison degrades to convention. Topology and loop prevention become far harder (F-32). |
| Writable enterprise namespace | Two sites start disagreeing about the same topic and there is no arbiter. |
| Bridge everything, filter at the enterprise | Wastes WAN bandwidth, exports raw and system planes outside the site's trust boundary, and makes a site's internal topics visible enterprise-wide. |
| Defer all federation thinking to Phase 3 | The authorisation model, contract versioning and path structure all have to be federation-shaped from the start, and retrofitting them would be expensive. |
