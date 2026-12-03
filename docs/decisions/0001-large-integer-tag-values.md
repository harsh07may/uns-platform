# 1. Storing large integer tag values exactly

Date: 2026-11-30
Status: Accepted

## Context

The `value` field of both message envelopes is a JSON Schema union type, and
the raw envelope's `type` enum includes `Int64` and `UInt64`. Two things in the
pipeline reduce such a value to a 64-bit float, and both do it silently:

1. **Decoding.** `encoding/json` decodes a JSON number into `interface{}` as
   `float64`, and declaring `value` as `"number"` makes cargo-typify generate
   `f64` on the Rust side too. A value whose magnitude exceeds 2^53 changes
   without an error: `9007199254740993` becomes `9007199254740992`.
2. **Storage.** The historian writes numeric values into `samples.num`, a
   `DOUBLE PRECISION` column, which has the same 2^53 limit.

This is not hypothetical for the tags this platform is built to carry. A PLC
lifetime counter (parts produced, machine-hours, metres drilled) and a 64-bit
device serial both reach that range, and a counter is exactly the kind of tag
a consumer computes deltas from, where an off-by-one is a wrong answer rather
than a rounding artefact.

Fixing the decode path alone would be incoherent: the value would be exact in
memory and approximate the moment it was stored.

## Decision

Carry integral tag values exactly from the wire to the database.

**Contract.** `value` is declared as an `anyOf` with an explicit
`{"type": "integer"}` branch ahead of `{"type": "number"}`, rather than as
`"number"`. This is what makes the generated types able to hold an integer:
cargo-typify emits an `i64` branch, and go-jsonschema still yields
`interface{}`, which `contracts.DecodeRawEnvelope` fills by reading the number
with `json.Decoder` in `UseNumber` mode and converting it according to the
declared `type`.

**Storage.** `samples` carries a nullable `num_i64 BIGINT` beside `num`:

| Declared `type`            | `num`              | `num_i64` | `txt`            |
| -------------------------- | ------------------ | --------- | ---------------- |
| `SByte`…`Int64` (signed)   | approximate double | exact     | null             |
| `Byte`…`UInt64` ≤ 2^63−1   | approximate double | exact     | null             |
| `UInt64` > 2^63−1          | approximate double | null      | exact decimal    |
| `Float`, `Double`          | the value          | null      | null             |
| `String`, `DateTime`       | null               | null      | the value        |
| `Boolean`                  | 1 or 0             | null      | null             |

`num` stays populated for every numeric sample, so charting, aggregation and
every existing numeric query keep working for all tags without knowing which
column holds the exact value. A consumer that needs exactness reads `num_i64`.

## Alternatives considered

**Store large integers in the existing `txt` column.** Rejected. It would
split one tag across two columns by magnitude, so a counter would land in
`num` while small and in `txt` once it grew past 2^53 — the point at which
numeric SQL over its history silently starts skipping rows. Counters are the
tags most likely to be aggregated, which is the worst place to lose numeric
typing.

**Document the limit as accepted and fix only the in-memory path.** Rejected.
The gap is reachable by ordinary tags in the target domain, and an exact
in-memory value written to an inexact column buys nothing.

**Make `num` a `NUMERIC`.** Rejected. It would be exact for every case,
including `UInt64` above 2^63−1, but `NUMERIC` is variable-length and slower
in binary `COPY`, and the replay path has to sustain 12,000 messages/s. A
fixed-width `BIGINT` keeps that path cheap.

## Consequences

- One extra nullable 8-byte column. It is null for float, string and boolean
  samples, and Postgres stores nulls in the row's null bitmap, so the cost is
  small; compression already segments by `topic_id`, and a column that is
  entirely null within a tag's chunks compresses well.
- `samples_dedup (topic_id, time, seq)` is value-independent, so idempotent
  insertion is unaffected.
- `UInt64` above 2^63−1 is the one residual gap in the generated Rust type:
  only one integer branch is possible, because declaring both a signed and an
  unsigned branch makes cargo-typify emit a merge struct of optional fields
  rather than an untagged enum. Such a value is exact on the wire, in Go, and
  in the historian's own decode, which reads the JSON number directly; it is
  stored exactly in `txt`. It reaches Rust consumers that go through the
  generated type as an approximate `f64`. The schema's `value` description
  records this, and tests in both languages pin it.
- The modelling engine cannot count such a value either: its `Value` has no
  unsigned variant, so `counter_delta` over a counter above 2^63−1 would match
  nothing. It does not read the approximate `f64`. A live message is read as the
  historian stores it and a replayed row is read back the same way, so the
  engine sees the exact digits as text, recognises that an integer attribute has
  been handed something that is not an `i64`, drops the reading and counts it on
  `unrepresentable_values_total`. The gap is therefore visible rather than
  silent. Model validation cannot reject such a rule ahead of time, because an
  attribute records only that it is an integer, not whether its tag is
  signed.
- Consumers must know that `num` is approximate for integral types. The
  control API (Plan 3) should expose the exact value rather than making every
  caller choose a column.

## Verified by

- `gateway/internal/contracts/schema_test.go`: `TestInt64ValueKeepsPrecision`,
  `TestUint64ValueKeepsPrecision`, `TestPlainUnmarshalLosesPrecision`,
  `TestDoubleValueStaysFloat`.
- `engine/crates/contracts/tests/schemas.rs`: `int64_value_keeps_precision`,
  `uint64_above_i64_max_is_exact_only_outside_the_generated_type`,
  `double_value_stays_real`.
- `e2e/stack_test.go`: `TestSamplesStoresLargeIntegerExactly`.
