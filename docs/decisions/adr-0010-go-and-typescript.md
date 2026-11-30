# ADR-0010: Go for services, TypeScript for the UI; drop Rust from the MVP

**Status:** **Accepted 2026-11-30** — signed off by the owner; reverses the stack decision in `../mvp/mvp-design.md` §Stack. OQ-4 closed.
**Date:** 2026-11-30

## Context

The original design specified Go for the edge gateway, **Rust for the modelling engine, historian
sink and control API**, and TypeScript for the UI, with message contracts generated into all three
languages and a CI drift gate per language. The stated rationale for Rust: *"The hot path: every tag
x every rule x every site as the product grows. No GC pauses, predictable latency, and pure
computation, so no immature protocol libraries needed."* The stated rationale for the mixed stack:
*"Agents write the code, so we pick the best tool per area rather than one language for the team."*

The repository also states these engineering principles: prefer simplicity over unnecessary
abstraction; avoid premature optimization and speculative features; minimize unnecessary
dependencies; make technology choices based on actual requirements, not trends.

Measured against the actual requirements, the Rust choice does not satisfy them:

- **Target modelling throughput is 5,000 msg/s on one node** (NFR-PERF-5) and **PLC-to-namespace p95
  is under one second** (NFR-PERF-2). Go sustains 5,000 msg/s of JSON decode, transform and publish
  comfortably, and a GC pause in single-digit milliseconds is invisible inside a one-second budget.
  The latency headroom is roughly three orders of magnitude.
- **The design's own reasoning applies.** It justifies Go in the gateway because *"the PLC's OPC UA
  server sets the throughput ceiling, not the client language."* The same holds for the engine: the
  ceiling is the source, the broker and the database.
- **The costs are borne now, the benefit is hypothetical.** Two toolchains, two CI pipelines, two
  code generators (go-jsonschema and cargo-typify) kept in lockstep, no shared internal libraries
  between gateway and engine, context-switching for 2–3 engineers, and a smaller hiring pool — paid
  from week one, against a performance need that does not exist at the stated targets.
- **"Agents write the code" does not change this.** Agents do not pay the integration, debugging,
  release and on-call cost; the team does.

## Decision

**Go for the edge gateway, modelling engine, historian sink and control API. TypeScript with React
for the UI.** Two languages, inside two deployment units (ADR-0011).

Specifics: `gopcua` for OPC UA (already chosen, production-proven on Siemens S7-1500, static binary,
no cgo); `paho.golang`/autopaho for MQTT 5; `bbolt` for the edge outbox (already chosen, embedded,
pure Go); `pgx` with `CopyFrom` for binary COPY into TimescaleDB — the same fastest-ingest path the
original design cited for Rust, available natively in Go.

**Revisit trigger, stated so the decision is falsifiable:** a single node failing to sustain
**25,000 msg/s** of modelling throughput, or **p99 transform latency above 50 ms** at target load,
measured by the load tests the plan already specifies. Either would justify rewriting the specific
hot path — not the whole platform — in Rust.

## Consequences

- **Accepted:** we forgo Rust's latency predictability. At a 1 s p95 budget this is not a real loss,
  and the revisit trigger provides the evidence path if it becomes one.
- **Accepted:** Go's GC means tail latency is less predictable under memory pressure. Mitigated by
  bounded batch sizes, bounded in-flight publication and the existing outbox back-pressure design.
- **Gained:** one toolchain, one CI pipeline, one code generator, one set of shared libraries
  between gateway and engine. For a 2–3 engineer team over 12–14 weeks this is weeks of recovered
  time, spent instead on the contract registry — which is the differentiator.
- **Gained:** shared contract types and test utilities between the gateway and the platform, which
  the split stack explicitly could not have.
- **Gained:** a larger hiring pool, and one language for on-call debugging.
- **Consequence for Plan 1 (applied):** Tasks 1, 3 and 9 changed language and the repository
  structure became one Go module with a shared `internal/contracts/`. Task content, interfaces, test
  names and pass criteria are preserved — the engineering design is good and is not what was
  revised. Task 10 was already Go.
- **The scripted OPC UA test server** (Plan 1 Task 3) was the only non-engine reason for a Rust
  toolchain, and is the one place this decision needed a judgement rather than a translation. It is
  now Python with `asyncua`: a mature server implementation, no compiled toolchain, and it ships in
  no artefact — a CI and development container only. `gopcua`'s server package is experimental, and
  rejecting `async-opcua` for client immaturity while depending on an experimental Go server would be
  inconsistent. Tracked as **OQ-9**; low stakes and reversible, since the scenario format, CLI and
  tests are identical whichever language serves it.

## Alternatives

| Alternative | Assessment |
| --- | --- |
| **Keep Go + Rust + TypeScript as originally designed** | The original reasoning, preserved: Rust gives no GC pauses and predictable latency on the hot path, and the engine is pure computation needing no immature protocol libraries. Both claims are true. They were rejected not because they are wrong but because the requirement they serve does not exist at the stated performance targets, while their cost is paid immediately by a very small team. No other decision in the blueprint depended on this one — only Plan 1's language and the toolchain count. |
| Rust everywhere including the gateway | The original design rejected this correctly: `async-opcua` is 0.x with a small user base, while `gopcua` is production-proven on the exact target PLC. That reasoning stands. |
| Go everywhere including the UI | No. The UI is genuinely stateful and TypeScript with React is the conventional, well-staffed choice (`../design/ux-principles.md` §7). |
| Keep Rust only for the historian sink | The sink is the least latency-sensitive component in the system — it batches. Keeping a whole toolchain for it would be the weakest version of this trade. |
| Decide later | The decision shapes the repository layout, the code generators and CI, all of which are Plan 1 Task 1. Deferring means doing Task 1 twice. |
