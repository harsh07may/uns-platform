# Modelling engine — design

**Status:** awaiting approval. Plan 2 of the UNS platform MVP. Approaches and the three owner decisions below are settled; the rest is mine to be checked.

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
- Six KPI kinds: `count`, `ratio`, `rate`, `time_in_state`, `cycle_time`, `oee`.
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
| The historian subscribes to `#` (`broker::SUBSCRIBE_FILTER`), so it **already stores UNS rows** as `kind = "uns"`. | The engine needs no `samples` write path at all. It writes only its own checkpoint tables and reads `samples` for replay. This makes the crate materially smaller and keeps the historian the single writer. |
| UNS envelopes had no `seq`, so `decode_uns` wrote `seq = -1` and `samples_dedup` made a UNS row unique per topic and event time — which silently discarded every recomputation. | Resolved by decision 2 below: the UNS envelope gains a `seq`. `samples` is unchanged. |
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

## Calls made after the builder check

A fresh engineer read this document cold and reported what they would have to
guess at. Three of those are the owner's and are in the next section. These are
mine, settled here so nobody has to guess twice.

**Recovery does not depend on the historian.** The engine keeps its own
persistent MQTT session with manual acknowledgement, exactly as the historian
does, so the live stream is its primary source and nothing is skipped while the
historian is behind or down. The `samples` replay exists for two narrower jobs:
re-running a corrected model over past data, and covering a gap longer than the
broker's retention. The stated reason for subscribing in parallel was that a
slow database must not stall the UNS tree; making `samples` the primary
recovery path would have reintroduced that coupling through the back door.

**Replay rebuilds, it does not re-announce.** During a replay the engine
rebuilds window and rule state and recomputes KPIs, but publishes nothing to
MQTT until it has caught up. Events are not retained, so re-emitting them would
fire every consumer's webhook again for things that happened days ago; a 90-day
corrected re-run would publish 90 days of traffic. The lateness horizon is
suspended during a replay, because replayed data is late by definition and a
horizon that applied would drop all of it.

**The watermark advances on liveness, not only on data.** Raw publishing is
change-of-value, so a boolean that has not changed for an hour is
indistinguishable from a dead source, and a min-over-sources watermark would
never advance. Three inputs instead: a source's `_meta/<gw>/health`
`connected` flag, which is a hard signal; a per-source idle timeout derived
from its configured sampling interval; and a bounded wall-clock fallback so a
quiet line still closes its windows. A source that is idle but connected does
not hold the watermark back.

**Quality propagates conservatively.** A `bad` sample neither advances a
counter nor fires an edge — its value is null by contract, so there is nothing
to compare. A `stale` value is excluded from KPI windows. A KPI carries the
worst quality seen among its inputs for that window, so a number computed
across an outage says so on its own envelope rather than looking clean. This is
invisible in the output if chosen wrongly, which is why it is written down
rather than left to the builder.

**A KPI's `ts` is its window end**, and a retained `…/kpi/<kpi>` topic holds
the most recently *closed* window. Drop-if-older compares window identity, not
publish time, so a reopened window's recomputed value does replace the retained
message for that window while a late message for an older window never
overwrites a newer one.

**Staleness is per source, not per gateway.** `health.schema.json` carries a
per-source `connected` map, and the project design says "when their gateway's
last-will fires **or a source disconnects**". So an attribute's configuration
records a gateway *and* a source id, and a gateway that is online with one dead
OPC UA source marks only that source's attributes stale.

**One process, several models.** Configuration is keyed per model, the
watermark is scoped per model, and the anti-goal test runs both fixtures
together. "One binary" was the weaker claim; this is the stronger one.

**`model` carries a revision, not a path.** Lineage for a corrected re-run is
the whole point of the field. `uns-envelope.schema.json` currently describes it
as "the model path that produced this value", which is a wire contract behind a
CI gate, so the description is corrected as part of this plan's first task.

**The throughput target is 5,000 raw messages a second in, measured with the
historian stopped.** Fan-out is not counted, because one raw tag may feed
several attributes and rules and the number would stop meaning anything
comparable. Measured with the historian stopped for the reason ADR 0002
records: a gate that shares a host with another writer is not attributable, and
`make test-integration` already stops the historian for exactly this.

## Decisions made by the owner

The builder check raised three questions I would not decide alone. All three
are answered.

### 1. A KPI is one of six parameterised kinds

Not an expression language. `count`, `ratio`, `rate`, `time_in_state`,
`cycle_time`, `oee` — each parameterised over attributes and events, each
windowed on event time.

A general expression evaluator with event-time semantics would have been most
of this plan on its own, and the MVP needs six KPIs rather than arbitrary ones.
The anti-goal test still bites, because fixture 2's threshold-driven KPI is
`time_in_state` over a thresholded attribute: a kind that already exists,
parameterised differently. If a fixture ever needs a seventh kind, that is the
signal to revisit this, and the test is what produces the signal.

**OEE is in**, with **ideal cycle time as a required configuration parameter
with no default**. The project design still lists it as an open question to be
measured on the rig; making it required rather than defaulted means the
known-answer tests state their own value and the rig supplies its own later,
instead of a plan asserting a number nobody has measured.

### 2. Corrections are visible in history, via a `seq` on the UNS envelope

The UNS envelope gains `seq`: a per-topic publication counter written by the
engine. `decode_uns` uses it instead of `-1`.

A genuine QoS-1 redelivery carries the same `seq` and still collides with
`samples_dedup`, so the no-duplicates guarantee is unchanged and its drills
still hold. A recomputation carries a new `seq` and is stored, so a reopened
window's KPI, a stale-marking republish, a corrected re-run and two events at
one event time all land in history.

**`samples` is not touched and no migration is needed** — `seq` is already a
column, `samples_dedup` already carries it, and `init.sql` runs only on an
empty volume with no migration runner to do better. The alternatives the
builder check listed (publish-time semantics for derived rows, a revision
column) all required changing Plan 1's shipped schema. This changes one schema
file and one decode function.

The envelope's `seq` is a separate thing from drop-if-older, which stays:
`seq` decides what gets *stored*, and event time decides what gets *published*
to a retained topic.

### 3. A shift is a per-model calendar

A list of start times plus an IANA timezone, per model. Windows are keyed by
`(shift_id, local date)`, so the timezone database handles DST rather than
arithmetic in the engine.

**The default is a single 24-hour shift starting 00:00**, so both fixtures and
the demo work with nobody authoring a calendar, and the shift machinery is
exercised rather than bypassed.

> Since: the rig fixture now authors 144 ten-minute shifts, because a KPI is
> published when its window closes and a 24-hour window gives the Grafana
> dashboard one point a day. The engine default is unchanged and
> `water-treatment.json` still uses it, so the two fixtures now cover the
> default window and an authored calendar between them.

### 4. A published number may be revised, but never silently

When an hour of buffered data arrives late, it is folded into the windows it
belongs to and those windows' KPIs are republished. So a reject rate shown for
2pm can change at 4pm.

The goals require this ("that window's KPIs are recomputed") and the anti-goal
warns against it ("a KPI that is quietly wrong after a replay"). What resolves
the tension is *silently*: the envelope's `seq` increments on every republish,
so a consumer can see that a value was revised rather than wondering why it
moved. A frozen past would have been defensible too, but it would make an
outage look like a gap in production rather than production that arrived late.

### 4b. Closing a window and sealing it are different events

Correction, found when Task 11 tried to implement decisions 4 and 5 together:
this document contradicted itself, and the contradiction was mine. Decision 4
says late data is folded into its window and the KPIs republished. The
watermark section says a sealed window counts and drops a late message. Both
cannot hold.

They reconcile by separating two events this document ran together:

- **Close** happens at the 60-second quiet fallback, or when the watermark
  passes the window end. The window is computed and published. That is all
  decision 5's fallback is for.
- **Seal** happens at a **lateness horizon**, a separate and much longer
  duration that must exceed the longest outage worth recovering from. Until
  then the accumulator is retained and late data **reopens** the window:
  refold, recompute, republish with a higher `seq` so the revision is visible.
- Only at the horizon is the accumulator discarded and later data
  counted-and-dropped. Bounding memory is the horizon's only job.

The default horizon is 26 hours — a shift plus margin, and comfortably above
the one-hour outage drill the platform already runs. Without this separation,
an hour-long gateway outage would close its windows on the 60-second fallback
and then drop the whole replayed hour, which fails decision 4 outright on the
most common outage there is.

### 5. A quiet line closes its windows after 60 seconds

Configurable per model. This is the wall-clock fallback for when there is no
data to advance a watermark, and therefore the floor on how stale a displayed
KPI can be.

### The correction this came out of

The first draft of this design said the lateness horizon is "suspended during
a replay", meaning the engine's own restart reading `samples`. That misses the
case that matters: when the *gateway* buffers for an hour and then drains, the
engine receives that as ordinary live MQTT traffic carrying hour-old
timestamps, not as a replay. The horizon would have applied and that hour would
have been counted and dropped — failing the goal outright, on the exact path the
one-hour drill exercises with 3.6 million messages.

Two mechanisms fix it, and both are in:

- The watermark is genuinely min-over-**active** sources, so a draining source
  holds its own windows open by construction rather than by special case.
- `buffer_depth` on `_meta/<gw>/metrics`, which Plan 1 already publishes every
  ten seconds, is consumed as an explicit signal: a non-zero depth means that
  gateway is draining a backlog, so windows depending on it are not sealed.

That leaves the sealing horizon a much smaller job — bounding memory, and
deciding what happens to a message arriving after its window has genuinely
sealed, which is counted and dropped.

## What is left to the builder

- Table layout for models, attributes, rules, KPIs and the shift calendar.
- The exact `seq` allocation scheme per topic, and where its high-water mark is
  checkpointed.
- Checkpoint interval and where the watermark is stored.
- The lateness horizon's default, and whether it is per model or global.
- Internal module boundaries within the crate.
- The water-treatment fixture's exact tags and rules.
- Whether rule state lives beside window state or in its own table.
- How the replay reads `samples` — one query or chunked — and its batch size.
