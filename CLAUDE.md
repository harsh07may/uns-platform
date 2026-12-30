# UNS platform — what this project is

## The intent

A platform in the shape of **MaestroHub** or **Litmus**: a layer that offers
**connectivity, contextualisation, and storage** of industrial data.

Concretely, the product has to let someone:

1. **onboard a device** — point the platform at a PLC or an OPC UA server and
   choose what to collect;
2. **get data from it** — reliably, including through outages;
3. **store it** — queryable history;
4. **see all of it in a clean UI** — the devices, their health, the tags, the
   contextualised tree, the data arriving.

Point 4 is part of the product, not a nicety. A platform whose configuration is
a JSON file and whose only view is a hand-provisioned dashboard has not shipped
this intent, however good its internals are.

## What this means for priorities

**The data plane is built. The control plane — everything a person touches — is
not.** That gap is the project's main risk, and work should be weighted toward
closing it rather than deepening what already works.

**`docs/strategy/2026-12-21-platform-parity.md` is the current order of
work.** It was written against a running MaestroHub, and it supersedes
`docs/roadmap.md` (whose connector analysis is still useful reference). Its
central decisions: the user-facing unit is a *Connection* covering devices and
integrations; the gateway becomes an internal runtime the install ships one of;
integrations are declarative routes, not a flow editor; identity is users and
three roles. Each phase gets its own plan under `docs/superpowers/plans/`. Read
`docs/handoff-2026-12-10.md` for current state (it continues
`docs/handoff-2026-12-09.md`, which still holds the data plane and the test
pathologies) and `docs/superpowers/specs/2026-12-09-control-api-design.md` for
the write path.

Connectors are the market gap: MaestroHub ships 90+ rising to 142, Litmus 250+,
we ship one. The protocol seam is cheaper than it looks — eight of the gateway's
ten packages already name no OPC UA type — and the roadmap says what it touches.

## KPIs are not the product

The modelling engine computes six KPI kinds over event-time shift windows
(`count`, `ratio`, `rate`, `time_in_state`, `cycle_time`, `oee`). **This is
surplus to the intent above and must not drive the roadmap.**

Do not build UI around it, do not plan increments around its continuity, and do
not treat a seventh KPI kind as a priority. It is dormant when a model
configures no KPIs — `schemas/examples/valid/model/minimal.json` is a valid,
useful model with none — so it costs nothing to leave in place.

Why neither MaestroHub nor Litmus ships one, which is the reason to be wary of
it: OEE has no single correct definition, so shipping one is a liability; the
MES usually already owns the number and wins any disagreement (MaestroHub is
Siemens-distributed, and Siemens sells Opcenter); and "your OEE is wrong" is an
unbounded support surface. Those products put computation in a flow editor and
sell connectivity and contextualisation instead.

**What is worth keeping from that work** is not the KPI kinds but the time
machinery underneath, because it is correctness rather than opinion: event-time
processing so an outage backfill lands in history where it belongs, corrections
that are visible via `seq` and the retain asymmetry rather than silent
overwrites, explicit staleness instead of a dead retained value posing as live,
and exact large integers. Those serve storage correctness and would be needed
with zero KPIs.

## Known gaps against the intent

- **The UI writes.** `web/` shows the tree, the values arriving, one tag's
  stored history, each line's configured revision against the one the engine
  reports running, and the gateways. Since Phase 2 a person adds a *device* (a connection) in four steps over
  `/v1/connections`: kind, address with a test, signals picked from what the
  device lists, name. The runtime's configuration is compiled from the
  connections and nobody writes one by hand. The console says "device" and never "gateway"; the
  runtimes are a read-only table under Admin. A line is edited as signals with
  a machine, a name, a unit and a type, and started with one button that checks
  it first; the console numbers its revisions. Neither a device nor a line is a JSON file any more. What it
  still cannot draw is a line's event rules or its KPIs — the editor carries
  both through untouched rather than deleting what it cannot show.
- **People sign in, and roles decide.** Since Phase 1, users with one of three
  roles (admin, editor, viewer) sign in with a session cookie, API tokens carry
  a role each, and `CONTROL_API_TOKEN` survives only as an admin-rights
  bootstrap for scripts; every endpoint is a row in one table
  (`control::endpoints`) that names its label, its permission and what it does,
  and the router, the check and the API page are made from it. The audit trail
  names the person or token. A
  line's lifecycle — draft, validate, activate, retire, delete — is served under
  `/v1/lines` and devices under `/v1/connections`, both by
  `engine/crates/control/`. Every write is recorded in `control_audit` with the document as
  submitted, counted on `/metrics`, and refused by a `/healthz` that answers
  503 when Postgres or the broker is not answering. The engine publishes the
  revisions it has actually loaded, so `GET /v1/lines` reports configured
  against running rather than configured alone. I6 is complete, and so is I7:
  the console authenticates, displays that comparison (I7.1), configures a
  gateway (I7.2), browses a device (I7.3) and edits a line's model (I7.4).
- **Three protocols.** OPC UA, Modbus TCP and ingest from a foreign MQTT
  broker, all behind one driver seam (`gateway/internal/driver`), with the
  registry pinned against the schema's protocol enum so a fourth cannot be
  half-added. Still the biggest gap against MaestroHub, which ships hundreds of
  drivers — but the seam is now proven by three protocols rather than argued
  for by one.
- **Data goes out as values, to three kinds of system.** Since Phase 3 a person
  sends a folder of the tree to a webhook, a PostgreSQL database or another
  MQTT broker under **Integrations**: a *destination* and a *route*, served
  under `/v1/destinations` and `/v1/routes` and carried out by `egress`, a
  second program in `gateway/` that shares the disk queue. It delivers at least
  once, one queue per route, so one system being away delays only its own.
  Events are not sent, there is no Kafka, and there is no choice of fields.
- **Alarms are rules on tags, and no more.** Since Phase 4a the `alarms` service
  judges every value against rules people make under **Alarms** (a limit, on or
  off, a bit, a code from a list), and watches devices and services without any.
  Admins and editors acknowledge. `egress` sends them as mail, to Slack, Teams, a
  webhook or a broker. Rules read the tree and not the raw signals, so a signal
  needs a line first. OPC UA's own alarms, shelving and escalation are not there;
  Phase 4b adds the first.
- **No standards-based models.** MaestroHub is sold on OPC Companion Specs,
  CESMII and AAS. We have our own tree and envelope. Not on the roadmap yet,
  and arguably should be.

Device discovery closed with I7.3: a browse travels on
`discover/<gw>/request` and `discover/<gw>/response` behind
`POST /v1/connections:browse`, and the console's device form browses an OPC UA
address space, listens for a foreign broker's topics, and asks for a register
map where Modbus has nothing to browse.

## Working agreements

- `deploy/compose.yml` is the product and needs only Docker;
  `deploy/compose.test.yml` is the test stack on top. A fixed credential, a
  published port or a fixture belongs in the second. `make test-install` is
  the check that the first still installs from nothing.
- Postgres is the source of truth for model configuration. The JSON fixtures in
  `testdata/models/` only seed it.
- `schemas/` holds the contracts. The six message schemas generate Go and Rust
  types; `model.schema.json` does not, and says why in its own description.
- **A generated schema may not use `oneOf` or `if`/`then` to discriminate a
  union.** `go-jsonschema` silently drops every `oneOf` branch and emits
  `interface{}` for `allOf`/`if`/`then`, while the runtime validator honours
  both — so a document validates and is then stripped of the fields the branch
  carried, with no error anywhere. Use nested per-variant objects with a
  sibling discriminator, and enforce "exactly one, matching the
  discriminator" in hand-written validation, as `modelling::model::validate`
  does for the model schema. The evidence is in
  `docs/superpowers/specs/2026-12-09-ui-and-three-protocols-design.md`.
- **A generated schema may not express a rule about an optional array being
  present.** An optional array serialises identically whether it is empty or
  absent: `go-jsonschema` emits `omitempty` and `cargo typify` emits
  `skip_serializing_if = "Vec::is_empty"`, so `[]` and "not there" are the
  same bytes on the wire and the receiving side cannot tell them apart. A rule
  of the form "this array is present when the status is ok" is therefore
  unenforceable and will be broken by a correct message about an empty result.
  Make the array **required** instead. Found writing
  `discovery-response.schema.json` in I7.3.
- **A generated schema may not use a cross-file `$ref`.** `cargo typify`
  panics: `external references are not supported: a.schema.json#/$defs/thing`.
  Two schemas that must agree on a shape spell it out twice and are held
  together by a test, as `TestTheTwoSpellingsOfAnOpcuaConnectionAgree` holds
  `gateway-config`'s OPC UA settings against `discovery-request`'s OPC UA
  connection.
- **A `$defs` entry is named from its key, not its `title`.**
  `--struct-name-from-title` applies to the root schema only, so
  `$defs/node` generates a type called `Node` in both languages however the
  title reads. Name the key what the type should be called.
- **Where a reply carries findings, the key is a decision with a test.**
  `POST /v1/lines:validate`, `POST /v1/lines/revisions` and a refused
  `POST /v1/lines/revisions/{rev}/activate` all answer with `warnings` and `refusals`,
  and reading the wrong one fails silently: an empty list renders as "nothing
  to report" on the one reply that refused. So reply-reading lives in a plain
  module with tests (`web/src/data/verdict.ts`), never inline in a hook or a
  component where the web runner — which has no DOM — cannot reach it.
- Mutation testing is the acceptance criterion: a test that cannot fail is not
  a test. `docs/handoff-2026-12-09.md` lists the specific ways tests in this
  repo have proved unable to fail.
- Develop on the branch stated in the session instructions; do not open a pull
  request unless asked.
