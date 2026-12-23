# KPI reference models

The same two models as `testdata/models/`, with their KPIs, shift calendars and
`sealing_fallback_s` still on them. Together they configure all six KPI kinds.

**This is an alternative seed directory, not an additional one.** Nothing seeds
it by default. The test stack in `deploy/compose.test.yml` mounts
`../testdata/models` at `/models` and passes `--seed-dir /models`, so these
files are not loaded unless an operator points it here.

## Why they are kept, and kept over here

`CLAUDE.md` says what this platform is for — connectivity, contextualisation,
storage, and a UI over all three — and that the KPI engine is surplus to it.
The shipped fixtures therefore configure no KPIs, so that a fresh stack
demonstrates the product rather than a KPI product.

The engine's KPI code stays in place, because it is dormant when a model
configures none and so costs nothing, and because the time machinery
underneath it is correctness rather than opinion: event-time windows, so an
outage backfill lands in history where it belongs; corrections visible through
`seq` and the retain asymmetry rather than silent overwrites; explicit
staleness; exact large integers. These two files are how that code is exercised
when it is the thing under test.

## Running the stack on these instead

They claim the same roots and the same attribute paths as the shipped
fixtures — `demo/lab/assembly/line1` and `demo/plant/water/treatment1` — under
different revisions:

| file | revision |
| --- | --- |
| `rig.json` | `rig-kpi-2026-12-09` |
| `water-treatment.json` | `water-treatment-kpi-2026-12-09` |

That is deliberate. Two models publishing to one topic is a collision the
engine already refuses, loudly: `service::boot` logs `two models publish to one
topic and this one will not run`, naming the topic and the revision that
claimed it first, and counts the refusal in `models_rejected`. So seeding both
directories at once fails visibly instead of letting two writers share a
retained topic and a `seq` sequence.

To run the stack on these, change the one mount in
`deploy/compose.test.yml` — `../testdata/models:/models:ro` becomes
`../testdata/models-kpi:/models:ro` — and remove the shipped revisions'
rows first, since seeding only replaces the revision it writes:

```bash
docker compose -f deploy/compose.yml -f deploy/compose.test.yml exec timescale psql -U uns -d uns -c "DELETE FROM models WHERE revision IN ('rig-2026-12-02', 'water-treatment-2026-12-02'); DELETE FROM engine_checkpoints WHERE model IN ('rig-2026-12-02', 'water-treatment-2026-12-02')"
```

The attributes, rules, KPIs and shifts go with the `models` row, which they
reference `ON DELETE CASCADE`. `engine_checkpoints` does not: it is keyed on the
revision string with no foreign key, so it needs the second statement. The KPI
revisions are different strings and so start with no checkpoint of their own,
which is right — they replay nothing and begin at the watermark.

The Grafana dashboard no longer carries KPI panels, so the KPIs these models
compute are visible in the historian and on MQTT, not on a provisioned
dashboard.

## What each covers

- `rig.json` — `count` ×3, `ratio`, `rate`, `cycle_time`, `oee`; a ten-minute
  shift calendar in `Europe/London`, so a window closes within minutes of the
  stack coming up. `ideal_cycle_time_s` is 12 s, a placeholder for a number
  that has to be measured on the rig, which is why the engine refuses to
  default it.
- `water-treatment.json` — `time_in_state` ×3 and `rate`; the default single
  24-hour shift, in `America/Chicago`.

`engine/crates/modelling/tests/model.rs` loads both and asserts they stay
valid and stay different from each other, so a change to the KPI code or to
the model schema that would break them fails a unit test rather than waiting
for someone to seed them.
