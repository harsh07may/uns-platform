# Modelling Engine Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn raw OPC UA tags on `raw/#` into an ISA-95 UNS tree of states, events and KPIs, driven entirely by configuration.

**Architecture:** A new Rust crate in the existing `engine/` workspace, subscribing to the broker in parallel with the historian. State and windows live in memory on the hot path and are checkpointed to Postgres; recovery replays `samples` by event time. Windows close on a watermark over active sources, not wall clock. The engine never writes `samples` — the historian already stores UNS rows.

**Tech Stack:** Rust, tokio, rumqttc (MQTT 5), tokio-postgres, serde, chrono, chrono-tz, tracing.

**Spec:** `docs/superpowers/specs/2026-12-02-modelling-engine-design.md`

## Global Constraints

- Rust, in `engine/crates/modelling/`. `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` must pass.
- **No rig vocabulary in any source file.** Task 12 enforces this with a test.
- Contracts are generated from `schemas/`. Any schema change is followed by `make gen` in the same commit; CI fails on drift.
- Throughput target: **5,000 raw messages per second, input rate, measured with the historian stopped.** Fan-out is not counted.
- The engine writes only its own tables. It never inserts into `samples` or `topics`.
- Every published message validates against `schemas/uns-envelope.schema.json`.
- `_total` metric names are counters, not gauges; one snapshot per scrape.
- `quality` propagation: `bad` neither counts nor fires an edge; `stale` is excluded from a KPI's **number**; a KPI carries the worst quality **seen** among its window's inputs, used or not — the design's word is "seen", and the stricter "among inputs it used" reading makes a stale-quality KPI unreachable, since excluded inputs would never colour it.
- A KPI's `ts` is its window end. `…/state/` and `…/kpi/` are retained; `…/events/` is not.
- The engine's own tables are created with `CREATE TABLE IF NOT EXISTS` at boot. `init.sql` runs only on an empty volume and there is no migration runner, so the engine owns its schema.

## Review Focus

Five conditions the spec implies that no task's happy-path tests would reach. Each has a test in the task that owns the code.

1. **A source timestamp in the future.** `clock_skew_ms` exists in `health.schema.json` because PLC clock sync is a known risk. A future `ts` would advance the watermark past now and seal every open window at once, destroying a shift's KPIs. The watermark must never exceed wall clock. — Task 5.
2. **A counter that rolls over or resets.** A `counter_delta` rule on a PLC that restarts sees the counter drop to 0. Emitting a huge negative delta, or treating the drop as a rollover and emitting a huge positive one, both corrupt a shift count. — Task 4.
3. **A `bad` sample carrying `value: null`.** The raw contract pairs `bad` with a null value. A transform expecting a number must not panic and must not coerce null to zero. — Tasks 3 and 4.
4. **A raw topic that matches no attribute in any model.** Most of `raw/#` will be unmapped on a real plant. It must be counted and dropped cheaply, never logged per message — Plan 1 filled a disk that way. — Task 8.
5. **A shift boundary in a DST fall-back hour**, where one local time occurs twice. The window key must stay unique and monotonic. — Task 5.

---

### Task 1: Crate skeleton, and `seq` on the UNS envelope

**Files:**
- Create: `engine/crates/modelling/Cargo.toml`, `engine/crates/modelling/src/lib.rs`
- Modify: `engine/Cargo.toml` (workspace members), `schemas/uns-envelope.schema.json`, `engine/crates/historian/src/decode.rs`
- Test: `engine/crates/historian/tests/decode_uns_seq.rs`

**Interfaces:**
- Consumes: nothing.
- Produces: the `modelling` crate; `seq` on the UNS envelope. Note the
  generated Rust type is `Option<u64>`, not `Option<i64>`, because the schema
  sets `minimum: 0` — typify decides this and the generated files must not be
  hand-edited. Task 9 checkpoints it as `i64`, which is what `samples.seq` is.

- [ ] **Step 1: Write the failing test**

```rust
// engine/crates/historian/tests/decode_uns_seq.rs
#[test]
fn uns_envelope_seq_reaches_the_row() {
    // a UNS payload with "seq": 7 decodes to a Row whose seq is 7
}
#[test]
fn uns_envelope_without_seq_still_decodes_with_no_seq() {
    // seq absent -> Row.seq == NO_SEQ, so Plan 1 payloads keep working
}
```

- [ ] **Step 2: Run and verify it fails**

Run: `cargo test -p historian --test decode_uns_seq`
Expected: FAIL — `seq` is not a field of `UnsEnvelope`.

- [ ] **Step 3: Add `seq` to `schemas/uns-envelope.schema.json`**

An optional `integer`, `minimum: 0`, described as a per-topic publication counter: a redelivery repeats it, a recomputation increments it. In the same edit, correct the `model` property's description from "The model path that produced this value" to the model revision that produced it.

- [ ] **Step 4: Regenerate contracts**

Run: `make gen && git diff --stat`
Expected: `contracts.go`, `uns_envelope.rs` and the embedded schema copies change.

- [ ] **Step 5: Use it in `decode_uns` in `engine/crates/historian/src/decode.rs`**

Read `seq` from the document, falling back to `NO_SEQ` when absent.

- [ ] **Step 6: Create the `modelling` crate** and add it to the workspace members.

`lib.rs` declares **no modules yet** — each later task appends its own
`pub mod` line when it creates the file. A module declared before its file
exists breaks the build for every task until the last.

- [ ] **Step 7: Run and verify it passes**

Run: `cargo test -p historian --test decode_uns_seq && cargo clippy --all-targets -- -D warnings`
Expected: PASS, no warnings.

- [ ] **Step 8: Commit**

```bash
git add schemas engine gateway/internal/contracts
git commit -m "feat(contracts): a per-topic seq on the UNS envelope, so a recomputation is storable"
```

---

### Task 2: The model — schema, types, loading, and two fixtures

**Files:**
- Create: `engine/crates/modelling/src/model.rs`, `engine/crates/modelling/src/schema.rs`
- Create: `testdata/models/rig.json`, `testdata/models/water-treatment.json`
- Test: `engine/crates/modelling/tests/model.rs`

**Interfaces:**
- Produces:
  - `struct Model { revision: String, root: String, attributes: Vec<Attribute>, rules: Vec<Rule>, kpis: Vec<Kpi>, shifts: ShiftCalendar }`
  - `struct Attribute { id: AttrId, path: String, raw_topic: String, gateway: String, source: String, kind: AttrKind, transform: Transform, unit: Option<String> }`
  - `enum AttrKind { Boolean, Integer, Real, Text }`
  - `struct GatewayId(String)`, `struct SourceId(String)`, `struct AttrId(u32)`
  - `Attribute.gateway` and `Attribute.source` are plain `String`, with
    `Attribute::gateway_id()` and `Attribute::source_id()` returning the typed
    forms. Tasks 5 and 7 key on the typed ids and so must go through the
    accessors rather than wrapping the strings themselves.
  - `struct Rule { id: RuleId, attr: AttrId, kind: RuleKind, event: String }` and
    `enum RuleKind { RisingEdge, FallingEdge, Threshold { above: f64 }, CounterDelta { max_step: i64 } }`
  - `struct Kpi { id: KpiId, path: String, kind: KpiKind, inputs: Vec<KpiInput>, unit: Option<String>, ideal_cycle_time_s: Option<f64> }`
    and `enum KpiKind { Count, Ratio, Rate, TimeInState, CycleTime, Oee }`
  - `enum KpiInput { Event(String), Attr { attr: AttrId, equals: Option<Value> } }`
    — a KPI folds over emitted events, over an attribute's value, or both
  - `struct ShiftCalendar { tz: chrono_tz::Tz, starts: Vec<NaiveTime> }` —
    `starts` empty means the default single 24-hour shift from 00:00
  - These are the *configuration* shapes, defined here because Task 2 loads
    them. Tasks 4 and 6 implement evaluation over them; they do not redefine
    the types.
  - `async fn ensure_schema(client: &Client) -> Result<(), ModelError>`
  - `async fn load_models(client: &Client) -> Result<Vec<Model>, ModelError>`
  - `async fn seed_from_json(client: &Client, path: &Path) -> Result<String, ModelError>` returning the revision
  - `fn validate(model: &Model) -> Result<(), Vec<String>>`

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn validate_rejects_two_attributes_on_one_uns_path()
#[test] fn validate_rejects_a_rule_referencing_an_unknown_attribute()
#[test] fn validate_rejects_a_kpi_whose_oee_kind_has_no_ideal_cycle_time()
#[test] fn validate_accepts_both_shipped_fixtures()
#[tokio::test] #[ignore = "needs the compose database"] async fn ensure_schema_is_idempotent()
#[tokio::test] #[ignore = "needs the compose database"] async fn seeding_then_loading_round_trips_a_model()
```

- [ ] **Step 2: Run and verify they fail**

Run: `cargo test -p modelling --test model`
Expected: FAIL — module does not exist.

- [ ] **Step 3: Write the two fixtures**

`rig.json`: two magazines, a conveyor, a handling arm, two reject cylinders, three chutes, a rack, air pressure. Count-driven KPIs. Names are invented and documented as placeholders.

`water-treatment.json`: two tank levels, a transfer pump, a dosing valve, a pH reading. Different asset types, threshold rules, and a `time_in_state` KPI rather than a count — so it needs no code the rig does not.

- [ ] **Step 4: Implement the types, `ensure_schema`, `seed_from_json`, `load_models` and `validate`**

Tables: `models`, `model_attributes`, `model_rules`, `model_kpis`, `model_shifts`, all `CREATE TABLE IF NOT EXISTS`, keyed on `(model_revision, …)`. `validate` returns every problem found, not the first.

- [ ] **Step 5: Run and verify they pass**

Run: `cargo test -p modelling --test model && cargo test -p modelling --test model -- --ignored`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add engine/crates/modelling testdata/models
git commit -m "feat(modelling): model schema, loading, validation and two fixtures"
```

---

### Task 3: Transforms

**Files:**
- Create: `engine/crates/modelling/src/transform.rs`
- Test: in-file `#[cfg(test)]`

**Interfaces:**
- Consumes: from `crate::model` (Task 2) — `AttrKind`, `AttrId`, `SourceId`,
  **and `Transform` and `Value`**. Task 2 had to define those two, because
  `Attribute` holds a `Transform` and `KpiInput::Attr` an `Option<Value>`.
  `transform.rs` **imports** them with `use crate::model::{Transform, Value};`
  and must not define its own. A duplicate pair would compile cleanly here and
  break only at Task 11, when the two halves meet.
- Produces:
  - `enum Quality { Good, Stale, Bad }` — ordered so worst wins, which is what
    Task 6 folds with
  - `struct Sample { attr: AttrId, source: SourceId, value: Value, quality: Quality, ts: DateTime<Utc> }`
    — the one shape every later task consumes, whether it arrived live or from
    a replay
  - `fn apply(t: &Transform, v: &Value) -> Result<Value, TransformError>`

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn scale_applies_factor_then_offset()
#[test] fn enum_to_text_maps_a_known_code_and_errors_on_an_unknown_one()
#[test] fn bit_to_state_reads_the_named_bit()
#[test] fn a_null_value_passes_through_every_transform_unchanged()   // Review Focus 3
#[test] fn a_transform_on_the_wrong_kind_errors_rather_than_coercing()
```

- [ ] **Step 2: Run and verify they fail**

Run: `cargo test -p modelling transform`

- [ ] **Step 3: Implement `apply`**

`Value::Null` returns `Null` for every transform — a `bad` sample carries a null value by contract and must not become zero.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(modelling): the four transforms, with null passing through"
```

---

### Task 4: Event rules

**Files:**
- Create: `engine/crates/modelling/src/rule.rs`
- Test: in-file `#[cfg(test)]`

**Interfaces:**
- Consumes: `Sample`, `Value`, `Quality` (Task 3); `Rule`, `RuleKind`, `AttrId` (Task 2).
- Produces:
  - `struct RuleState { last: Option<Value> }` — serializable, so Task 9 can checkpoint it
  - `fn evaluate(rule: &Rule, state: &mut RuleState, sample: &Sample) -> Vec<Emission>`
  - `struct Emission { event: String, delta: i64, ts: DateTime<Utc>, quality: Quality }`

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn rising_edge_fires_on_false_to_true_only()
#[test] fn threshold_fires_on_crossing_not_on_every_sample_above_it()
#[test] fn counter_delta_emits_the_increment()
#[test] fn a_counter_reset_to_zero_emits_nothing_and_reseeds()        // Review Focus 2
#[test] fn a_counter_step_above_max_step_is_treated_as_a_reset()      // Review Focus 2
#[test] fn a_bad_sample_neither_fires_an_edge_nor_advances_a_counter() // Review Focus 3
#[test] fn rule_state_survives_a_serde_round_trip()
```

- [ ] **Step 2: Run and verify they fail**

- [ ] **Step 3: Implement `evaluate`**

A counter going backwards, or forwards by more than `max_step`, is a reset: emit nothing and reseed `last`. Guessing a rollover width from a value is how a shift count becomes fiction.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(modelling): the four event rules, with resets distinguished from counts"
```

---

### Task 5: Event-time windows and the watermark

**Files:**
- Create: `engine/crates/modelling/src/window.rs`
- Test: in-file `#[cfg(test)]`

**Interfaces:**
- Consumes: `ShiftCalendar` (Task 2), `Emission` (Task 4).
- Produces:
  - `struct WindowKey { shift: String, local_date: NaiveDate, seq_in_day: u8 }`
  - `fn window_for(cal: &ShiftCalendar, ts: DateTime<Utc>) -> WindowKey`
  - `struct Watermark { per_source: HashMap<SourceId, DateTime<Utc>>, draining: HashSet<GatewayId> }`
  - `fn advance(w: &mut Watermark, src: &SourceId, ts: DateTime<Utc>, now: DateTime<Utc>)`
  - `fn note_buffer_depth(w: &mut Watermark, gw: &GatewayId, depth: u64)`
  - `fn note_source_state(w: &mut Watermark, src: &SourceId, connected: bool)`
  - `fn sealable(w: &Watermark, key: &WindowKey, cal: &ShiftCalendar, now: DateTime<Utc>, idle_after: Duration, fallback: Duration) -> bool`

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_window_key_is_the_shift_and_its_local_date()
#[test] fn a_dst_fall_back_hour_yields_two_distinct_window_keys()      // Review Focus 5
#[test] fn the_watermark_never_exceeds_wall_clock()                    // Review Focus 1
#[test] fn a_disconnected_source_stops_holding_the_watermark_back()
#[test] fn an_idle_but_connected_source_stops_holding_it_after_the_timeout()
#[test] fn a_gateway_reporting_buffer_depth_blocks_sealing_of_its_windows()
#[test] fn a_quiet_model_seals_on_the_wall_clock_fallback_after_60s()
```

- [ ] **Step 2: Run and verify they fail**

- [ ] **Step 3: Implement the above**

`advance` clamps to `now`: a future source timestamp is recorded as `now` and counted on a `future_timestamps_total` counter. `sealable` is false while any contributing gateway reports a non-zero `buffer_depth`. The wall-clock fallback defaults to 60s and is per model. `window_for` resolves a DST-ambiguous local time to the earlier offset first and carries `seq_in_day` so the repeated hour is a separate window.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(modelling): event-time windows, and a watermark that survives clock skew and catch-up"
```

---

### Task 6: The six KPI kinds

**Files:**
- Create: `engine/crates/modelling/src/kpi.rs`
- Test: in-file `#[cfg(test)]`

**Interfaces:**
- Consumes: `WindowKey` and `window_span` (Task 5), `Emission` (Task 4),
  `Quality` and `Value` (Task 3), `Kpi`, `KpiKind`, `KpiInput`, `AttrId` and
  `ShiftCalendar` (Task 2).
- Produces (these differ from the first draft; implementation showed the draft
  could not be written):
  - `fn finish(acc, kpi, window, cal: &ShiftCalendar) -> Option<KpiValue>` —
    `finish` needs the calendar, because a KPI's `ts` is its window end and only
    `window_span` knows where that is.
  - `KpiValue` carries `ts`. **Task 8's `kpi_message` therefore no longer needs
    a separate `window_end` argument** — take it from the `KpiValue`.
  - `fn fold_attr(...)` beside `fold`. An `Emission` carries no attribute, but
    `KpiInput::Attr` exists and both `TimeInState` and OEE availability need it,
    so folding emissions alone cannot serve every kind.
  - `Quality` gains a serde derive, so `WindowAccum` can be checkpointed.
  - `struct WindowAccum` — serializable, checkpointed by Task 9
  - `fn fold(acc: &mut WindowAccum, kpi: &Kpi, e: &Emission)`
  - `fn finish(acc: &WindowAccum, kpi: &Kpi, window: &WindowKey) -> Option<KpiValue>`
  - `struct KpiValue { value: Value, unit: Option<String>, quality: Quality }`

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn count_counts_its_event()
#[test] fn ratio_of_two_counts_is_a_fraction_and_is_none_when_the_denominator_is_zero()
#[test] fn rate_is_per_hour_over_the_window_elapsed()
#[test] fn time_in_state_sums_the_time_an_attribute_held_a_value()
#[test] fn cycle_time_is_the_median_interval_between_its_event()
#[test] fn oee_multiplies_availability_performance_and_quality()
#[test] fn oee_requires_an_ideal_cycle_time_and_returns_none_without_one()
#[test] fn a_window_with_a_stale_input_carries_stale_quality()
#[test] fn a_finished_kpis_ts_is_its_window_end_not_the_triggering_event()
```

- [ ] **Step 2: Run and verify they fail**

- [ ] **Step 3: Implement `fold` and `finish`**

`finish` returns `None` rather than a misleading zero when a window has no basis — a divide by zero, or OEE with no ideal cycle time. Worst quality seen wins.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(modelling): six KPI kinds, each refusing to invent a number it cannot compute"
```

---

### Task 7: Staleness from health

**Files:**
- Create: `engine/crates/modelling/src/stale.rs`
- Test: in-file `#[cfg(test)]`

**Interfaces:**
- Consumes: `Attribute` (Task 2).
- Produces (these differ from the first draft; implementation showed the draft
  was wrong on both counts):
  - `StaleState::new(&[Attribute])` with private fields. `on_health` is not
    handed the attributes, so the state has to be built from them up front.
  - Disconnected sources are keyed **`(GatewayId, SourceId)`**, not by
    `SourceId` alone. A source id is unique only within its gateway, so a bare
    `SourceId` set lets one gateway's dead source mark another gateway's
    attributes stale. A test pins this.
  - `fn on_health(state: &mut StaleState, gw: &GatewayId, health: &Health) -> Vec<AttrId>`
    — the attributes whose quality changed, and only those
  - `fn quality(&Attribute) -> Quality`
  - `contracts` is a path dependency of `modelling` for `Health`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_gateway_going_offline_marks_every_attribute_it_sources()
#[test] fn one_disconnected_source_on_an_online_gateway_marks_only_that_sources_attributes()
#[test] fn recovery_marks_them_good_again()
#[test] fn an_unchanged_health_message_changes_nothing()
```

- [ ] **Step 2: Run and verify they fail**

- [ ] **Step 3: Implement `on_health`**

Read the per-source `connected` map from `health.schema.json`, not only the top-level `status`.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(modelling): per-source staleness from gateway health"
```

---

### Task 8: Publishing

**Files:**
- Create: `engine/crates/modelling/src/publish.rs`
- Test: in-file `#[cfg(test)]`

**Interfaces:**
- Consumes: everything above.
- Produces:
  - `struct Publisher { seq: HashMap<String, i64>, last_ts: HashMap<String, DateTime<Utc>> }`
  - `fn next_seq(p: &mut Publisher, topic: &str) -> i64` — must stay within
    `i64`, because `samples.seq` is a `BIGINT` and `decode_uns` reads the
    envelope's `seq` with `as_i64`. A value above `i64::MAX` is schema-valid
    but would silently fall back to the legacy sentinel and collide with it.
    Guard it here, at the only place a `seq` is allocated, rather than in the
    decoder.
  - `fn state_message(p: &mut Publisher, attr: &Attribute, v: &Value, q: Quality, ts: DateTime<Utc>, model: &str) -> Option<Message>`
  - `fn kpi_message(p: &mut Publisher, kpi: &Kpi, v: &KpiValue, window: &WindowKey, window_end: DateTime<Utc>, model: &str) -> Option<Message>`
  - `fn event_message(p: &mut Publisher, root: &str, e: &Emission, model: &str) -> Message`
  - `struct Message { topic: String, payload: Vec<u8>, retain: bool }`
  - `struct Unmapped { count: u64 }` with a rate-limited report

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_state_older_than_the_last_published_one_is_dropped()
#[test] fn a_recomputed_kpi_for_the_same_window_republishes_with_a_higher_seq()
#[test] fn a_kpi_for_an_older_window_never_replaces_a_newer_ones_retained_value()
#[test] fn an_event_is_never_dropped_for_being_old()
#[test] fn every_message_validates_against_the_uns_envelope_schema()
#[test] fn unmapped_topics_are_counted_and_reported_at_most_once_per_interval()  // Review Focus 4
#[test] fn next_seq_never_leaves_the_i64_range()
```

- [ ] **Step 2: Run and verify they fail**

- [ ] **Step 3: Implement the above**

Drop-if-older compares event time for state and window identity for KPIs. Events are never dropped — two at one event time are distinguished by `seq`. Unmapped topics are counted and reported at most every 5s with a swallowed count, as `gateway/internal/publish` does, because a line per message filled a disk in Plan 1.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(modelling): UNS publishing with per-topic seq and drop-if-older"
```

---

### Task 9: Checkpoint and restore

**Files:**
- Create: `engine/crates/modelling/src/checkpoint.rs`
- Test: `engine/crates/modelling/tests/checkpoint.rs`

**Interfaces:**
- Consumes: `RuleState` (Task 4), `WindowAccum` (Task 6), `Watermark` (Task 5), `Publisher` seq map (Task 8).
- Produces:
  - `struct Checkpoint { watermark: Watermark, windows: HashMap<WindowKey, WindowAccum>, rules: HashMap<RuleId, RuleState>, seq: HashMap<String, i64>, last_ts: HashMap<String, DateTime<Utc>>, last_window: HashMap<String, WindowKey>, saved_at: DateTime<Utc> }`
    — **`last_ts` and `last_window` were missing from the first draft and are
    load-bearing.** They are `Publisher`'s drop-if-older memory (Task 8, all
    fields public). Restoring `seq` alone leaves that memory empty, so after a
    restart a recomputed KPI for an *older* window would overwrite the retained
    message of a newer one — the design's stated anti-goal, "a KPI that is
    quietly wrong after a replay". Checkpoint all three together.
  - **Task 9 also adds `last_value: HashMap<String, Value>` to `Publisher`**,
    recorded on every successful state publish and checkpointed with the rest.
    Without it, staleness cannot republish at all: `stale::on_health` returns
    `AttrId`s, `state_message` needs a `Value`, and nothing in the engine stores
    the last published value. The design requires an attribute to be marked
    stale *and republished*, so the path has to exist. Keeping it on `Publisher`
    puts all publication memory in one place and one checkpoint.
  - `Publisher` should derive `Serialize`/`Deserialize` while Task 9 is there —
    one line, and its fields are already public and serde-capable.
    — all serde-serializable, which is why Tasks 4, 5 and 6 require it of their state types
  - `async fn save(client: &Client, model: &str, cp: &Checkpoint) -> Result<(), CheckpointError>`
  - `async fn restore(client: &Client, model: &str) -> Result<Option<Checkpoint>, CheckpointError>`

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test] #[ignore = "needs the compose database"] async fn a_checkpoint_round_trips()
#[tokio::test] #[ignore = "needs the compose database"] async fn restoring_with_no_checkpoint_returns_none()
#[tokio::test] #[ignore = "needs the compose database"] async fn saving_twice_keeps_only_the_latest_per_model()
#[tokio::test] #[ignore = "needs the compose database"] async fn the_seq_high_water_mark_survives_so_republishes_stay_monotonic()
```

- [ ] **Step 2: Run and verify they fail**

- [ ] **Step 3: Implement `save` and `restore`**

One row per model, replaced on save, holding the watermark, open windows, rule state and the per-topic `seq` high-water marks as JSON. The seq marks matter: without them a restart would reuse numbers and a republish would collide in `samples_dedup`.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(modelling): checkpoint and restore, seq high-water marks included"
```

---

### Task 10: Replay from `samples`

**Files:**
- Create: `engine/crates/modelling/src/replay.rs`
- Test: `engine/crates/modelling/tests/replay.rs`

**Interfaces:**
- Consumes: `Checkpoint` (Task 9).
- Produces:
  - `struct StoredRow { topic: String, time: DateTime<Utc>, num: Option<f64>, num_i64: Option<i64>, txt: Option<String>, quality: i16, seq: i64 }`
  - `async fn replay(client: &Client, from: DateTime<Utc>, topics: &[String], batch: usize, f: impl FnMut(StoredRow)) -> Result<DateTime<Utc>, ReplayError>`
  - `fn row_to_sample(row: &StoredRow, attr: &Attribute) -> Sample`

`replay` yields raw rows and knows nothing about models; `row_to_sample` is
where an `AttrKind` decides how a row is read. That keeps one place where a
stored row becomes a sample, which matters because `samples` records no
declared type and reading a boolean wrongly is silent.

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test] #[ignore = "needs the compose database"] async fn replay_returns_rows_after_the_watermark_in_event_time_order()
#[tokio::test] #[ignore = "needs the compose database"] async fn replay_reads_txt_for_an_integral_value_whose_num_i64_is_null()
#[tokio::test] #[ignore = "needs the compose database"] async fn replay_carries_quality_through()
#[tokio::test] #[ignore = "needs the compose database"] async fn replay_reads_a_boolean_attribute_from_num_being_nonzero()
// samples stores no declared type and writes a Boolean as num 1.0/0.0, so the
// attribute's AttrKind from the model is what decides how a row is read back.
// Getting this wrong is silent.
#[tokio::test] #[ignore = "needs the compose database"] async fn replay_is_chunked_and_does_not_hold_the_whole_range_in_memory()
```

- [ ] **Step 2: Run and verify they fail**

- [ ] **Step 3: Implement `replay`**

Chunk by time range. For an integral attribute take `num_i64`, falling back to parsing `txt` when it is null — that is the `UInt64` above `i64::MAX` case ADR 0001 exists to preserve. Never read `num` for an integral attribute.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(modelling): chunked event-time replay that keeps large integers exact"
```

---

### Task 11: The service

**Files:**
- Create: `engine/crates/modelling/src/broker.rs`, `src/metrics.rs`, `src/main.rs`
- Modify: `deploy/docker-compose.yml`, `deploy/modelling.Dockerfile`, `Makefile`, `deploy/certs/make-certs.sh`
- Test: `engine/crates/modelling/tests/service.rs`

**Interfaces:**
- Consumes: every module above.
- Produces: the `modelling` binary; `/metrics` and `/healthz` on `:9104`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn healthz_is_503_until_the_first_model_has_loaded()
#[test] fn healthz_is_503_while_a_checkpoint_cannot_be_saved()
#[test] fn metrics_name_counters_as_counters()
```

- [ ] **Step 2: Run and verify they fail**

- [ ] **Step 3: Implement the service**

The MQTT event loop does nothing but poll; processing runs on its own task with an unbounded channel between them. This is not a style choice: acknowledging from inside rumqttc's poll loop deadlocked the historian under a burst, and `engine/crates/historian/src/main.rs` documents why. Subscribe to `raw/#` and `_meta/+/health` and `_meta/+/metrics`. On start: restore the checkpoint, replay `samples` from its watermark with publishing suppressed and the lateness horizon off, then enable publishing and join the live stream. Issue a certificate for `modelling` and add the compose service with a `/healthz` healthcheck.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit**

```bash
git add engine deploy Makefile
git commit -m "feat(modelling): the service, with the poll loop doing nothing but poll"
```

---

### Task 12: The anti-goal test, drills and the load test

**Files:**
- Create: `e2e/modelling_test.go`, `engine/crates/modelling/tests/no_rig_vocabulary.rs`
- Modify: `e2e/helpers.go`, `.github/workflows/ci.yml`, `Makefile`

**Interfaces:**
- Consumes: the running stack.

- [ ] **Step 1: Write the failing tests**

```rust
// no_rig_vocabulary.rs
#[test] fn no_source_file_mentions_the_rig()
// walks engine/crates/modelling/src and gateway/, fails on magazine|conveyor|
// chute|sorter|aluminium|handling arm, and fails if it scanned fewer than 5
// files, so it cannot pass by looking in the wrong place
```

```go
// e2e/modelling_test.go
// All five share the Modelling prefix, because step 2 selects them with
// `make e2e RUN=Modelling` and a name outside that regex would silently not
// run — making the RED step a false pass.
func TestModellingRunsBothModelsOnOneBinary(t *testing.T)   // the anti-goal
func TestModellingLateDataLandsInItsOwnWindow(t *testing.T) // stop the broker, drain, assert the window
func TestModellingRestartResumesAShift(t *testing.T)
func TestModellingMarksStaleOnGatewayLoss(t *testing.T)
func TestModellingSustains5000PerSecond(t *testing.T)       // historian stopped
```

- [ ] **Step 2: Run and verify they fail**

Run: `make e2e RUN=Modelling`

- [ ] **Step 3: Implement the tests and seed both fixtures in `useScenario`'s cleanup contract**

`TestModellingRunsBothModelsOnOneBinary` seeds both models and asserts each produces its own correct tree. `TestModellingSustains5000PerSecond` stops the historian first, for ADR 0002's reason: a throughput gate sharing a host with another writer is not attributable.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Write the operator notes**

Add to `README.md`: the engine's environment contract and port, the two seeded
models and how to seed another, and the bound on history — `samples` compresses
after 7 days and is dropped after 90, so re-running a corrected model over past
data reaches 90 days and no further. The spec requires this be told to the
operator rather than left implied.

- [ ] **Step 6: Add the jobs to CI and commit**

```bash
git add e2e engine .github Makefile
git commit -m "test(modelling): the anti-goal test, three drills and the throughput gate"
```

---

## Follow-ups raised during execution

Recorded here so they reach the tasks that own them rather than living only in
the ledger.

- **Per-model sealing fallback (from Task 5's review).** The requirement is met
  at the function interface — `sealable` takes a `fallback` — but nothing in
  the model configuration can set it, because the schema uses
  `deny_unknown_fields`. Real per-model configuration needs a column on
  `models` and a field in the fixture schema. **Task 11** wires models to
  `sealable` and is the natural place to carry it. Until then every model gets
  the 60-second default.
- **Cap `ShiftCalendar.starts.len()` (from Task 5's review).**
  `WindowKey.seq_in_day` is a `u8`, so more than 256 shift starts on one date
  would collide window keys. Task 5 adds a local guard at the cast; the cap
  belongs in `model::validate`, alongside the other model checks.
- **`draining` has no staleness bound (from Task 5's review).** A gateway that
  reports a non-zero `buffer_depth` and then dies blocks every window seal
  forever, with no fallback — a silent no-KPI failure. **Task 11** owns the
  wiring and must decide how long a stale depth reading keeps blocking.
- **`sealable` has no gateway-to-source mapping (from Task 5's review).** It
  treats any draining gateway as blocking, which is correct only if the caller
  feeds `note_buffer_depth` for this model's gateways alone. **Task 11** must
  ensure that, or the mapping moves into `window.rs`.
- **`buffer_depth` publishes every 10 s (from Task 5's review).** Whether the
  last in-flight replay messages can arrive after the depth reads zero is
  unverified. If they can, an hour-old window seals on the fallback
  immediately. **Task 12's** late-data drill should settle it.

- **Carry attribute state across a window boundary (from Task 6).** `rate`
  divides by the whole window span, which is right only for a sealed window,
  and a window that begins mid-state undercounts `time_in_state` and OEE
  availability. Both need the last attribute state carried into the next
  window. **Task 9** checkpoints window state and is where that belongs.
- **OEE is not capped at 100% (from Task 6).** Because an `Emission`'s quality
  is the current sample's only, a counter resuming after a long `bad` outage
  lands the whole gap's increment in the resume window as `Good` — which can
  show OEE above 100%. Deliberately left uncapped: clamping would manufacture a
  plausible number from an implausible one, which is the same error as
  returning zero instead of `None`. The real fix is at the emission layer and
  is recorded against Task 4. Affects `count`, `rate`, `ratio` and `oee`;
  `cycle_time` mildly; `time_in_state` not at all.

- **KPI and event lineage is weaker than state's (from Task 8's review).** For
  those two, `source` is the message's own topic rather than a raw topic,
  because an `Emission` does not carry one. For a KPI aggregating many events
  there is no single raw topic, so its own topic is arguably the honest answer;
  for an **event** there is exactly one, and it is not being carried. The design
  says every published value has lineage. Settle it by deciding whether
  `Emission` should carry its raw topic — **Task 11** has the attribute at hand
  and is the cheapest place to decide.
- **`Unmapped` has no flush (from Task 8's review).** A pending count is lost if
  unmapped traffic stops mid-interval. **Task 11** owns shutdown and should
  report the remainder.
- **Task 11 must call `ensure_schema` at boot, before `restore` (from Task 9).**
  `restore` does not call it. If it is forgotten, a fresh deployment gets a
  "relation does not exist" error at boot instead of `None` meaning "no
  checkpoint yet, start clean" — so the first start of a new install fails for
  a reason that looks nothing like its cause. Pin it with a test.
- **Three forward items Task 9 judged to be service wiring, and I agree
  (from Task 9).** The router owns the windows map, so it is the right home for
  all three: routing samples by window, so `kpi::fold_attr` never receives a
  sample past the window end and pushes OEE availability above 1; carrying the
  last attribute state across a window boundary, so a window beginning
  mid-state does not undercount `time_in_state` and OEE availability (this also
  needs a `WindowAccum` seeding change); and not re-`finish`ing a sealed window
  on every publish, which would repeat the OEE-above-1 warning.
- **`replay` takes one `from`, but `Watermark` is a per-source map
  (from Task 10's review).** Task 11 must settle this explicitly. Passing the
  minimum re-feeds faster sources into restored rule and window state and
  double-counts them; passing the maximum loses slower sources. Neither is a
  Task 10 defect — the choice belongs to the caller and needs a test either way.
- **An unsigned counter above `i64::MAX` silently stops counting
  (from Task 10's review).** Replay returns `Value::Text` with the exact digits,
  since `Value` has no unsigned variant, and `counter_delta` only matches
  `(Int, Int)` — so no emission, silently. The live path is no better: it yields
  an approximate `f64`. Consistent with ADR 0001's recorded residual gap rather
  than new, but Task 11's model validation should reject or warn on a
  `counter_delta` over a possibly-unsigned tag, and the ADR's residual-gap note
  should say so.
- **The exclusive watermark loses a row in one corner (from Task 10's review).**
  A checkpoint falling between two topics that share a timestamp loses the later
  one, and rows arriving later with a timestamp older than the watermark are
  skipped. Inherent to an event-time watermark rather than fixable here; belongs
  in Task 11's hand-off notes so the behaviour is documented, not discovered.

## Carried out of this plan: events are not replayed

Found by Task 12's restart drill, confirmed in code and in a cold run, recorded
in full as `docs/decisions/0004-events-are-not-replayed.md`. It is **not fixed
in this plan** and it is not Task 12's to fix: the drill's job was to find it,
and it did.

**The defect.** An engine restart can silently lose `events/*` messages. Replay
folds an emission into the KPI accumulator but never publishes it, and unlike
state there is no stash-and-flush path, so the message is dropped. The live
redelivery that would have carried it is discarded as a duplicate and
acknowledged anyway. Every KPI stays exactly right, which is why no oracle-based
test could see it.

**What the fix needs.** The replay has to distinguish a restart gap from a
corrected re-run over history — a `to` bound on the replay, or a per-leg flag.
Only then can events inside a restart gap be stashed and flushed the way
`pending_state` already is, while a 90-day re-run stays silent as the design
intends. This changes the replay path's contract, so it wants its own design
decision, its own tasks and its own review round rather than a patch here.

**Where it belongs.** Against the replay path: Task 10 wrote `replay.rs`, Task 11
the service wiring. Write it as a short plan of its own before the engine feeds
anything that acts on events — a webhook, an alarm, or any counter kept outside
the engine. Until then the defect is live and documented.

**Being done in this plan instead** (in flight at the time of writing; if any
of it is missing from the tree, it was not completed and should be picked up
with the fix): the unit test that asserted the live redelivery
publishes nothing at all has been relaxed to assert what it actually means (no
second KPI contribution), so the tree no longer certifies the loss as intended
behaviour; the restart drill logs `duplicates_dropped_total` on its success path,
which is the signal that the loss happened; and the drill's watcher is created
early enough that a subscription race cannot be mistaken for this defect.

## Also carried out of this plan

### The cycle-time accumulator is unbounded

Found by the whole-branch review. `kpi.rs` pushes a `(DateTime<Utc>, i64)` onto
`WindowAccum.events` for every positive `CycleTime` delta, with no cap. That
vector is then cloned and sorted on every `median_cycle_s`, deep-cloned by
`Router::checkpoints`, and serialized into one JSONB row in
`engine_checkpoints` every 10 seconds.

A plant producing a part every two seconds on the default 24-hour shift reaches
about 43,000 entries per KPI per window, and a reopened window keeps growing
until the 26-hour horizon. The checkpoint row grows monotonically through the
shift, which makes `SAVE_TIMEOUT = 10s` progressively easier to breach — and a
save timeout flips `/healthz` to `CheckpointFailing`. So the failure mode is an
engine that reports itself unhealthy late in a long shift, for a reason an
operator would struggle to connect to cycle time.

**It must be fixed before any `cycle_time` KPI runs on a high-rate source.**
Below that, it is latent. The fix is a streaming median — a bounded reservoir,
a t-digest or a fixed-width histogram — or a documented cap on `events` that
taints the KPI's quality when it is hit. If the full list has to stay, bound
it, keep it out of the checkpoint, and sort in place rather than cloning.

Not fixed here because it changes what a median means, which is a decision
about the KPI's contract rather than a repair.

**Also worth doing with it:** the 5,000 msg/s gate cannot see this, because the
load model uses `count`, not `cycle_time`. Adding a `cycle_time` KPI to that
model, or a separate long-window soak, would make the growth something a test
can see rather than something a plant discovers.

### A seventh way a test here proved unable to fail

Recorded because the first six each got through a review at the time, and this
one got through three.

**A test can prove a property only in the configuration where the property is
easy, while being named as though it proved the property in general.**

`two_models_run_side_by_side_without_touching_each_other` gave its two models
disjoint roots, gateways and sources, then asserted they did not interfere.
Every assertion was real and a mutation breaking per-model routing would have
been caught. What it could not catch was the only interference that actually
happens in operation — two revisions of *one* model, sharing every topic, which
is the Critical the whole-branch review found. The test's name, not its body,
is what made the gap invisible: a reviewer scanning the suite reads the name and
crosses model isolation off the list.

The defence: name a test after the configuration it exercises, not the property
it suggests, and ask of every isolation test which *sharing* case it avoided.
The test has been renamed to
`two_models_with_disjoint_roots_and_sources_stay_disjoint` and the hard case
added beside it.
