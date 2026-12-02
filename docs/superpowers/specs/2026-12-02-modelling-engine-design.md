# Modelling engine — design

**Status:** awaiting approval. Plan 2 of the UNS platform MVP.

## Intent, and why

Plan 1 moves PLC tags onto MQTT and into TimescaleDB. What it publishes is
`raw/<gateway>/<source>/<node-id>` — a tag name and a number. Nobody can
subscribe to that and learn anything about the line without already knowing the
PLC program.

The modelling engine is the part that makes the platform worth selling: it turns
raw tags into an ISA-95 tree of assets, states, events and KPIs, so a new
consumer subscribes to `demo/lab/assembly/line1/kpi/reject_rate` and gets a
number with a meaning, a unit and a quality, without touching the PLC.

It is also where the product's central claim is either true or false. If the
engine's behaviour comes from configuration, the next plant is a configuration
exercise. If any of it comes from code, the next plant is a rewrite, and the
design's own anti-goal has been hit.

## Goals

- Turn raw tags into the UNS tree: retained state, non-retained events,
  retained KPIs, matching `schemas/uns-envelope.schema.json`.
- Four transforms: scaling, units, enum-to-text, bit-to-state.
- Four event rules: rising edge, falling edge, threshold, counter delta.
- Process by **event time**, so data buffered during an outage lands in the
  window it belongs to and that window's KPIs are recomputed.
- Mark attributes `stale` when their gateway goes offline, `good` on recovery.
- Survive a restart without losing window state, and without resetting a
  shift's counts.
- Sustain 5,000 messages a second on one node.
- Run two unrelated asset models on one binary, with only configuration
  differing.

## Non-goals

- The control API, mapping editor and revision history — Plan 3 and Plan 4.
  The design puts the control API in this process for the MVP; it is still a
  separate plan, and this one is already large.
- Continuous aggregates for KPIs — Plan 5, where the soak can justify them.
- Grafana dashboards, the REST and webhook API.
- Writing to PLCs. Nothing here has a write path.

## Anti-goals

Failures even if everything passes:

- **Rig knowledge in code.** If the engine's source contains "magazine",
  "conveyor" or "chute", this has failed. Verified today: no shipped source
  file in the repository contains rig vocabulary, and this design keeps it that
  way by construction and by test.
- **A model that only works because it is the rig's shape.** Hence two
  fixtures, one deliberately unlike the rig, on one binary.
- **A KPI that is quietly wrong after a replay.** A number nobody can trust is
  worse than no number, because a dashboard makes it look authoritative.

## Constraints

Established facts, not preferences.

| Constraint | Consequence for this design |
| --- | --- |
| `samples` stores `num`, `num_i64`, `txt`, `quality`, `seq` — but **not** the declared OPC UA type. | A replay cannot recover the wire type. Checked: it does not need to. Each attribute's semantic type comes from the model, and every transform and rule needs a number, a string or a boolean-from-number, all of which survive. |
| A Boolean is stored as `num = 1.0/0.0`, indistinguishable from a `Float` of 1.0. | Edge rules read `num != 0`. Correct for a boolean tag, and the model is what declares an attribute to be one. |
| A `UInt64` above `i64::MAX` lives only as exact digits in `txt`, with an approximate `num`. | The replay path must read `txt` for integral attributes whose `num_i64` is null, or lose precision that ADR 0001 exists to preserve. |
| `samples` compresses after 7 days and is dropped after 90. | "Re-run a corrected model over past data" is bounded at 90 days, and a replay older than 7 reads compressed chunks. State this to the operator; do not pretend history is unbounded. |
| The historian is a single writer today, and chunk creation deadlocks against the `topics` insert. | Fixed in `df8c213`: the flush retries on 40P01. The engine must write UNS rows through that same `store::flush`, not its own insert path, or it reintroduces the bug. |
| Raw messages carry a per-source `seq`; UNS envelopes do not. | UNS dedup cannot use `seq`. The engine must make its publishing idempotent by event time instead — see "drop if older". |
| The broker holds a bounded queue; the gateway buffers 2 GiB. | Recovery cannot rely on the broker still holding what the engine missed. This is the reason for approach B. |
| 5,000 msg/s on one node, from the design's targets. | Postgres cannot be in the hot path. State lives in memory; durability is a checkpoint. |

## Approaches

Three were considered. The hot path is identical in all three; what differs is
how state is held and recovered.

| | What it is | Trades |
| --- | --- | --- |
| **A** | In-memory state, checkpointed to Postgres, replay from the broker's persistent session | Simplest. Recovery bounded by what the broker still holds — adequate for a crash, useless for re-running a corrected model |
| **B — chosen** | In-memory state, checkpointed to Postgres, replay from `samples` by event time | Recovery is authoritative and bounded only by retention. Costs a read dependency on the historian's table |
| **C** | Thin engine; KPIs from TimescaleDB continuous aggregates | Much less engine state to get wrong. But "recomputed on change" retained KPIs and late-data recomputation get awkward, and shift-window OEE is unpleasant in SQL |

**B was chosen by the project owner.** The reasoning: the design already
requires that raw history can re-run a corrected model over past data, so a
`samples` replay path has to exist regardless. Building restart recovery on the
same path costs nothing extra and makes replay the normal case rather than a
special one — which means it is exercised by every restart, not only by the
rare operation nobody tests.

Rejected without being offered: an off-the-shelf stream processor (Flink,
Materialize, RisingWave). The project's approach decision was "build our own
core, open source for the rest" precisely to avoid inheriting someone else's
roadmap, and this is the core.

## The design

### Where it sits

A new crate, `engine/crates/modelling/`, in the existing Rust workspace. It
subscribes to the broker **in parallel with the historian**, not downstream of
it: the historian's job is durability and the engine's is meaning, and coupling
them would make a slow database stall the UNS tree.

```
raw/…  ──┬──► historian ──► samples
         └──► modelling engine ──► UNS tree ──► historian ──► samples
                     ▲                                │
                     └──── replay on restart ─────────┘
_meta/+/health ──────► modelling engine   (stale marking)
```

### Configuration

Postgres is the source of truth, as the design states. Plan 2 creates the
tables and seeds them from JSON fixtures; Plan 3's control API later writes the
same tables. No hand-edited files in the running system.

The model declares, per attribute: its UNS topic path, the raw topic it comes
from, its semantic type, its transform, and its unit. Event rules and KPIs
reference attributes, never raw topics — so a re-mapped tag changes one row.

### Event time

Every raw envelope carries `ts`, the source timestamp. The engine windows on
`ts`, never on arrival. A message whose `ts` falls in a closed window reopens
that window, recomputes its KPIs, and republishes them.

This is the hard part of the plan and the reason it is not a small change. A
window cannot be closed on wall-clock time alone, because a gateway replaying
an hour of buffer will deliver an hour of old timestamps at 12,000 a second.
Windows close on a watermark derived from the slowest active source, with a
bounded lateness horizon after which a window is sealed and a late message is
counted and dropped rather than silently changing a published number.

### Publishing

- `…/state/<attr>` retained; `…/events/<event>` not retained;
  `…/kpi/<kpi>` retained.
- **Drop if older.** Before publishing state, compare against the last
  published event time for that topic. A replay must never overwrite a newer
  value with an older one. The design requires this, and without `seq` on UNS
  envelopes it is the only mechanism available.
- `source` carries the raw topic, `model` the model revision, so every
  published value has lineage.

### State and recovery

In-memory window and rule state, checkpointed to Postgres with a watermark
every few seconds. On start: load the checkpoint, then replay `samples` from
the watermark forward, then join the live subscription. Rule state (last
boolean, last counter) is checkpointed with the windows, because a rising-edge
rule that loses its last value either misses an edge or invents one.

### Stale marking

Subscribe to `_meta/+/health`. A gateway going `offline`, by its own message or
its last will, marks every attribute sourced from it `stale` and republishes
them. Recovery marks them `good`. Quality is carried on the envelope, not
signalled by absence, so a subscriber sees staleness rather than silence.

### Proving it is not rig-specific

Two fixtures, both seeded, both tested on one binary:

1. **The rig** — magazines, conveyor, handling arm, reject cylinders, three
   chutes, rack, air pressure. Invented names until the partner's tag list
   arrives; renaming is a configuration change.
2. **A two-tank water treatment process** — tank levels, a transfer pump, a
   dosing valve, a pH reading. Deliberately unlike the rig: different asset
   types, different rules, a threshold-driven KPI rather than a count-driven
   one.

The test asserts both produce correct UNS trees from the same binary with only
configuration differing. If the second fixture needs a code change, the test
fails and the anti-goal has been caught.

## What is left to the builder

- Table layout for models, attributes, rules and KPIs.
- Checkpoint interval and where the watermark is stored.
- The lateness horizon's default, and whether it is per model or global.
- Internal module boundaries within the crate.
- The water-treatment fixture's exact tags and rules.
- Whether rule state lives beside window state or in its own table.
- How the replay reads `samples` — one query or chunked — and its batch size.
