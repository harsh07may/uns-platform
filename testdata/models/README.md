# Model fixtures

Two seeded models. Postgres is the source of truth for configuration; these
JSON files only seed it, through `modelling::schema::seed_from_json`.

The shape both files have to take is published as `schemas/model.schema.json`,
with worked examples under `schemas/examples/valid/model/` and one file per
rejected mistake under `schemas/examples/invalid/model/`. The schema governs
shape only; the rules that need the whole model in view — ids unique, every
path under the root, a `raw_topic` naming its own gateway and source, a KPI's
inputs in the right order — live in `modelling::model::validate`, and a file
this schema accepts may still be refused there with a reason.

They exist to prove the modelling engine's behaviour comes from configuration
and not from code: both run on one binary with only configuration differing. If
either one needs a code change the engine has grown a shape of its own, which
is the anti-goal the plan is built to catch.

## `rig.json`

The assembly rig: two magazines, a conveyor, a handling arm, two reject
cylinders, three chutes, a rack and an air supply.

**Every asset and tag name in this file is invented as a placeholder** until the
partner's real tag list arrives. Nothing in the engine depends on them;
renaming one is a configuration change and touches no source file. The same
goes for `ideal_cycle_time_s` on the `oee` KPI: 12 s is a placeholder for a
number that has to be measured on the rig, which is why the engine refuses to
default it.

It is count-driven — `counter_delta` and edge rules feeding `count`, `ratio`,
`rate`, `cycle_time` and `oee`.

## `water-treatment.json`

A two-tank treatment process: two tank levels, a transfer pump, a dosing valve
and a pH reading. Deliberately unlike the rig — different asset types,
`threshold` rules rather than counters, and `time_in_state` KPIs rather than
counts, so it needs no code the rig does not.

## Conventions both files follow

- `root` is the model's subtree, with no trailing slash.
- An attribute's `path` is its full retained topic, `<root>/…/state/<name>`; a
  KPI's is `<root>/…/kpi/<name>`. The two namespaces are disjoint, so a state
  value and a KPI can never contend for one retained topic.
- `raw_topic` begins `raw/<gateway>/<source>/`, matching the `gateway` and
  `source` fields beside it — those are what gateway health marks stale.
- Rules and KPIs reference attributes by `id`, never by raw topic, so a
  re-mapped tag changes one row.
- `sealing_fallback_s` is how long after a window's end the engine seals it when
  no source is feeding it, so a quiet shift still publishes its KPIs. Both files
  set the engine's default of 60 seconds explicitly. It is per model because a
  line sampled once a minute and one sampled ten times a second do not want one
  horizon; omit it to take the default.
- `shifts.starts` is empty in both, which is the default single 24-hour shift
  from 00:00 in the model's timezone. The two timezones differ on purpose.
- Unknown fields are rejected, so a misspelled key fails the seed rather than
  being silently ignored. There are therefore no comment keys in the files;
  this README is where the notes live.
