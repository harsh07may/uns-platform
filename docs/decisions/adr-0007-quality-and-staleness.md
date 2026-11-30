# ADR-0007: i3X-aligned quality enum with staleness as an orthogonal flag

**Status:** Accepted 2026-11-30 — signed off by the owner; reverses the quality enum in `../mvp/mvp-design.md` §Topics and payloads
**Date:** 2026-11-30

## Context

The original design used `quality` of `good | stale | bad`, and Plan 1 Task 6 mapped OPC UA
`Uncertain` to `bad`. Two defects (gap I-1):

1. **It conflicts with both relevant standards.** OPC UA status is Good, Uncertain or Bad; i3X 1.0
   requires `Good`, `GoodNoData`, `Bad`, `Uncertain` (F-19). Mapping Uncertain to `bad` discards
   information and labels usable data as faulty.
2. **It conflates freshness with correctness.** A retained `good` value from a source that
   disconnected two minutes ago is not of bad quality; its currency is unknown. Collapsing the two
   into one enum forces a choice between lying about quality and losing the staleness signal — and
   staleness marking is a capability the original design rightly considered important.

## Decision

Two orthogonal fields on every namespace message.

**Quality**, whose value set matches i3X's exactly (only the casing differs: our payloads are
lowercase, i3X uses `Good`, `GoodNoData`, `Bad`, `Uncertain`):

| Value | Meaning | From OPC UA |
| --- | --- | --- |
| `good` | The value is valid | Good |
| `uncertain` | May be valid; the source flagged doubt | Uncertain |
| `bad` | Not valid | Bad |
| `good_no_data` | Valid request, no value exists | — (i3X concept) |

**Staleness**, a separate boolean set when the source's health indicates disconnection and cleared
on recovery, with the reason available on the health topic.

For i3X consumers, which have no staleness concept, a stale `good` value is reported as `Uncertain`
— the honest projection of "possibly valid, currency unknown" into the available vocabulary.
Reporting `Good` would hide a disconnected source. The richer triple remains available on MQTT and
in the control API.

## Consequences

- **Accepted:** two fields instead of one, and consumers must understand both. Justified because the
  information is genuinely two-dimensional and collapsing it loses something real.
- **Accepted:** the i3X projection is lossy in one direction. Documented in
  `../architecture/api-and-extensibility.md` §3.4 so nobody is surprised.
- **Accepted:** Plan 1's envelope schemas, fixtures and the `TestEnvelopeQualityMapping` test change.
  Zero cost today — no code exists.
- **Gained:** OPC UA `Uncertain` survives end to end instead of being flattened to `bad`.
- **Gained:** i3X conformance on this point is a case change for three of four values, with one
  deliberate mapping for staleness, instead of a semantic translation table.
- **Gained:** `good_no_data` gives an honest representation for an unwritten attribute or a window
  with no samples, which previously had none and would have been rendered as a blank or a zero.

## Alternatives

| Alternative | Rejected because |
| --- | --- |
| Keep `good \| stale \| bad` | Conflicts with OPC UA and i3X, and discards Uncertain (gap I-1). |
| Single enum with five values including `stale` | Hides whether the underlying value was good when it went stale, which is exactly what a consumer needs to decide whether to use it. |
| OPC UA status codes verbatim | Hundreds of values, most meaningless outside OPC UA, and they would leak into every consumer and every API response. |
| Staleness as a derived client-side calculation from the timestamp | A consumer cannot distinguish "the value legitimately has not changed" from "the source is gone". Only the platform knows, via gateway health. |
