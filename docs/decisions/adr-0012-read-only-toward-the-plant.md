# ADR-0012: No code path writes to a controller

**Status:** Accepted (permanence gated on OQ-6)
**Date:** 2026-11-30

## Context

The original design made read-only a scope boundary — "writing to PLCs or any control action" was
an MVP non-goal — and enforced it well: no OPC UA write calls exist in the gateway code, verified by
a test that greps for write, call and node-management methods on OPC UA types. The anti-goal
"anything that could change machine behaviour on the partner's equipment" was correctly identified.

What was missing is the recognition that this is a **security and commercial property**, not merely
a sequencing decision. An industrial security review's first question about any new software on the
control network is what it can do to the plant. IEC 62443 frames this as a conduit property: the
direction and capability of the channel between zones (F-16).

## Decision

**No component of this platform contains a code path that writes to, calls a method on, or modifies
the address space of a controller or any other source system.** This is:

1. **Enforced in code**, by an automated test that fails the build on the presence of any such call
   (FR-CONN-5, NFR-SEC-1).
2. **Advertised in the API.** The two optional i3X write endpoints return HTTP 501 and `/info`
   advertises `update.current: false` and `update.history: false`, so a client knows before it tries
   (ADR-0005).
3. **Extended to context systems.** Pull adapters read from MES, ERP, SQL and REST sources; nothing
   writes back. The moment we write to an MES we are an integration platform, which is an explicit
   non-goal.
4. **Stated as a product claim**, not an MVP limitation
   (`../product/vision-and-positioning.md` §5).

## Consequences

- **Accepted:** closed-loop use cases are out of reach — no setpoint writing, no recipe download, no
  automated response. Those are a different product with a different risk profile, a different
  liability position and a different safety-assessment burden.
- **Accepted:** some prospects will see it as a limitation. The response is that it is the reason
  their security review takes a week rather than a quarter.
- **Gained:** the hardest question in an industrial security review — what can this do to my plant? —
  has a short, verifiable answer.
- **Gained:** deployment is dramatically easier. A read-only client on the control network with one
  outbound connection is a different conversation from a system that can write.
- **Gained:** no liability for machine behaviour, and no need for a safety assessment of our
  software.
- **Gained:** the gateway can be approved for a production line without a plant trial, which
  shortens every sales cycle.
- **Open (OQ-6):** whether this is permanent or a Phase 4+ capability. The recommendation is
  **permanent**, and that write-back, if ever wanted, should be a separate product with its own
  safety case rather than a flag in this one. Reversing it would invalidate claims 1 to 4 and
  require re-running every security conversation with every existing customer.

## Alternatives

| Alternative | Rejected because |
| --- | --- |
| Write capability behind a configuration flag | A flag that can be enabled is a capability that exists. The security review must then assess the enabled case, which forfeits the entire benefit. |
| Write capability in a separate optional component | Better than a flag, and the correct shape if this is ever revisited — but it is a different product with its own safety case, not a module of this one. |
| Read-only as an MVP-only non-goal, as originally stated | Understates it. The property is worth more as a permanent product claim than as a temporary scope limit, and it costs nothing we want. |
