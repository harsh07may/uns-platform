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

## What these fixtures do not configure

**Neither file configures a KPI**, and neither sets a shift calendar or a
sealing fallback. What the stack demonstrates when it comes up is therefore
connectivity, contextualisation and storage: tags collected from a device,
given paths in a tree, with lineage, units, quality and staleness on every
message, and kept queryable in the historian.

That is deliberate, and `CLAUDE.md` says why: the KPI engine is surplus to
what this platform is for, and a fixture that configures KPIs makes the
product look like a KPI product. A model with no `kpis` is a valid, useful
model — `schemas/examples/valid/model/minimal.json` is one — so the engine's
KPI code is dormant rather than removed, and costs nothing while it sits there.

The KPI-bearing versions of these two models are kept under
`testdata/models-kpi/`, for exercising that code when it is the thing under
test. See the README there; it is an **alternative** seed directory, not an
additional one.

## `rig.json`

The assembly rig: two magazines, a conveyor, a handling arm, two reject
cylinders, three chutes, a rack and an air supply.

**Every asset and tag name in this file is invented as a placeholder** until the
partner's real tag list arrives. Nothing in the engine depends on them;
renaming one is a configuration change and touches no source file.

It is count-driven: `counter_delta` transforms and `rising_edge` rules, so the
tree carries running totals and the events behind them.

## `water-treatment.json`

A two-tank treatment process: two tank levels, a transfer pump, a dosing valve
and a pH reading. Deliberately unlike the rig — different asset types, and
`threshold` rules rather than counters — so it needs no code the rig does not.

## Conventions both files follow

- `root` is the model's subtree, with no trailing slash.
- An attribute's `path` is its full retained topic, `<root>/…/state/<name>`; a
  KPI's, where a model has one, is `<root>/…/kpi/<name>`. The two namespaces are
  disjoint, so a state value and a KPI can never contend for one retained topic.
- `raw_topic` begins `raw/<gateway>/<source>/`, matching the `gateway` and
  `source` fields beside it — those are what gateway health marks stale.
- Rules reference attributes by `id`, never by raw topic, so a re-mapped tag
  changes one row.
- `shifts` and `sealing_fallback_s` are omitted, which takes the engine's
  defaults: the single 24-hour shift from 00:00 UTC, sealed 60 seconds after a
  window's end when no source is feeding it. Neither has any effect here,
  because nothing is computed per window.
- Unknown fields are rejected, so a misspelled key fails the seed rather than
  being silently ignored. There are therefore no comment keys in the files;
  this README is where the notes live.
