# ADR-0006: Plain MQTT with JSON is canonical; Sparkplug B is an egress bridge

**Status:** Accepted 2026-11-30
**Date:** 2026-11-30

## Context

The original design deferred Sparkplug B as an MVP non-goal without recording why, leaving open
whether it was a sequencing choice or an architectural one. It needs to be the latter, because
Sparkplug is widely treated as the default UNS payload standard and the question will be asked by
every prospect with an Ignition estate.

Sparkplug B defines `spBv1.0/<group>/<msgtype>/<node>/<device>` — effectively two hierarchy levels
plus an optional device — which does not mirror a deep ISA-95 tree. Practitioners either overload
`group_id` and `edge_node_id`, push hierarchy into metric names, or run a separate plain-MQTT layer
for the UNS; opinion is genuinely split on whether this is acceptable practice or a misuse (F-13).
Payloads are Protobuf-encoded with a defined session lifecycle, and Sparkplug 3.0 added broker-side
storage and retained republication of birth certificates (F-14). Against that: Ignition and Cirrus
Link estates are large, and LNS classifies Ignition as an application provider that consumes
DataOps rather than a competitor (F-22) — making those estates a distribution channel.

## Decision

**Plain MQTT 5 with JSON payloads is the canonical namespace representation.** Sparkplug B is
supported as an **egress bridge** from Phase 2 (FR-API-8), mapping a namespace subtree into group and
edge-node identifiers through a documented, configurable and explicitly lossy projection.

## Consequences

- **Accepted:** we are not "Sparkplug native", and some prospects will treat that as a gap. The
  answer is the bridge plus the structural argument, which is defensible on the merits.
- **Accepted:** JSON costs more bytes than Protobuf. At the target rates this is irrelevant, and
  debuggability with `mosquitto_sub` is worth more. Revisit per plane only if profiling says
  otherwise — which is the original design's position too.
- **Accepted:** the bridge's projection loses hierarchy depth. Documented plainly rather than
  glossed, because a silently lossy bridge is worse than an honestly limited one.
- **Gained:** eight location levels instead of two, which is what ISA-95 actually needs (F-9).
- **Gained:** the contract-version-in-topic design (ADR-0004) is expressible. Sparkplug's fixed
  layout has nowhere to put it.
- **Gained:** no SDK required for consumers, and a payload readable without tooling.

## Alternatives

| Alternative | Rejected because |
| --- | --- |
| Sparkplug B as the canonical model | Two usable hierarchy levels against the eight we need; nowhere to express a contract version; Protobuf payloads undermine debuggability. Would force ISA-95 depth into group names or metric names (F-13). |
| Both as first-class canonical representations | Two sources of truth for the same namespace, with reconciliation and divergent retention semantics. The cost is permanent and the benefit is a label. |
| Protobuf on our own topics | Premature optimisation at target rates, and it costs the debuggability that makes the raw plane useful for exploration. Revisit on profiled evidence. |
| No Sparkplug support at all | Ignores a large installed base that is a distribution channel rather than a competitor (F-22). |
