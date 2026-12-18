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

**`docs/roadmap.md` is the current order of work**, and it supersedes the C–I
list in the handoff, which was ordered for a KPI-centred product. Read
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

- **The UI writes gateway configuration and nothing else.** `web/` shows the
  tree, the values arriving, one tag's stored history, each line's configured
  revision against the one the engine reports running, and the gateways — and
  since I7.2 it configures a gateway on any of the three protocols over
  `PUT /v1/gateways/{id}/config`, waiting for the gateway's own report rather
  than calling a `202` applied. Since I7.3 it also asks the gateway what a
  device has, instead of requiring node ids to be typed from a document.
  Onboarding a device is no longer a JSON file. A line's model still is:
  drafting, validating and activating it is `curl`-only. Items E, F;
  increment I7.4 (the model editor).
- **The control API writes, but only `curl` calls it.** The model lifecycle —
  draft, validate, activate, retire, delete — and gateway configuration are
  both served over HTTP by `engine/crates/control/`, so neither a line's model
  nor a gateway's configuration has to be a JSON file any more. Every write is
  behind a bearer token, recorded in `control_audit` with the document as
  submitted, counted on `/metrics`, and refused by a `/healthz` that answers
  503 when Postgres or the broker is not answering. The engine publishes the
  revisions it has actually loaded, so `GET /v1/lines` reports configured
  against running rather than configured alone. I6 is complete; the console
  authenticates, displays that comparison (I7.1), configures a gateway (I7.2)
  and browses a device (I7.3). What is left is the model editor (I7.4).
- **Three protocols.** OPC UA, Modbus TCP and ingest from a foreign MQTT
  broker, all behind one driver seam (`gateway/internal/driver`), with the
  registry pinned against the schema's protocol enum so a fourth cannot be
  half-added. Still the biggest gap against MaestroHub, which ships hundreds of
  drivers — but the seam is now proven by three protocols rather than argued
  for by one.
- **No standards-based models.** MaestroHub is sold on OPC Companion Specs,
  CESMII and AAS. We have our own tree and envelope. Not on the roadmap yet,
  and arguably should be.

Device discovery closed with I7.3: a browse travels on
`discover/<gw>/request` and `discover/<gw>/response` behind
`POST /v1/gateways/{id}/discover`, and the console's gateway form has a panel
that browses an OPC UA address space, listens for a foreign broker's topics,
and shows the Modbus refusal as the reason it asks for a register map.

## Working agreements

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
- Mutation testing is the acceptance criterion: a test that cannot fail is not
  a test. `docs/handoff-2026-12-09.md` lists the specific ways tests in this
  repo have proved unable to fail.
- Develop on the branch stated in the session instructions; do not open a pull
  request unless asked.
