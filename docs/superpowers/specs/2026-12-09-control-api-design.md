# Control API — design

**Status:** design, revised 2026-12-09 to the smaller shape after the product
intent was stated plainly (§5.1). Not yet planned into tasks.
Referenced by `engine/crates/modelling/src/schema.rs`, whose module docs
already say "Plan 3's control API will later write these same tables".

---

## 1. Intent, and the why

The platform is **connectivity, contextualisation, and that landing in a
historian**. A gateway reads PLC tags; the modelling engine turns them into an
addressed, typed, unit-bearing tree; the historian stores it. Everything else
is optional on top.

Configuration is what makes all three of those work, and it currently gets in
only two ways, both of them a developer's:

- a model, by `seed_from_json` reading a file at engine boot;
- a gateway's tag list, by someone running `mosquitto_pub -r -t
  config/<gateway_id>/desired -f config.json` (the `rig-config` service in
  `deploy/docker-compose.yml`).

So the product is, today, unconfigurable by the person it is for. **The control
API is the write path for contextualisation**: the thing a UI, a CLI or a script
talks to in order to say "this tag is the conveyor's speed, in mm/s, at this
address". It is item **C**, and item **F** (the mapping editor) is the UI that
sits on it.

The why behind the why: the engine's central claim is that its behaviour comes
from configuration and not from code — two fixtures sharing no vocabulary run on
one binary, and `tests/no_rig_vocabulary.rs` enforces it. That claim is worth
very little while changing the configuration takes a developer, a file and a
container restart. This cashes it in.

## 2. Goals

1. A model can be created, read, validated and activated over HTTP, with errors
   that name the problem.
2. Activation is an explicit step, separate from writing, so a half-authored
   line never runs.
3. The gateway's desired configuration is written through the same API, and the
   call reports whether the gateway actually took it.
4. An attribute that can never receive data is **reported as such at
   activation** — the wrong gateway id, a tag the gateway isn't collecting, a
   root the broker won't let the engine publish.
5. Every write is attributable: who, when, and the document as submitted.
6. The API surface does not change if KPI continuity later comes into scope
   (§8.1).

## 3. Non-goals

- **Not the KPI authoring surface.** A model document carries `rules`, `kpis`
  and `shifts`, and the API writes them like any other member — but they are not
  what this is for, and §6.6 is the only place they get special treatment.
  A model with none of them is valid and useful
  (`schemas/examples/valid/model/minimal.json`).
- **Not a read API for history.** Item **G**. Grafana reads TimescaleDB
  directly; the UNS tree on MQTT is the interface for live data. This serves
  configuration, plus exactly enough state to answer "did it take".
- **Not a UI** (item F). **Not OPC UA browsing** (item E) — the API accepts a
  tag list; discovering what tags exist is the gateway's job.
- **Not standards-based model export.** AAS, OPC Companion Specs and CESMII are
  how MaestroHub is sold and we have none of them. That is a real gap and it is
  a roadmap item, not this one.
- **Not multi-tenancy, RBAC or approvals.** One shared credential plus an audit
  trail (§6.8). Roles can be added later without changing the resource model.
- **Not a migration runner.** The engine owns its tables with
  `CREATE TABLE IF NOT EXISTS` plus `ALTER TABLE … ADD COLUMN IF NOT EXISTS`,
  because `deploy/timescale/init.sql` runs only on an empty volume. New columns
  follow that pattern.

## 4. Anti-goals

Things that would make this a failure even if every endpoint returned 200.

- **A model that is live but was never validated.** If the API can write a row
  the engine will refuse at boot, it has made configuration worse than a file
  did — a file at least failed in front of the person who wrote it.
- **An attribute that silently receives nothing.** The whole point of this layer
  is that someone configures a tag and data appears at an address. Three
  separate ways exist today for that to fail with everything reporting success
  (§6.5), and this is the API's single most valuable job.
- **An endpoint that reports success before the thing is true.** Publishing
  `config/<id>/desired` is not the gateway having applied it. The failure mode
  every service in this family has had is that it stopped doing its job and went
  on reporting itself fine.
- **Two writers on one topic.** `seq` is a per-topic publish ordinal. Two model
  revisions on one topic make it meaningless, `samples_dedup` drops one
  arbitrarily, and the retained topic flaps. The engine refuses this at boot
  (`service.rs:108`); the API must refuse it at write time, the only point where
  a person can still fix it.
- **A published number that moves without saying so.** Only reachable through
  this API for a model carrying KPIs, which is why §6.6 exists.

## 5. Approaches considered

### 5.1 Scope — and why this document shrank

The first draft of this design was built on the assumption that the KPI engine
was central. That produced a much larger first increment: a `line` identity
distinct from `root`, hot reload, carrying window accumulators across a
revision, and re-keying `engine_checkpoints` off the revision string.

The product intent was then stated plainly: **connectivity, contextualisation,
historian** — the shape MaestroHub and Litmus sell. Most of that complexity
existed to protect KPI continuity across a model change, and for a
contextualisation change it is not needed at all: remapping a tag, fixing a unit
or renaming an address has **no accumulator to carry**, because the next reading
simply publishes to the new address.

So the scope here is deliberately smaller, and the parts that were dropped are
recorded in §8.1 rather than deleted, because they become necessary again the
moment KPIs matter commercially.

| | Approach | Trades off |
|---|---|---|
| **A** | Draft/active lifecycle, engine adopts on restart | Chosen. No new runtime machinery; reuses the boot path. A restart per change, which for a contextualisation change costs a gap in data, not a corrupted number. |
| **B** | A, plus hot reload and accumulator carry-over | Deploying feels like deploying. But it is most of the work, and it buys continuity for a layer that is not the product. Deferred to §8.1. |
| **C** | API reads and validates only; writing stays git + `seed_from_json` | One source of truth free. But no UI can author a line, which is F's entire purpose. |

**Chosen: A.** The API surface is the same as B's, so B remains reachable
without a rewrite.

### 5.2 Scope — models only, or models plus gateway configuration

**Chosen: both.** Decided with the user, 2026-12-09.

Goal 4 is the deciding argument. A model names a `gateway` and a `source`; the
gateway's own configuration names a `gateway_id` and `source_id`. Nothing today
checks the two refer to the same gateway, and the one defect that reached a
running stack in Plan 2 was exactly this: a model naming `gw-lab-1` loaded,
validated and ran, and waited for readings for ever. Both halves now constrain
the id with a pattern a test holds byte-equal — but matching patterns only mean
both are well-formed, not that they match each other.

## 6. The design

### 6.1 Where it lives

A new binary in the existing workspace, `engine/crates/control/`, depending on
`modelling` as a library for `Model`, `validate` and the `schema` module.

**Why not an endpoint on the modelling engine**, which already serves axum on
`/metrics` and `/healthz` (`modelling/src/main.rs:417`): the engine's event loop
is gated at 5,000 msg/s and a config write blocking on Postgres has no business
sharing that task. More decisively, the control API must keep answering while
the engine is down — telling an operator why the engine refused their model is
most of its value, and an API that dies with the thing it diagnoses cannot.

**Why not in the gateway** (Go, already owns the config topic): a gateway is
per-site and there are many; configuration is central. The API publishes to the
gateway's topic as any other MQTT client would.

### 6.2 Model lifecycle

The `models` table gains, by `ALTER TABLE … ADD COLUMN IF NOT EXISTS`:

| Column | Meaning |
|---|---|
| `state` | `TEXT NOT NULL DEFAULT 'active'` — `draft`, `active`, `retired`. Existing rows become `active`, preserving current behaviour. |
| `created_at`, `activated_at` | `TIMESTAMPTZ` |
| `created_by` | `TEXT` |

A partial unique index enforces the thing that matters:

```sql
CREATE UNIQUE INDEX IF NOT EXISTS models_one_active_per_root
    ON models (root) WHERE state = 'active';
```

**`root` is the line's identity — there is no separate `line` column.** The
first draft had one, and it was wrong twice over: it cannot come from the
document (`model.schema.json` is `additionalProperties: false` and `Model` is
`deny_unknown_fields`), and it would have duplicated `root` under another name.
A revision that changes its `root` changes every topic it publishes, so it *is*
a different line. **My call, not the user's.**

That index turns `service.rs`'s "removing the old row is the operator's job"
into a guarantee: one root has at most one active revision, so the topic
collision the engine refuses at boot can no longer be written.

`schema::load_models` gains `WHERE state = 'active'` — the only change to the
engine's read path, and behaviour-preserving for every row that exists today.

**Activation** is one transaction: retire the root's current active revision,
activate the named draft, write the audit row. The partial unique index means
two concurrent activations cannot both win; the loser gets a constraint
violation, which the API reports as a conflict rather than retrying.

The activation response states that the engine adopts the change on its next
start, and — for a model carrying KPIs — what that costs (§6.6).

### 6.3 Seeding must stop fighting the API

**This is a correctness blocker, not a nicety.** Compose runs the engine with
`--seed-dir /models` on *every* boot (`docker-compose.yml:216`),
`seed_from_json` is `DELETE`+`INSERT`, and `boot(…).context("boot")?` makes a
seed failure fatal under `restart: unless-stopped`.

So with the index above and no change to seeding: activate a new rig revision,
restart the engine to adopt it — which *is* the activation procedure — and the
re-seed of the old revision violates `models_one_active_per_root`. **The engine
crash-loops and does not come back.**

**My call:** seeding becomes idempotent. A seed file whose revision already
exists is skipped entirely. A seed file for a root that already has an active
revision is written as a `draft`, never activated. Only a root with no active
revision gets an active seed.

That keeps `make stack-up` demoing a running line out of the box and makes the
crash loop impossible. The subtlety worth logging loudly at boot, because it
reads like a failed seed otherwise: once an operator has activated their own
revision of a line, the fixture for that line is seeded as a draft and never
takes effect again.

### 6.4 Endpoints

Models:

| | |
|---|---|
| `GET /v1/lines` | One per root: the active revision, its drafts, and what the engine reports it is actually running (§6.7). |
| `GET /v1/models/{revision}` | The model, as `model.schema.json` describes it. |
| `POST /v1/models` | Write a draft. Validated; a rejection lists every problem. Writing to an existing revision is **refused in any state** — a revision's meaning must not change, or every stored sample carrying it becomes unattributable. |
| `POST /v1/models:validate` | Validate a submitted body without writing, for an editor checking as someone types. Note the shape: it takes a document, not a stored revision, so it works for a model that does not exist yet. |
| `POST /v1/models/{revision}/activate` | Activate, retiring the root's current active revision. Returns the warnings from §6.5. |
| `DELETE /v1/models/{revision}` | Drafts only. An active or retired revision is kept, because stored samples reference it. |

Gateways:

| | |
|---|---|
| `GET /v1/gateways` | Each gateway's desired revision, its last reported status, what its health says it is running, and how old that is. |
| `PUT /v1/gateways/{gateway_id}/config` | Validate, check against the active models, publish retained to `config/{gateway_id}/desired`, return `202` and the revision published. |
| `GET /v1/gateways/{gateway_id}/config` | Desired and reported, side by side. |

The two revision types must never be conflated: a **model** revision is a string
(`"2026-12-09.1"`), a **gateway config** revision is an integer.

### 6.5 Validation, in three layers — and the warnings that are the point

Three distinct refusal points, and keeping them distinct is load-bearing:

1. **Shape** — `schemas/model.schema.json`. A failure gets the JSON Pointer to
   the offending member. This is the layer an editor runs on every keystroke.
   **My call:** the `jsonschema` crate (already a dev-dependency of `modelling`)
   promoted to a real dependency, with the schemas embedded via `include_str!`
   rather than mounted — matching the gateway's `go:embed` precedent.
2. **Semantics** — `modelling::model::validate`, called, never reimplemented, so
   that "the API accepted it" and "the engine will run it" cannot come apart.
   A reimplementation that drifted would produce §4's first anti-goal exactly.
3. **Reachability** — new, and the API's own. This is goal 4 and anti-goal 2.

**Reachability warns; it does not refuse.** Authoring a line before its gateway
is configured is ordinary, and the engine already handles "no data yet"
gracefully by marking attributes stale. Refusing would make the shipped
`water-treatment` fixture undeployable — it names `gw_water_1`, which has no
gateway anywhere in the stack. So activation returns warnings and the operator
decides. The one thing that **does** refuse is a topic collision against another
root's active model, because that corrupts data rather than merely producing
none.

Three ways an attribute silently receives nothing today, all of which this
layer reports:

- **The gateway doesn't exist, or isn't collecting that tag.** Every
  `(gateway, source)` an attribute names, and every `raw_topic`, checked against
  that gateway's desired configuration. Runs in both directions — on a model
  write against the stored configs, and on a gateway-config write against the
  active models, so removing a tag an active model depends on is also reported.
- **The broker won't let the engine publish there.** `deploy/mosquitto/acl:40`
  grants the engine `topic write demo/#` only, and the file's own comment says
  "a model with another root is silent until a line for it is added". A UI could
  author a line that validates, runs, and publishes nothing.
  **My call:** the API takes a configured list of writable root prefixes,
  matching the ACL, and warns on a root outside it. Generating the ACL is out of
  scope — it is a static file plus a broker reload — and that gap is stated here
  so it caps what a UI can author knowingly rather than by accident.
- **Node-id escaping.** The gateway publishes to
  `raw/<gw>/<source>/<EncodeNodeID(node)>`, percent-encoding `/`, `+`, `#`, `%`
  and control bytes (`gateway/topic/topic.go`); the router matches the model's
  `raw_topic` byte-for-byte (`router.rs:803`); gateway-config `tags` hold the
  *unescaped* node id. There is **no Rust implementation of `EncodeNodeID`**.
  Neither fixture contains a `%`, so a naive string comparison passes today and
  would wrongly reject every S7-style node id such as
  `ns=3;s="DB_Main"."Station/1"`.
  **My call:** port `EncodeNodeID` into shared Rust with a cross-language parity
  test — the repo's existing idiom for a contract held in two languages. Per §7
  this is one of the two places a test that cannot fail is easiest to write by
  accident.

### 6.6 A model carrying KPIs

KPIs are not what this API is for, but it can write them, so it has to be honest
about one thing.

Because activation is adopted by a restart, and `engine_checkpoints` is keyed
`model text PRIMARY KEY` on the **revision string** (`checkpoint.rs:125`), a
newly activated revision finds no checkpoint. Its window accumulators, `seq` and
`last_ts` all start empty. For a model with no KPIs that is invisible — the next
reading publishes to its address and the historian stores it. For a model with
KPIs it means the current window's figures restart, which is §4's last
anti-goal.

**My call:** the API does not solve this; it states it. `activate` on a model
carrying KPIs returns a warning naming the affected KPI topics and saying their
current window will restart. §8.1 holds the fix for when it matters.

### 6.7 Did it take?

**Gateway side.** `PUT` publishes and returns `202` with the revision published
— not `200`, and not "applied". The API subscribes to
`config/{gateway_id}/reported` (`config-reported.schema.json`: `revision`,
`status` of `applied`/`rejected`/`failed`, `ts`, optional `error`) and keeps the
latest per gateway, so `GET` answers honestly: desired 7, reported 6, last report
40 s ago — it has not taken yet.

Deliberately a poll, not a long-held request. A gateway that is offline or
draining may take minutes; holding the request open would turn a slow gateway
into an API timeout and teach whoever is watching that timeouts are normal.

**The revision floor.** A gateway *silently ignores* a desired revision at or
below the one it is running and publishes **no report at all** — which is the
normal case on every reconnect, since the message is retained
(`gateway/internal/config/apply.go`). So a too-low revision would produce a 202
and a `reported` that never moves: §4's third anti-goal in its quietest form.
**My call:** the client supplies the revision (the schema requires it and
`additionalProperties: false` means the API cannot cleanly inject one), and the
API **refuses at-or-below the floor with 409 before publishing**, reading the
floor from `_meta/<gw>/health`'s `config_revision` — what the gateway is
actually running, including from its on-disk last-good cache. A silent wait
becomes a loud rejection.

**Model side.** The engine adopts a model on its next start, the API cannot
restart it, and nothing today reports which revisions it is running:
`models_loaded` is a count (`metrics.rs:64`) and `_meta/modelling/health`
carries no revision list, though `health.schema.json` already has a
`config_revision` field. So `GET /v1/lines` could claim a revision is active
while the engine runs the previous one, indefinitely.
**My call:** increment 1 includes a small engine change — publish the loaded
revisions on `_meta/modelling/health` — and `GET /v1/lines` reports configured
and running side by side. Without it the asymmetry with the gateway half is
indefensible.

### 6.8 Gateway configuration: what is authoritative

**My call: retained MQTT is authoritative; the API caches it.** The API
subscribes to `config/+/desired` as well as `config/+/reported`.

Two other writers exist today — the `rig-config` compose service, and the e2e
suite with its own revision counter (`e2e/helpers.go`) — and under this choice
both keep working untouched, with no compose, ACL or drill migration, and no
risk of the API's view silently diverging from what the broker holds. A gateway
the API has never seen reads as *unknown* rather than absent. The broker stays
the single source of truth it already is.

The cost, stated: `GET /v1/gateways` can only list gateways that have a retained
`desired` message or have reported health. There is no gateway registry and this
design does not add one.

### 6.9 Authentication

Nothing in the stack has HTTP auth — `/metrics` and `/healthz` are open, which
is fine for what they are. A write path is not.

**My call:** a single bearer token from the environment (`CONTROL_API_TOKEN`),
required on every write, optional on reads in development. No user accounts, no
sessions. Real identity belongs with the UI shell (item D), where someone is
actually logging in; a token now is honest about what it is, is one line to
check, and the UI's session layer sits in front of it rather than replacing it.
The audit trail records the token's label, in a `TEXT` column a user id fits
unchanged.

This does not protect the gateway config topic, which already has MQTT client
certificates and ACLs. The API is one more MQTT client with its own certificate.

### 6.10 Audit

One append-only table, written in the same transaction as the change:

```
control_audit(id, at, actor, action, subject, document, outcome)
```

`document` is the model or config as submitted, so the trail answers "what
exactly did we activate on the 14th" without depending on the row still
existing — the only way to answer it after a revision is retired.

### 6.11 Metrics and readiness

Follows the engine's `figures!` pattern: counters for writes accepted and
refused by layer, a counter for reachability warnings issued, a gauge for drafts
outstanding, a gauge for gateways whose reported revision lags desired.

`/healthz` reports ready when it can reach Postgres **and** its MQTT connection
is live. A control API that cannot write is not doing its job, and the failure
this codebase keeps meeting is a service that goes on reporting itself fine.

## 7. What is left to the builder

Settled here, so it is not re-litigated:

- `engine/crates/control/` as a new workspace member; `modelling` as a library
  dependency; axum.
- No `line` column; the partial unique index is on `root`.
- Idempotent seeding (§6.3) — **this one is a prerequisite, not a nicety.**
- Reachability warns; only a topic collision refuses.
- `validate` is called, never reimplemented.
- `202` plus a desired-vs-reported read; 409 for a revision at or below the floor.
- `EncodeNodeID` ported to Rust with a parity test.
- Engine publishes its loaded revisions.
- Bearer token, not sessions. Retained MQTT authoritative for gateway config.

Open to the builder's judgement:

- Whether the reachability checks live in `control` or in `modelling` beside
  `validate`. (Weak preference for `modelling`, so the engine could warn at boot
  about a gateway reference it cannot satisfy — a second use, not a requirement.)
- Request/response envelope conventions, error body shape, pagination.
- Whether the MQTT subscriptions live in the API process or a task beside it.
- Test strategy, within the repo's standard: mutation testing is the acceptance
  criterion and the suite must be able to fail. The reachability checks and the
  partial unique index are the two places a test that cannot fail is easiest to
  write by accident — the node-id one especially, since both fixtures pass it
  trivially.

## 8. Deferred, and why

### 8.1 KPI continuity and hot reload

Dropped from this increment with the scope revision (§5.1), kept here because it
returns the moment KPIs matter commercially. Two things, neither cosmetic:

- **`engine_checkpoints` must be keyed on `root`**, with the revision as a
  column, or every activation drops the in-flight window (§6.6).
- **KPI identity.** An accumulator can cross a revision only if the KPI's
  meaning is unchanged. Keyed on `(path, kind, inputs)`: unchanged keeps its
  window, changed starts fresh **and publishes the correction unretained**, per
  the existing retain asymmetry, so the discontinuity is visible rather than
  silent.

Hot reload then removes the restart entirely. The API surface above does not
change when it lands — only the sentence in the activation response about when
it takes effect.

### 8.2 Recorded defects this makes more reachable

Both are already in the handoff; neither belongs inside this work:

- **ADR 0004** — events are not replayed, so a restart loses that window's
  events and the KPI does not show it. Restart-based activation makes this
  reachable by an ordinary operator action. It should be fixed before, or
  alongside, §8.1.
- **The unbounded `WindowAccum.events` accumulator** — must be fixed before any
  `cycle_time` KPI runs on a high-rate source. An API that lets someone add one
  to a busy line makes that reachable too.

---

## Appendix: the two write paths today

| | Model | Gateway configuration |
|---|---|---|
| Store | Postgres, 5 tables keyed on `model_revision` | Retained MQTT message |
| Written by | `seed_from_json`, at engine boot, from a file | `mosquitto_pub -r -t config/<id>/desired` |
| Read by | `load_models`, at engine boot only | The gateway, on connect and on change |
| Revision | A string, unordered | An integer, with a silent floor |
| Confirms? | No — see §6.7 | Yes, `config/<id>/reported` |
| Validated? | `Model::from_json` + `validate` | `gateway-config.schema.json`, at the gateway |
