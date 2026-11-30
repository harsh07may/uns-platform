# ADR-0004: Contracts are versioned published interfaces with the major version in the topic

**Status:** Accepted 2026-11-30
**Date:** 2026-11-30

## Context

The original design used JSON Schema for *message envelopes* — raw, UNS, health, metrics, config —
but had no schema for what a Conveyor is. Consequently there was no publish-time validation of
modelled data, no contract versioning, no compatibility rules, no consumer tracking and no migration
process. The UNS envelope carried `"model": "v3"`, a single global version for the entire model set,
so changing one asset type churned the version of every topic (gaps I-3.4, I-2).

Research identifies this as the missing layer and the differentiation opportunity: data contracts
are the named maturity step that lets a namespace validate payloads and evolve safely across sites,
teams and vendors (F-4); a practitioner analysis calls for schema contracts with SLAs covering
types, versioning and failure handling plus a catalog of owners and consumers per topic (F-38); and
an academic governance model specifies a registry as authoritative source with version history,
compatibility checking, consumer tracking, semantic versioning and a 3–6 month migration window
(F-37). Governance and auditability is the question no vendor answered (F-31).

## Decision

**A contract is a published, immutable, semantically versioned schema generated from one asset type
version, plus its governance metadata.** An asset type is an editable draft; a contract is a
published interface. Editing a type changes nothing; publishing a contract does, under checked
rules.

1. **The major version is in the topic**: `uns/v1/<location>/<class>/<asset_type>_v<major>/<signal>`.
2. **Compatibility is computed from the diff, not asserted** — patch, minor or major. The author may
   escalate the classification but never reduce it.
3. **Validation at publish**, with failures quarantined, counted and replayable; never silently
   dropped, never blocking the stream.
4. **Subscribers are tracked per version** from broker subscriptions, i3X client identities,
   configured egress and access logs.
5. **Lifecycle** of draft, published, deprecated and retired, with both versions published during a
   configurable migration window (default 90 days) and retained topics cleared deliberately on
   retirement.
6. **Impact analysis before publication**: affected topics, subscribers, bindings, KPIs and
   downstream contracts.

Full specification in `../architecture/namespace-and-contracts.md` §4.

## Consequences

- **Accepted — the principal product risk:** contracts may be experienced as friction by an engineer
  connecting a machine. Mitigated by a frictionless raw plane (FR-NS-3), inferred draft types
  (FR-MOD-7), live binding preview (FR-API-10) and the usability targets NFR-UX-1 to NFR-UX-3. If
  those fail, the differentiator fails with them.
- **Accepted:** a major version bump moves topics. That is the point — consumers are not silently
  reshaped — but it means migration is real work, which is why the window and subscriber tracking
  exist.
- **Accepted:** validation is in the publish path, so it must cost under 1 ms at p99
  (NFR-PERF-10). If it is not close to free, the first customer under load will ask to disable it.
- **Accepted:** a semantic change that keeps the shape identical is not detectable by diff. Handled
  by author declaration plus mandatory review for major changes (FR-GOV-11). Stated as a limitation
  rather than papered over.
- **Accepted:** subscriber tracking has a known hole — a consumer reading history via SQL is
  invisible. Documented rather than hidden; the i3X history endpoint is the attributable path.
- **Gained:** the global `model` version is replaced by a per-contract semantic version, so one
  type's change affects only its own topics.
- **Gained:** the existing design's immutable revisions, validate-before-publish and CI drift
  checking already provide the machinery; this points it at the right artefact.

## Alternatives

| Alternative | Rejected because |
| --- | --- |
| Contract identity in the payload only, stable topics | A breaking change then silently reshapes a topic consumers depend on — the exact failure a contract exists to prevent. This is the decisive argument. |
| Full semantic version in the topic | Address churn for changes that are compatible by construction, defeating the purpose. |
| Schema documentation without enforcement | What competitors have. Validation without enforcement is documentation (F-2, and §2 of the competitive landscape shows the whole comparison set at `○` here). |
| Generic schema registry (Confluent, Apicurio) | Industrial contracts need unit, engineering-range and ISA-95 semantics these do not model, and the registry must be queryable by the data plane at publish time. This is the one place where building rather than integrating is justified. |
| Reject non-conforming data at the gateway | The gateway does not know the model; it publishes observations. Validation belongs where meaning is assigned. |
| Drop non-conforming data silently | Trust in the namespace would erode invisibly, which is the worst available outcome. |
