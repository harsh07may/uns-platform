# Roadmap

> **Superseded on 21 December 2026** by
> `docs/strategy/2026-12-21-platform-parity.md`. The order of work below is no
> longer current; the connector analysis (from "## Connectors") is still valid
> reference.

Ordered against the intent in `CLAUDE.md`: **connectivity, contextualisation,
storage, and a UI a person can see it in.** This replaces the C–I list in
`docs/handoff-2026-12-09.md`, which was ordered for a product whose centre was
the KPI engine.

## Where we are

**Built and drilled** — 24 end-to-end drills:

- Connectivity, drilled for one protocol: OPC UA subscriptions, TLS with client
  certificates, disk buffering through outages, exact large integers, health and
  staleness reporting, config applied from MQTT with a report back and last-good
  retained on failure. The two protocols added since are covered by unit tests
  against a fake device and a fake broker, not by a stack drill.
- Contextualisation: raw tag → addressed, typed, unit-bearing UNS topic, with
  transforms; events; model revision carried on every published value.
- Storage: TimescaleDB, deduplicated, event-time, 5,000 msg/s sustained.

**Built since:** the console (`web/`) — read-only, and rendering a fixture
until the read API answers, but it is a screen that shows the gateways, the
tree and the values arriving.

**Built since:** the read API (`engine/crates/control/`), so the console shows
a real plant rather than a fixture.

**Built since:** two more protocols — Modbus TCP, and ingest from a foreign
MQTT broker — behind the driver seam, so "one protocol" is no longer the
sentence that describes connectivity. See increments I1, I4 and I5 of
`docs/superpowers/specs/2026-12-09-ui-and-three-protocols-design.md`.

**Built since:** the console's history panel, so the storage leg is visible
without running a query.

**Built since:** the control API — the model lifecycle and the gateway
configuration write path, both validated before anything is published, with
every write behind a bearer token, recorded in `control_audit`, counted on
`/metrics`, and refused by a `/healthz` that can say no. The engine publishes
the revisions it has actually loaded, so `GET /v1/lines` reports what a line is
configured to run against what is running (increments I6.1–I6.7). Configuration
is no longer a JSON file and a hand-published retained message.

**Built since:** the console authenticates. It asks for the bearer token, keeps
it in `sessionStorage` only, routes every request through one client module,
and has a lines view that shows what each line is configured to run against
what the engine reports running (increment I7.1). The dev proxy no longer
injects the token, so dev and production take the same path.

**Built since:** the gateway onboarding form (increment I7.2). A gateway is
configured from the console on any of the three protocols, the form prevents
by construction what the schema cannot express, and the screen waits for the
gateway's own report rather than treating a `202` as applied. Finding that
required fixing the write path itself: `PUT .../config` answered `202` with
the broker down, because `AsyncClient::publish` queues and returns `Ok`, so a
publish is now confirmed by reading it back off the subscription.

**Built since:** device discovery (increment I7.3). A person onboarding a
device asks the gateway what it has rather than typing node ids from a
document: OPC UA browses its address space a folder at a time, MQTT ingest
listens and reports the topics that carried a message with a sample of each,
and Modbus answers with a refusal the form shows as the reason it asks for a
register map. It travels on `discover/<gw>/request` and `discover/<gw>/response`
with a correlation id the control API mints, behind
`POST /v1/gateways/{id}/discover`, and every browse is recorded in
`control_audit` -- a browse dials somebody's PLC.

**Built since:** the model editor (increment I7.4), which closes I7. A line's
model is drafted, checked, saved and activated from the console. The tags a
gateway is configured to collect are turned into attributes with a suggested
path each, the console reimplements the gateway's raw-topic encoding in
TypeScript and is held to the same vectors as the Rust one, and editing an
existing line opens a copy with a blank revision because two revisions
publishing to one topic is what the engine refuses at boot. The draft is shown
against the revision it would replace, by path rather than by id. Three
buttons in one order — check, save, activate — and activate is disabled while
the API's refusals stand.

**Still not built:** nothing in I7. What a person cannot yet do from the
console is edit a line's event rules or its KPIs; the editor carries both
through untouched rather than drawing them, so saving a model from the screen
does not delete them.

That asymmetry was the whole of the project's risk, and it is now closed for
the onboarding path: the data plane is the part most projects of this kind get
wrong and ours is proven; the part a buyer actually judges — a person
onboarding a device by clicking, and giving its tags a place in the tree — is
in (I7.1 the token and the lines view, I7.2 the gateway form, I7.3 discovery,
I7.4 the model editor). What remains against MaestroHub and Litmus is breadth
of connectors and standards-based models, not the absence of a control plane.

## What changed from the old order

The old list was C (control API) → D (UI shell) → E (browse) → F (editor) →
G (webhooks/REST) → H (certs) → I (protocols, "explicitly parked, much later
later").

Two things are wrong with that against the intent:

1. **The write path came before the read path.** Making the platform *visible*
   is far cheaper than making it *configurable*, and it is what turns the
   project from something to be taken on trust into something to look at.
2. **Protocols were last.** Connectors are the product in this market:
   MaestroHub ships 90+ rising to 142, Litmus 250+. We ship one. Parking that
   while deepening contextualisation had the priorities inverted.

## Superseded by a design, 9 December

The order below was written before the programme was costed. It is now
**superseded by `docs/superpowers/specs/2026-12-09-ui-and-three-protocols-design.md`**,
which covers the UI and three protocols as one sequenced programme (I1–I7) and
settles three things this section left open:

1. **The sequence is contract first, then the UI, then the drivers.** An
   onboarding UI for three protocols needs per-protocol forms, so
   `gateway-config.schema.json` has to grow a `protocol` discriminator either
   way — and anything built before that lands gets reworked. The R1/R2 swap
   note below is resolved by doing neither first: the schema work alone, with
   no drivers, is days.
2. **The third protocol is MQTT ingest, not Siemens S7.** S7 is out of the
   programme: it is the connector customers name, but its Go library landscape
   has no production evidence and it needs an evaluation spike of its own.
   OPC UA subscribes, Modbus polls, MQTT is pushed to us — between them the
   three cover the whole spread a seam has to abstract.
3. **A discriminated union cannot be expressed in these contracts.** Tested:
   `go-jsonschema` silently drops every `oneOf` branch, and emits
   `type Source interface{}` for `allOf`/`if`/`then`. The runtime validator
   honours `oneOf` correctly, so a valid Modbus source validates and is then
   stripped of every field that makes it one. Nested per-protocol settings
   objects are the only shape both generators handle. The design has the
   evidence.

The sections below are kept because the connector analysis, the seam audit and
the *Later* list are still accurate and still referenced.

## The order

### R1 — Read API and a read-only UI

The smallest thing that makes the platform visible. One page, a thin read API
over Postgres and MQTT. No lifecycle, no activation, no write path.

Shows: every gateway and whether it is online, its config revision and what it
reports running, every source and the tags it collects, the contextualised tree
with live values, units and quality, and how far behind the historian is.

Why first: it needs nothing that does not exist, and it answers the question the
project currently cannot — *show me*.

> **Swappable with R2.** If R2 lands first, this is built against the final
> multi-protocol contract instead of an OPC-UA-shaped one. The rework if R1 goes
> first is small — a source grows a `protocol` field and the page shows it — so
> visibility is worth more than avoiding it. Flip them if the contract churn
> matters more than seeing something.

### R2 — Protocol seam, proven by Modbus TCP

The old item I, moved from last to second. See **Connectors** below for what it
touches and why Modbus is the one that proves it.

### R3 — Control API

Designed already: `docs/superpowers/specs/2026-12-09-control-api-design.md`,
revised to the smaller shape. Draft/active model lifecycle, validated writes,
the gateway config write path, reachability warnings, a restart to adopt.

Why after R2: the API validates against `gateway-config.schema.json`, and R2
changes that schema. Building the write path twice is the one piece of rework
genuinely worth avoiding.

### R4 — Device onboarding in the UI, with OPC UA browse

The old D, E and F collapsed into the workflow they exist to serve: point the
platform at a device, see what it offers, pick tags, give them addresses and
units, activate. Browse matters here because typing node ids by hand is the step
that makes onboarding feel like programming.

This is the first point at which the intent's four verbs — onboard, collect,
store, see — are all true through a UI.

### R5 — Siemens S7

### R6 — MQTT ingest

Both below.

### Later, named so they are not forgotten

- **Standards-based models** — OPC Companion Specs, CESMII, AAS. MaestroHub is
  sold on these and we have none. Probably more commercially load-bearing than
  anything else on this list, and it is not costed yet.
- **Egress** — Databricks, Snowflake, generic webhook. MaestroHub's storage story
  is largely "into your warehouse", and ours stops at our own TimescaleDB.
- **Ethernet/IP (CIP)** — the North American counterpart to S7. Candidate
  fourth connector; see the risk note.
- **OPC UA server certificate trust** — ADR 0003. Sign & Encrypt currently means
  encrypted, not authenticated. A security gap, not a feature.
- **Fleet management** — many sites, one console. Litmus Edge Manager's job.
- **Recorded defects** — ADR 0004 (events are not replayed) and the unbounded
  `WindowAccum.events` accumulator. Both are in the handoff. Neither blocks
  anything above, because both are in the KPI layer.

---

## Connectors

### The seam, and the good news

The gateway was built with the seam nearly in place. `source.Run` streams
`Sample` values on a channel and reports connect/disconnect through a
`StateFunc`; **everything downstream of `Sample` — buffering, publishing,
health, topic encoding — is already protocol-agnostic.** Of the gateway's ten
packages, exactly two name `gopcua` at all: `internal/source` (`source.go`, 520
lines, plus its tests) and `internal/raw` (`raw.go` and its test). `buffer`,
`publish`, `health`, `config`, `bootstrap`, `topic`, `mqtt` and `cmd/gateway`
are clean.

Three places leak, and they are the work:

1. **`Sample.Status` is a `ua.StatusCode`**, and `internal/raw/raw.go` reads it
   (`isGood`, plus a type switch). Becomes a neutral quality; each driver maps
   into it. Contained to two files.
2. **`raw-envelope.schema.json`'s `type` is described as "the OPC UA built-in
   data type"** — but the *enum values* are reusable as they stand: `Boolean`,
   `SByte`…`Int64`, `Byte`…`UInt64`, `Float`, `Double`, `String`, `DateTime`.
   Modbus registers (UInt16/Int16/UInt32/Float) and S7 types
   (Bool/Byte/Word/DWord/Int/DInt/Real) both map onto that set without adding a
   member. So this is a **description and ownership change, not a vocabulary
   change** — much cheaper than it first looks. It still regenerates the Go and
   Rust types, and `historian/src/decode.rs` and modelling's `AttrKind` read the
   field, so it is a contract change with a blast radius.
3. **`gateway-config.schema.json`'s `$defs/source` requires `security_policy`
   and `security_mode`** with `additionalProperties: false`. A Modbus source has
   neither. Needs a `protocol` discriminator with per-protocol branches.

A seam with one implementation is not a seam, which is why R2 is "the seam
*and* Modbus" rather than the seam alone.

### R2 — Modbus TCP

**Why it is the one that proves the seam.** The simplest protocol in industrial
use: read holding registers, input registers, coils; no sessions, no
subscriptions, no security model, no type system beyond 16-bit words. Everything
the seam has to abstract shows up, and nothing else does.

**Why it is worth shipping on its own merits.** It is what legacy equipment,
VFDs, power meters and cheap sensors speak when they speak anything.

**What it forces us to confront, which OPC UA hid:** Modbus has no data types —
a register is 16 bits and the *client* decides whether two of them are a float,
a signed int, or byte-swapped. And it has no subscriptions, so the gateway must
poll. Both are real design decisions the current contract has never had to make:
a per-tag type declaration, and a poll interval that means something different
from `sampling_interval_ms`.

**Library risk: low.** Several candidates, and the protocol is simple enough to
implement if none holds up. Due diligence is a task, not an assumption —
maintenance status could not be established from search for any Go Modbus
library, so commit history and open issues need reading directly.

### R5 — Siemens S7

**Why this one.** It is the connector customers name. Siemens is the dominant
PLC vendor outside North America, and both MaestroHub and Litmus lead their
connector lists with S7. Nothing else on the list opens as many doors.

**Library risk: the highest on this roadmap, and it should be costed as such.**
The Go landscape is fragmented and none of it has visible production evidence:

- `robinson/gos7` is the original pure-Go implementation, but its last release
  is roughly two years old and a fork documents that it cannot write a BOOL bit
  without clobbering neighbouring bits.
- `anviod/gos7` is a more recently active fork — v0.0.3, June 2026, BSD-3 —
  adding multi-area write.
- `otfabric/go-s7comm` is a separate newer MIT library built on its own COTP
  transport, requiring Go 1.23+.

**So R5 starts with an evaluation spike, not an implementation.** If none holds
up, the fallbacks are snap7 through cgo — which costs the pure-Go build and the
single static binary — or writing the COTP/S7comm client ourselves, which is a
plan of its own. Reading-only helps: the BOOL-write defect that sinks
`robinson/gos7` for control does not affect us, because this platform reads.

### R6 — MQTT ingest

**Nearly free, and strategic out of proportion to its cost.** We already run a
broker and an MQTT client; a source whose protocol is `mqtt` subscribes to a
topic pattern and maps each message onto a tag.

**Why it matters more than it looks.** It onboards any device or third-party
gateway that already publishes MQTT — Kepware, HiveMQ Edge, a competitor's edge
node, a vendor's own IoT module. A prospect can feed us without ripping anything
out, which makes it a wedge rather than a driver.

**What it needs that the others do not:** a payload contract per source. An
arbitrary publisher's JSON is not our raw envelope, so each MQTT source needs a
declared mapping from its payload to value, type, timestamp and quality — and a
defined answer for a message that does not match, which must be a counted
rejection rather than a silent drop or a crash.

### Why not Ethernet/IP yet

It is the obvious fourth — the North American counterpart to S7 — but CIP is a
substantially harder protocol than the three above and the Go options are young.
It belongs after the seam has carried three implementations and the shape has
stopped moving.

---

## What is deliberately not on this roadmap

- **A seventh KPI kind, or anything else in the KPI engine.** See `CLAUDE.md`.
  The engine stays, dormant; nothing here is built on it or around it.
- **A flow or pipeline editor.** Litmus's answer to computation is a flow canvas
  (capped at four concurrent flows); ours is declarative configuration. Building
  a canvas would be adopting their model late and badly.
- **Our own dashboards.** Grafana reads TimescaleDB directly and that is enough.
  R1's UI is for seeing the *platform* — devices, tags, health, the tree — not
  for charting history.
