# Control API — design

**Status:** approved design, not yet planned into tasks.
**Date:** 2026-12-09.
**Supersedes nothing.** Referenced by `engine/crates/modelling/src/schema.rs`,
whose module docs already say "Plan 3's control API will later write these
same tables".

---

## 1. Intent, and the why

Everything the platform does is configuration: which tag becomes which address,
what turns a value change into an event, what to calculate over a shift. That
configuration currently gets in exactly two ways, both of them a developer's:

- a model, by `seed_from_json` reading a file from `testdata/models/` at engine
  boot;
- a gateway's tag list, by someone running `mosquitto_pub -r -t
  config/<gateway_id>/desired -f config.json` (see the `rig-config` service in
  `deploy/docker-compose.yml`).

So the product is, today, unconfigurable by the person it is for. The control
API is the write path that fixes that: the thing a UI, a CLI or a script talks
to in order to change what a line is. It is item **C** in the handoff's
sequence, and **F** (the mapping editor) is the UI that will sit on it.

The why behind the why: the modelling engine's central claim is that its
behaviour comes from configuration and not from code — two fixtures sharing no
vocabulary run on one binary, and `tests/no_rig_vocabulary.rs` enforces it.
That claim is worth very little while changing the configuration requires a
developer, a file and a container restart. This is what cashes it in.

## 2. Goals

1. A model can be created, read, replaced and validated over HTTP, with
   validation errors that name the problem rather than returning 400.
2. A model is **activated** as an explicit, separate step from being written, so
   a half-authored line never runs.
3. The gateway's desired configuration is written through the same API, and the
   call reports whether the gateway actually took it.
4. A model and the gateway configuration it depends on cannot disagree about a
   gateway or source id — the API makes the mismatch impossible rather than
   merely diagnosable.
5. Every write is attributable: who, when, and what the document was.
6. The API surface does not change when hot reload arrives (§6.2).

## 3. Non-goals

- **Not a read API for history.** Item **G**. Grafana reads TimescaleDB
  directly and the UNS tree on MQTT is the interface for live data. This API
  serves configuration, plus exactly enough state to answer "did it take".
- **Not a UI.** Item **F**.
- **Not OPC UA browsing.** Item **E**. The API accepts a tag list; discovering
  what tags exist is the gateway's job.
- **Not multi-tenancy, RBAC or an approval workflow.** One shared credential
  with write access, and an audit trail (§5.6). Roles can be added later
  without changing the resource model.
- **Not a migration runner.** The engine owns its own tables with
  `CREATE TABLE IF NOT EXISTS` plus `ALTER TABLE … ADD COLUMN IF NOT EXISTS`,
  because `deploy/timescale/init.sql` runs only on an empty volume. New columns
  follow that pattern.

## 4. Anti-goals

Things that would make this a failure even if every endpoint returned 200.

- **A model that is live but was never validated.** Validation is not advice.
  If the API can write a row the engine will refuse at boot, the API has made
  the configuration worse than a file did, because the file at least failed
  loudly in front of the person who wrote it.
- **A published number whose lineage is unclear.** Every value carries its
  model revision. If activation can change what a revision *means*, that
  guarantee is gone and every stored sample becomes unattributable.
- **A silent KPI discontinuity.** The rule the engine already holds is that a
  published number may be revised but never silently. A configuration change
  that resets a window's accumulator and republishes a smaller number without
  saying so breaks it just as surely as a race would.
- **Two writers on one topic.** `seq` is a per-topic publish ordinal. The
  moment two model revisions publish to one topic it stops meaning anything,
  the historian's `samples_dedup` drops one arbitrarily, and the retained state
  topic flaps. The engine refuses this at boot (`service.rs:108`); the API must
  refuse it at write time, which is the only place a person can still fix it.
- **An endpoint that reports success before the thing is true.** Writing
  `config/<gateway_id>/desired` is not the same as the gateway having applied
  it. Returning 200 for the former while calling it the latter is the failure
  mode every service in this family has had: it stopped doing its job and went
  on reporting itself fine.

## 5. Approaches considered

### 5.1 What "deploy a change" means

This was the real decision; the endpoints follow from it.

| | Approach | Trades off |
|---|---|---|
| **A** | Draft/active column, engine adopts on restart | Cheapest — no new runtime machinery, reuses the boot path exactly. But a restart per change, and per ADR 0004 a restart loses that window's events *without the KPI showing it*, so it makes a rare defect routine. |
| **B** | Draft/active plus hot reload, accumulators carried over | Deploying feels like deploying; no lost window. But "carried over" needs a definition of KPI identity, and re-keying `engine_checkpoints` off the revision string. |
| **C** | API reads and validates only; writing stays git + `seed_from_json` | One source of truth and an audit trail for free. But no UI can ever author a line, which is F's entire purpose. Defers the problem rather than solving it. |

**Chosen: B, staged.** Build A's data model and write path first, ship it with
activation documented as requiring a restart, then add reload as its own
increment. The API surface is identical either way, so nothing is thrown away,
and the hard part (accumulator carry-over) does not block the useful part (a
validated write path). Decided with the user, 2026-12-09.

### 5.2 Scope: models only, or models plus gateway configuration

**Chosen: both.** Decided with the user, 2026-12-09.

The deciding argument is goal 4. A model names a `gateway` and a `source`; the
gateway's own configuration names a `gateway_id` and `source_id`. Nothing today
checks that the two agree, and the one defect that reached a running stack in
Plan 2 was exactly this: a model naming `gw-lab-1` loaded, validated and ran,
and waited for readings for ever, because no gateway can be configured with a
hyphenated id. Both halves now constrain the id with a pattern held byte-equal
by a test — but a *matching* pattern only means both are well-formed, not that
they refer to the same gateway. One API that writes both can check the
reference itself.

## 6. The design

### 6.1 Where it lives

A new binary in the existing workspace, `engine/crates/control/`, depending on
`modelling` as a library for `Model`, `validate` and the `schema` module.

**Why not an endpoint on the modelling engine**, which already serves axum on
`/metrics` and `/healthz` (`modelling/src/main.rs:417`): the engine's event loop
is the thing whose throughput is gated at 5,000 msg/s, and a config write that
blocks on Postgres has no business sharing that task. More decisively, the
control API must keep answering while the engine is down — telling an operator
why the engine refused their model is most of its value, and an API that dies
with the thing it diagnoses cannot do it.

**Why not in the gateway** (Go, and already owns the MQTT config topic): a
gateway is per-site and there are many; configuration is central. The API
publishes to the gateway's topic as any other client would.

### 6.2 Model lifecycle

The `models` table gains, by `ALTER TABLE … ADD COLUMN IF NOT EXISTS`:

| Column | Meaning |
|---|---|
| `line` | `TEXT NOT NULL` — the stable identity of the production line, *not* of a version of it. Defaults to the model's `root` for rows that predate the column, which is exactly right: `root` is what two revisions of one line share. |
| `state` | `TEXT NOT NULL DEFAULT 'active'` — `draft`, `active` or `retired`. Existing rows become `active`, which preserves current behaviour. |
| `created_at`, `activated_at` | `TIMESTAMPTZ` |
| `created_by` | `TEXT` |

A partial unique index enforces the thing that matters:

```sql
CREATE UNIQUE INDEX IF NOT EXISTS models_one_active_per_line
    ON models (line) WHERE state = 'active';
```

That single index is what turns "removing the old row is the operator's job"
into a guarantee. One line has at most one active revision; the topic collision
the engine refuses at boot can no longer be *written*.

`schema::load_models` gains `WHERE state = 'active'`. This is the only change to
the engine's read path, and it is behaviour-preserving for every row that exists
today.

**Activation** is a transaction: retire the line's current active revision,
activate the named draft, write the audit row. Because the index is partial and
unique, two concurrent activations cannot both win — one gets a constraint
violation, which the API reports as a conflict rather than retrying.

**Staging.** In the first increment, activation ends there, and the response says
in so many words that the engine adopts the change on its next start. The second
increment adds reload (§8.1); the request and response shapes do not change,
only the sentence about when it takes effect.

### 6.3 Endpoints

Models:

| | |
|---|---|
| `GET /v1/lines` | Lines, each with its active revision and its drafts. |
| `GET /v1/models/{revision}` | The model, as `model.schema.json` describes it. |
| `POST /v1/models` | Write a draft. Body is a model document. Validated; a rejection lists every problem. |
| `POST /v1/models/{revision}/validate` | Validate without writing. For an editor checking as someone types. |
| `POST /v1/models/{revision}/activate` | Activate, retiring the line's current active revision. |
| `DELETE /v1/models/{revision}` | Only a draft. An active or retired revision is kept, because stored samples reference it. |

Gateways:

| | |
|---|---|
| `GET /v1/gateways` | Each gateway's desired revision, its last reported status, and how old that report is. |
| `PUT /v1/gateways/{gateway_id}/config` | Validate against `gateway-config.schema.json`, check it against the active models (§6.5), publish retained to `config/{gateway_id}/desired`, return the revision published. |
| `GET /v1/gateways/{gateway_id}/config` | Desired and reported side by side. |

Note the two unlike revision types, which the API must not conflate: a **model**
revision is a string (`"2026-12-09.1"`), a **gateway config** revision is an
integer. They are separate fields in separate resources and the API never
compares them.

### 6.4 Validation, in three layers

The API refuses in three places, and the design depends on keeping them
distinct:

1. **Shape** — `schemas/model.schema.json`, which this work's first half
   published. A document that fails here gets the JSON Pointer to the offending
   member. This is the layer an editor can run on every keystroke.
2. **Semantics** — `modelling::model::validate`. Ids unique, every path under
   the root, a `raw_topic` naming its own gateway and source, a KPI's inputs the
   right kinds in the right order. Returns every problem, not the first.
3. **Fleet** — new, and the API's own: the checks that need more than one
   document (§6.5).

The API must not reimplement layer 2. It calls `validate` — the same function
the engine calls at boot — so that "the API accepted it" and "the engine will
run it" cannot come apart. A reimplementation that drifted would produce exactly
the anti-goal in §4: a live model that was never really validated.

### 6.5 Fleet checks

What no single document can see:

- **Topic collision.** The incoming model's `published_paths` against those of
  every *other* active model. The partial unique index stops two active
  revisions of one line; this stops two different lines colliding, which the
  index cannot.
- **Gateway reference.** Every `(gateway, source)` an active model names must
  exist in that gateway's desired configuration, and every `raw_topic` must
  correspond to a tag in it. This is goal 4, and it runs in both directions:
  on a model write, against the stored gateway configs; on a gateway config
  write, against the active models.

  A model that fails this is still *writable* as a draft — authoring a line
  before its gateway is configured is normal — but activation refuses it, and
  the refusal says which tag is missing from which gateway. Equally, removing a
  tag an active model depends on is refused at the gateway-config write.
- **Shift calendar sanity across a line.** Out of scope for now; noted so the
  next person knows it was considered and not forgotten.

### 6.6 Did it take?

`PUT /v1/gateways/{id}/config` publishes and returns `202` with the revision
published — not `200`, and not "applied". The API subscribes to
`config/{gateway_id}/reported` (schema: `config-reported.schema.json`, fields
`revision`, `status` of `applied`/`rejected`/`failed`, `ts`, optional `error`)
and stores the latest report per gateway. `GET /v1/gateways/{id}/config` then
answers the question honestly: desired revision 7, reported revision 6, last
report 40 seconds ago — so it has not taken yet.

This is deliberately a poll rather than a long-held request. A gateway that is
offline, or whose buffer is draining, may take minutes; holding the request open
would turn a slow gateway into an API timeout and teach whoever is watching that
timeouts are normal.

### 6.7 Authentication

Nothing in the stack has HTTP auth today — `/metrics` and `/healthz` are open,
which is fine for what they are. A write path is not.

**My call, not the user's:** a single bearer token from the environment
(`CONTROL_API_TOKEN`), required on every write, optional on reads in
development and required in production. No user accounts, no sessions.

Reasoning: the alternative worth having is real identity, and real identity
belongs with the UI shell (item D) where someone is actually logging in. A
token now is honest about what it is, is one line to check, and does not have to
be unpicked later — the UI's session layer will sit in front of it. The audit
trail (§6.8) records the token's label, not a user, and the column is a `TEXT`
that a user id fits into unchanged.

What this does **not** do is protect the gateway config topic, which is secured
by MQTT client certificates and ACLs already. The API is one more MQTT client
with its own certificate.

### 6.8 Audit

One append-only table, written in the same transaction as the change it
describes:

```
control_audit(id, at, actor, action, subject, document, outcome)
```

`document` is the model or config as submitted, so the trail answers "what
exactly did we activate on the 14th" without depending on the row still
existing. This is cheap, and it is the only way to answer that question after a
revision has been retired.

### 6.9 Metrics and readiness

Follows the engine's `figures!` pattern in `metrics.rs` — counters for writes
accepted and refused by layer (shape, semantics, fleet), a gauge for drafts
outstanding, a gauge for gateways whose reported revision lags desired.

`/healthz` must not report ready merely because the process is up. It is ready
when it can reach Postgres and its MQTT connection is live; a control API that
cannot write is not serving its purpose, and the failure mode this codebase
keeps meeting is a service that goes on reporting itself fine.

## 7. What is left to the builder

Decided here, so the builder does not have to re-litigate:

- `engine/crates/control/` as a new workspace member; `modelling` as a library
  dependency; axum, as the rest of the engine uses.
- The `line` column defaults to `root` for pre-existing rows.
- `load_models` filters on `state = 'active'`.
- Validation calls `modelling::model::validate`; it is never reimplemented.
- `202` and a reported-vs-desired read, never a synchronous "applied".
- Bearer token, not sessions.

Open to the builder's judgement:

- Whether the fleet checks live in `control` or move into `modelling` beside
  `validate`. (Weak preference for `modelling`, so the engine could warn at boot
  about a gateway reference it cannot satisfy — but that is a second use, not a
  requirement.)
- Request/response envelope conventions, error body shape, pagination on
  `GET /v1/lines`.
- Whether the MQTT subscription for `reported` lives in the API process or a
  small task beside it.
- Test strategy, within the repo's standard: mutation testing is the acceptance
  criterion, and the suite must be able to fail. The fleet checks and the
  partial unique index are the two places where a test that cannot fail is
  easiest to write by accident.

## 8. What comes after

### 8.1 Hot reload (the second increment)

Activation notifies the engine; the engine swaps the model without a restart.
Two things must be solved and neither is cosmetic:

- **KPI identity.** An accumulator can be carried across a revision only if the
  KPI's meaning is unchanged. Keyed on `(path, kind, inputs)`, an unchanged KPI
  keeps its window; a changed one starts fresh **and publishes the correction
  unretained**, per the existing retain asymmetry, so the discontinuity is
  visible rather than silent.
- **`engine_checkpoints` is keyed `model text PRIMARY KEY`** on the revision
  string, so today a new revision finds no checkpoint at all. It must be keyed
  on the line, with the revision as a column, or every activation drops the
  in-flight window.

### 8.2 Recorded defects this touches

Neither belongs inside this work, and both are already in the handoff:

- **ADR 0004** — events are not replayed, so a restart loses that window's
  events and the KPI does not show it. Staging activation behind a restart makes
  this reachable by an ordinary operator action, which raises its priority.
  It should be fixed before, or alongside, the second increment.
- **The unbounded `WindowAccum.events` accumulator** — must be fixed before any
  `cycle_time` KPI runs on a high-rate source. An API that lets someone add a
  `cycle_time` KPI to a busy line makes that reachable too.

---

## Appendix: the two write paths today, for reference

| | Model | Gateway configuration |
|---|---|---|
| Store | Postgres, 5 tables keyed on `model_revision` | Retained MQTT message |
| Written by | `seed_from_json`, at engine boot, from a file | `mosquitto_pub -r -t config/<id>/desired` |
| Read by | `load_models`, at engine boot only | The gateway, on connect and on change |
| Revision | A string, unordered | An integer |
| Confirms? | No | Yes — `config/<id>/reported` |
| Validated? | `Model::from_json` + `validate` | `gateway-config.schema.json` at the gateway |
