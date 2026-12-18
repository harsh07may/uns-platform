# Design — the UI, and three protocols

**Status:** awaiting approval. Nothing here is built.

## Intent

From `CLAUDE.md`: a layer offering **connectivity, contextualisation and
storage** of industrial data, in the shape of MaestroHub or Litmus, where a
person can **onboard a device, get data from it, store it, and see all of it in
a clean UI.**

This document covers the two halves that are missing: the UI, and enough
connectivity to be credible. When it is done, the four verbs in that sentence
are all true through a browser, for three protocols.

## Goals

1. **See it.** Every gateway and whether it is online; its configuration
   revision and what it reports running; every source and the tags it collects;
   the contextualised tree with current values, units and quality; and how far
   behind the historian is.
2. **Onboard through the UI.** Choose a protocol, enter connection details,
   discover or enter tags, give them tree addresses and units, activate — with
   no text editor and no `psql`.
3. **Three protocols.** OPC UA (built), **Modbus TCP**, **MQTT ingest**.

## Non-goals

- **No KPI UI.** `CLAUDE.md` is explicit; the engine's KPI code stays dormant.
- No multi-site fleet management. One site, one console.
- No egress to Databricks, Snowflake or webhooks.
- No user accounts or roles. A single bearer token, as the control API design
  already decided.
- No Siemens S7. It is the connector customers name and it is the next one to
  cost, but its Go library landscape has no production evidence and it needs an
  evaluation spike of its own. Deliberately out of this programme.
- No Modbus register probing. See *Discovery* below.

## Anti-goals

Things that would make this a failure even if every test passed:

- **A UI that needs the schemas open beside it.** If onboarding a device means
  knowing what `security_policy` or `word_order` mean before you can fill the
  form, we have shipped a JSON editor with rounded corners.
- **A seam with one real driver and two toys.** Modbus and MQTT ingest must be
  usable, not demos that prove an interface compiles.
- **Silent data loss between validation and use.** See the constraint below;
  this already nearly happened and it is the sharpest risk in the programme.
- **Building the UI twice.** The reason the contract comes first.
- **A second configuration surface.** Retained MQTT stays authoritative for
  gateway config and Postgres for model config. The UI must not become a third
  place where truth lives.

## Constraints

### The code generators cannot express a discriminated union

Tested, not assumed. Three shapes for a protocol-tagged source were generated
through `go-jsonschema` (the Go side) and `cargo typify` (the Rust side):

| Schema shape | What `go-jsonschema` produced |
| --- | --- |
| `oneOf` branches with `const` discriminator | **Every branch silently dropped.** `Source` had only `source_id` and `protocol`. No `endpoint`, no `host`, no `topic_filter`, and no branch types at all — 91 lines of nothing. |
| Flat properties + `allOf` / `if` / `then` | **`type Source interface{}`.** It gives up entirely. |
| **Nested per-protocol settings objects** | **Clean.** `Protocol` as a typed enum, three optional pointers, and every nested type fully generated — including `ModbusTag` with its own enums for area, type and word order. |

The first shape is dangerous rather than merely unusable. The runtime validator
(`santhosh-tekuri/jsonschema`) honours `oneOf` correctly, so it **accepts** a
valid Modbus source — and the generated type then discards every field that
makes it one. Demonstrated: the validator accepted
`{"source_id":"meter_1","protocol":"modbus_tcp","host":"10.0.0.9","unit_id":1,"poll_interval_ms":1000}`
and the generated type kept `{"protocol":"modbus_tcp","source_id":"meter_1"}`.
A gateway would validate a config and then collect nothing, with no error
anywhere.

`cargo typify` handles the nested shape cleanly too, and additionally derives
newtypes for the patterned strings (`SourceSourceId`, `OpcuaSettingsEndpoint`).

**So: nested per-protocol settings objects, and the "exactly one settings block,
matching `protocol`" rule is enforced in hand-written validation.** That split
is already this repository's documented convention — `model.schema.json`
governs shape while `modelling::model::validate` governs the rules that need
the whole document in view — so this adds no new idea, only a second instance.

### The seam is nearly in place already

Of the gateway's ten packages, **exactly two name an OPC UA type**:
`internal/source` (`source.go`, 520 lines) and `internal/raw`. `buffer`,
`publish`, `health`, `config`, `bootstrap`, `topic`, `mqtt` and `cmd/gateway`
are already protocol-agnostic, because everything downstream of `Sample` is.

Two leaks:

1. **`Sample.Status` is a `ua.StatusCode`** and `internal/raw/raw.go` reads it
   (`isGood`, plus a type switch that discards a status code appearing as a
   value). Becomes a neutral quality that each driver maps into.
2. **`raw-envelope.schema.json`'s `type` is described as "the OPC UA built-in
   data type"** — but its *enum values* are reusable unchanged. Modbus
   registers (`UInt16`/`Int16`/`UInt32`/`Float`) and S7 types
   (`Bool`/`Byte`/`Word`/`DWord`/`Int`/`DInt`/`Real`) both map onto
   `Boolean`, `SByte`…`Int64`, `Byte`…`UInt64`, `Float`, `Double`, `String`,
   `DateTime` without adding a member. **A description and ownership change,
   not a vocabulary change** — far cheaper than it looks, though it still
   regenerates both languages and `historian/src/decode.rs` and modelling's
   `AttrKind` read the field.

### Postgres does not hold gateway configuration

`historian/src/decode.rs::classify` returns `TopicKind::Ignore` for anything
under `config/`. Health and metrics are stored; configuration is not. So the
read API **cannot** be Postgres-only: which sources and tags a gateway collects
lives only in the retained `config/<gw>/desired` and `config/<gw>/reported`
messages. This is a constraint discovered by reading, and it decides the read
API's shape.

### What the two new protocols force us to confront

OPC UA hid both of these:

- **Modbus has no data types.** A register is sixteen bits and the *client*
  decides whether two of them are a float, a signed integer, or byte-swapped.
  So a Modbus tag carries its own `type` and `word_order` — a per-tag type
  declaration the contract has never needed.
- **Modbus has no subscriptions**, so the gateway polls. `poll_interval_ms`
  means something categorically different from `sampling_interval_ms`: the
  latter asks a server how often to sample and the publishing interval is
  separate; the former *is* the sample rate and the gateway owns it.
- **MQTT ingest is pushed to us**, so there is no polling and no connect
  handshake per source — only a broker subscription. And it **must not
  subscribe to its own output**: a `topic_filter` of `#` or anything matching
  `raw/` would feed the gateway's publications back into itself. This is a
  validation rule, not a warning.

Between them the three protocols cover subscribe, poll and push. A seam that
handles all three is a seam rather than an abstraction with one implementation
wearing a hat.

### Standing agreements

- Postgres is the source of truth for model configuration; retained MQTT for
  gateway configuration.
- `schemas/` holds the contracts. The six message schemas generate both
  languages; `model.schema.json` does not and says why.
- **Mutation testing is the acceptance criterion**: a test that cannot fail is
  not a test. Every increment below states what must fail when broken.

## Approaches

### Sequencing — three considered, one chosen

An onboarding UI for three protocols needs per-protocol forms, so
`gateway-config.schema.json` has to grow a `protocol` discriminator either way.
Whatever is built before that lands gets reworked. That fact drove the choice.

| Approach | Trade-off |
| --- | --- |
| **UI first, accept the rework** | Fastest to something on screen. The page and its API then change when the seam lands — small, but it touches generated types in both languages. |
| **Drivers first, UI last** | Strongest connectivity soonest, zero UI rework. Weeks before there is anything to look at, which is the gap this programme exists to close. |
| **Contract, UI, then drivers** ← **chosen** | The schema work alone — no drivers — is days. The UI is then built once against the final shape, and drivers land behind an API that already knows they are coming. Visibility arrives in the second increment instead of the first, and the rework is zero. |

Chosen in conversation. It also front-loads the riskiest unknown — whether the
contract *can* be expressed — which is exactly where the generator defect was
found.

### The driver interface — my call

```go
// A Driver collects from one source and streams samples until ctx is done.
type Driver interface {
    Run(ctx context.Context, src contracts.Source, out chan<- Sample, state StateFunc) error
}

// A Browser is a Driver that can enumerate what a source offers. Optional:
// Modbus cannot, and a UI must degrade to manual entry rather than pretend.
type Browser interface {
    Browse(ctx context.Context, src contracts.Source, path string) ([]Node, error)
}
```

`Run`'s signature is today's `source.Run` minus `allowInsecure` (which moves
into the OPC UA driver's own construction). One required method, so it is
nearly a function type; the interface earns its keep only because `Browser` is
a second, *optional* capability, and Go's idiom for "some implementations can
also do X" is exactly this. The supervisor dispatches on `src.Protocol`.

Considered and rejected: a single `Driver` with `Browse` required, which would
force Modbus to return a "not supported" error that the UI must then
special-case anyway — the same branch, moved somewhere it reads worse.

### The read API's inputs — my call, forced by the constraint above

| What the UI shows | Where it comes from |
| --- | --- |
| Gateways, and the sources and tags each collects | Retained `config/+/desired` and `config/+/reported` over MQTT |
| Gateway online / offline, per-source connectivity | Retained `_meta/<gw>/health` over MQTT — **corrected, see below** |
| The tree: paths, current values, units, quality | Postgres, `topics.kind = 'uns'`, newest row per topic |
| History behind any value | Postgres |
| Historian lag | Postgres, age of the newest `_meta/<gw>/health` row when stored |

**Correction, made while building I2.** The row above originally read
"Postgres, `topics.kind = 'meta'`". That is wrong, and it was wrong when
written. `historian::decode::decode_health` stores only the `status` string
and discards `sources`, `clock_skew_ms` and `config_revision` — so the stored
row cannot say which of a gateway's sources is down, which is precisely what
the console shows. Health is read from the retained `_meta/<gw>/health`
message instead: it carries the whole document, arrives on subscribe with no
polling, and is current rather than newest-stored. The stored rows are still
used for one thing, the thing that needs them by definition — measuring how
far behind the historian is.

So: one axum service with an MQTT subscription (retained config only, which
arrives on subscribe and needs no polling) and a Postgres pool.

**The honesty rule:** the tree's values come from the historian, so they are
*newest stored*, not *now*. Every value the UI shows carries its age, and the
historian lag is on screen. I considered reading retained UNS topics over MQTT
for true live values and rejected it for v1: it doubles the state the API
holds, and a visible age is more useful than an invisible millisecond. If
latency turns out to matter, an MQTT path or server-sent events is an additive
change behind the same endpoints.

### The UI stack — my call, and the one most likely to be overridden

**Server-rendered templates plus htmx. No Node, no build step.**

There is no JavaScript anywhere in this repository today — no `web/`, no
`package.json`. Adding a React or Svelte toolchain means adding Node to CI, a
lockfile, and a bundle step to a product that currently ships as two static
binaries and some schemas.

htmx covers what this UI actually does: poll a fragment for live values, post a
form, swap a panel, drive a wizard. A configuration-and-monitoring console is
squarely within it.

The trade-off, stated plainly: if the UI later wants to be a rich client — a
draggable tree, a live-updating canvas, offline editing — this is a rewrite, not
an extension. I think that is the right bet for a console whose job is to show
state and submit forms, and the wrong bet if you picture something closer to
Node-RED's canvas. **Say so now if you picture the canvas**, because this is
cheap to change today and expensive in three increments.

## The increments

Each is independently shippable and leaves the suite green.

### I1 — The protocol contract. No drivers. — **built**

- `gateway-config.schema.json`: `protocol` enum plus nested `opcua`,
  `modbus_tcp` and `mqtt` settings objects, each `additionalProperties: false`.
  Modbus tags carry `area`, `address`, `type`, `word_order`; MQTT carries
  `topic_filter` and `payload`.
- Hand-written `contracts.ValidateSource`: exactly one settings block, matching
  `protocol`; and an MQTT `topic_filter` that cannot match `raw/`, `_meta/` or
  `config/`.
- `raw-envelope.schema.json`: the `type` field's description becomes the
  platform's own type vocabulary, with the per-protocol mappings named.
- Neutral `Quality` on `Sample`; `internal/raw` reads it; the OPC UA driver maps
  `ua.StatusCode` into it, keeping today's rule that Uncertain and Bad both
  become `bad`.
- `Driver` and `Browser` interfaces; OPC UA moved behind `Driver`; the
  supervisor dispatches on protocol.
- Regenerate Go and Rust; migrate `deploy/rig-gateway-config.json` and the e2e
  fixtures to the new shape.

**Must fail when broken:** a source with two settings blocks; a source whose
block does not match its `protocol`; an MQTT filter matching `raw/#`; and —
promoted from the trial that found the generator defect — a Modbus config that
round-trips through the generated types **losing a field**. That last one is the
regression test for the whole constraint.

**Acceptance:** all 24 existing drills pass unchanged, with the OPC UA source
expressed in the new shape.

#### What changed while building it

Four decisions departed from the plan above, each for a reason worth keeping.

**`scale` and `offset` came off the Modbus tag.** The design gave them to the
tag, which is what every competing product does. But the modelling engine
already has a `Scale { factor, offset }` transform, and `raw/` is defined as
what the device reported. A value scaled in the gateway is stored scaled, and
the model's own scale transform would then scale it again — a wrong number with
nothing anywhere saying so. Scaling belongs to the model, once. Word order
stayed, because without it there is no number to scale.

**`WordsFor` returns 0 for a type it does not know, and `validateModbus`
refuses that.** The alternative — guessing one register — reads the low half of
a 32-bit value and returns it as the whole number. The zero is what makes a
type added to the schema and not to the driver a configuration error instead of
a plausible wrong reading.

**A protocol with no driver is refused whole, not skipped.** `driver.Registry`
is deliberately separate from the schema's protocol enum: the enum says what a
configuration may name, the registry says what the binary can do, and they come
apart for as long as it takes to write a driver. `supervisor.resolve` pairs
every source with its driver *before* starting any of them, so a configuration
naming `modbus_tcp` today is rolled back. Starting the OPC UA sources and
quietly skipping the Modbus one would report the revision applied while the
device it was deployed for went uncollected — and a source that was never
started reports no health, so nothing on the console would say so.

**An unencrypted OPC UA configuration without `GW_ALLOW_INSECURE` is refused
before the retry loop, not inside it.** It can never succeed, so retrying made
it indistinguishable from an unreachable server: the deploy sat out
`connectWait` and was reported failed with the real reason only in the log.

**What the tests could not catch, and now can.** The control service's
`address_of` and `tag_count` read a source's settings through the `protocol`
discriminator. Both had been written against an invented `settings` nesting and
returned nothing for a real source; the unit tests agreed with the bug because
they had invented the same shape. They now read
`schemas/examples/valid/gateway-config/*.json` directly and assert the
fixture the other tests use agrees with them — so a fixture drifting from the
contract fails that one test instead of hiding in all of them.

### I2 — Read API — **built**

`engine/crates/control/`. `GET /v1/overview` and `GET /v1/history`, bearer
token, no writes — the broker ACL grants the service no write at all, so it
could not publish a configuration change if it were asked to. The write grant
arrives with I6, with the audit that justifies it.

**Must fail when broken:** a tree value served without its age; a gateway
reported online whose health row is older than the staleness horizon; a
gateway running something other than its desired configuration not surfaced as
a mismatch.

**Second correction, also from running it.** The third rule originally read "a
source in `reported` but not `desired`, or the reverse". `config-reported.schema.json`
carries no source list at all — only `revision`, `status` and an optional
`error` — so that comparison is always "reported has none", and the first
implementation flagged every healthy gateway as collecting nothing. The unit
tests agreed with the bug, because their fixtures had invented a `reported`
document with sources in it; the live broker showed it in one request.

The rule is now built on `status`, which is the signal a revision comparison
cannot see: a gateway that *rejected* revision 5 reports revision 5, so the
numbers agree while it runs something else. The per-source comparison is kept
but inert, behind a check for a `sources` field, so the day I1 adds one a
partial apply becomes visible with no further change.

**If per-source mismatch is wanted sooner**, `config-reported` has to carry the
sources it actually brought up. That is a gateway change as well as a schema
change, so it belongs with I1, not here.

The same request exposed a second bug of the same kind: `address_of` read the
endpoint only from a nested `settings` object, which is the shape I1 will
introduce. `gateway-config.schema.json` puts `endpoint` on the source itself,
so every real source rendered with a blank address. Tests built on invented
shapes could not have caught either one, and `tests/rules.rs` now reads the
documents in `schemas/examples/valid/` directly.

### I3 — Read-only UI — **built**

`web/`. One page: the panel strip (sources, historian lag, when the page last
got an answer), the namespace tree, the tag schedule for the selected node, the
history panel for a selected tag, and the sources the data is collected from.
Freshness and the historian's lag are on the strip above every value, and the
origin banner says, in so many words, when what is on screen came from the
bundled fixture rather than a plant.

**Acceptance:** bring up the compose stack, open a browser, and see the demo rig
collecting — without reading a schema or running a query. This is the increment
that answers *show me*.

**The history panel is what finished it.** `GET /v1/history` was served by I2
and read by nothing, so the storage leg of the product — the whole reason the
historian exists — was invisible. Clicking a row opens the tag's window (5 min,
1 hour, 6 hours, 24 hours) under the schedule it was opened from.

**Two forms, because two kinds of data.** A measurement is a line; a state is a
band of segments. Drawing `running` as a line between 0 and 1 invites the reader
to see a slope where there is only a switch, and the moment a state changed is
the thing they came to find. Both carry a *Show table* view, which is the
accessible rendering and also the one that answers "what exactly was the value
at 16:41".

**State colours are not the console's signal colours.** Those are IEC 60073 —
green normal, amber warning, red fault — and `filling` is not a status, it is an
identity. A fault red standing for "the fourth state this tag happens to have"
tells a controls engineer something untrue at a glance. The band uses a separate
five-slot categorical palette, validated in both themes against this console's
own surfaces; light mode falls below 3:1 contrast, which obligates visible
labels, so every segment wide enough carries its state's name, the legend names
all of them, and the table carries every one.

**`Point.quality` is the word, not the stored code.** `GET /v1/history` was
serving the raw 0/1/2 while `/v1/overview` served `good`/`stale`/`bad`. That
would have had the console re-implement `Quality::from_code`, and a console
whose idea of "stale" drifted from the service's would put a green lamp on a
value the service had already given up on.

**The fixture's invented history uses the model's own state names.** The states
a band moves between come from the model's `enum_to_text` and `bit_to_state`
specs, lifted by `scripts/make-fixtures.mjs`. Inventing them would put words on
the screen that no model declares. With none declared the band holds the one
state showing now.

**The console now has tests.** `src/components/trend-shape.ts` and
`src/data/invent.ts` hold the panel's arithmetic with no React and no DOM;
`npm test` runs them on node's own runner with `--experimental-strip-types`, so
no test framework was added. 32 tests, 25 mutations, all caught — including the
one that printed `fillin` inside a segment too narrow for `filling`, which is
why a segment is labelled only when it can hold the whole word.

### I4 — Modbus TCP driver — **built**

Polling, register decoding per the tag's declared type and word order,
reconnect with the same backoff as OPC UA.

**Library due diligence is a task, not an assumption.** Maintenance status could
not be established from search for any Go Modbus library, so commit history and
open issues need reading directly before one is chosen. The protocol is simple
enough to implement if none holds up.

**Must fail when broken:** a `UInt32` spanning two registers decoded in the
wrong word order; a coil read as a holding register; a poll interval not
honoured; a disconnect not reported through `StateFunc`.

#### What was built

`gateway/internal/modbus/`, about 500 lines of protocol and 1,100 of test. The
protocol is hand-written and no library was audited, which is the escape hatch
above taken rather than the due diligence done — and the reason is the same
reason the due diligence was asked for. Almost everything that goes wrong with
Modbus returns a plausible wrong number rather than an error: a response
matched to the wrong request, a byte count one register short, a word order
guessed, a coil offset measured in bytes. Owning the framing is what makes
those cases reachable from a test, and each of them now is. A library would
have had to be read as closely as this was written to establish the same thing.

Four decisions worth recording:

**The address carried downstream is the tag's `name`, not its register
number.** The schema already says the name appears in the raw topic, and this
is why it has to: a model referring to `raw/gw/press1/tonnage` keeps working
when a device's register map is rearranged, which happens. A model referring to
register 100 does not.

**A refused range is split once, permanently.** Merging tags into as few
requests as the block size allows is what turns a hundred scattered tags into a
handful of reads, and reading the gaps costs nothing on the wire. But a device
with an unmapped hole inside a merged range refuses the whole request, and
losing every tag in the block would lose the ones it would happily serve. So on
an exception the block becomes its first tag's block and the rest are appended
to the plan, in the same poll pass. The cost is one refused request, once.

**An exception and a transport error mean opposite things.** An exception is
the device answering and refusing: reconnecting cannot help, only the tags in
that request are affected, and the source stays reported connected. A transport
error means the device is gone. They are different Go types here for that
reason.

**A device that goes away publishes nothing.** Not the last value again, not
the last value marked bad — nothing. The source is reported down through
`StateFunc` and the modelling engine is what marks its tags stale. A gateway
publishing a reading for a device it cannot reach is inventing data, and a
wrong number that keeps arriving is worse than no number because every consumer
downstream treats it as current. This is the one the design named and it has
the longest test in the package.

**Mutation tested:** 49 mutations across the framing, the decoder, the planner
and the driver; all caught. Two found dead code of mine rather than a missing
test — a branch in `single` that could not change its result, both removed.

### I5 — MQTT ingest driver — **built**

`gateway/internal/mqttin/`. A source whose protocol is `mqtt` subscribes to a
topic filter on a foreign broker and maps each message onto a tag.

Nearly free — we already run a broker and an MQTT client — and strategically out
of proportion to its cost: it onboards any device or third-party gateway that
already publishes MQTT (Kepware, HiveMQ Edge, a competitor's edge node, a
vendor's IoT module). A prospect can feed us without ripping anything out,
which makes it a wedge rather than a driver.

**Must fail when broken:** a filter that would match the gateway's own output
accepted; a JSON payload whose declared type disagrees with its value
published as good quality.

**The foreign topic is the address.** `Sample.Address` carries it verbatim, so
`raw.Topic` percent-encodes it into exactly one topic level and the historian
reverses it to name the tag — the same path an OPC UA node id or a Modbus
register takes. Letting the foreign topic's own slashes become topic levels
would have broken the reversal for every message.

**`type` lost its default, and `payload` now constrains it.** A defaulted
Double would have had the gateway decide what a foreign broker's messages are,
then publish every string payload as a null with quality bad and call the
configuration valid. So `type` is required for `json_value` and `json_pointer`,
must be absent or `String` for `raw_string`, and the pairing is enforced in
`contracts.ValidateSource` — the schema cannot express it without an
`if`/`then`, which is the generator defect this whole design is shaped around.

**A disagreement is published, not dropped.** A message whose JSON type
contradicts the declared type becomes a null with quality bad at the same
address and timestamp a good one would have had. Dropping it would make a
mis-declared tag look like a tag that stopped reporting, and those two need
different fixes.

**Integers are read with `json.Number` and `ParseInt` on the literal.** Through
a float64 a counter at 2^53+1 comes back one short, with no error anywhere —
the same failure the raw envelope's integer handling exists to prevent,
arriving one layer earlier. It also refuses `1.5` and `1e3` where an Int64 was
declared, rather than rounding a disagreement away.

**Connected is not the same as collecting.** The driver reports the source up
only once the broker has granted the subscription; a connection whose SUBSCRIBE
is refused stays down, because a green lamp on a source delivering no values is
the one state health exists to distinguish. It re-subscribes on every
connection, since clean start leaves the broker holding nothing for this client.

**Retained messages are collected**, stamped with the receive time. MQTT
carries no timestamp, and for a tag that changes rarely the broker's retained
value is the only value a new subscriber will see for a long time; the
alternative is a tag with no value at all. This is the one place where the
platform's wariness of "a dead retained value posing as live" is traded against
having a reading, and it is traded knowingly: staleness still comes from
gateway health, which is the statement that is actually about time.

**Tested against a real broker socket.** `fake_test.go` speaks MQTT 5 over TCP
with paho's own packet codec — CONNECT/CONNACK, SUBSCRIBE/SUBACK, server-side
PUBLISH, PINGREQ/PINGRESP — so refusing a subscription, sending a DISCONNECT
and dropping the socket without one are all testable, and none of them can be
tested against an interface the driver does not use.

### I6 — Control API

Already designed: `docs/superpowers/specs/2026-12-09-control-api-design.md`,
revised to the smaller shape. Draft/active model lifecycle, validated writes,
the gateway config write path, reachability warnings, a restart to adopt.

It validates against `gateway-config.schema.json`, which is why it comes after
I1 — building the write path twice is the one piece of rework genuinely worth
avoiding.

#### I6.1 — Model lifecycle and idempotent seeding — **built**

The write path needs somewhere to write. `models` gained `state`
(`draft`/`active`/`retired`), `created_at`, `activated_at` and `created_by`,
and `load_models` now returns only the active revisions — so storing a model
and running it became two different things, which is the whole of the draft
lifecycle.

**One active revision per line is a database guarantee, not a check.** A
partial unique index, `models_one_active_per_root ON models (root) WHERE state
= 'active'`, makes the collision unwritable. `root` is the line's identity: a
revision that changes its root changes every topic it publishes, so it *is* a
different line, and there is deliberately no second `line` column —
`model.schema.json` is `additionalProperties: false`, so one could not come
from the document and would only duplicate `root` under another name. The
engine's boot-time refusal of a topic collision stays where it is; the index
means it can no longer be reached by writing.

**Seeding is idempotent in the strong sense: it never takes a line back.**
Compose runs the engine with `--seed-dir` on *every* boot, and activating your
own revision of a line is done by writing it and restarting the engine to adopt
it. A seed that re-activated its fixture would violate the index on that very
restart, and a seed failure is fatal under `restart: unless-stopped` — so the
engine would crash-loop with the stored configuration unreachable. Instead
`seed_from_json` returns what it did: `AlreadyStored` (the revision exists, and
nothing is rewritten in any state, because a revision's meaning must not change
or every stored sample carrying it becomes unattributable), `Draft` (the line
already has an active revision someone chose) or `Active` (the line was
unclaimed). The engine logs the outcome at boot, because a fixture stored as a
draft reads like a failed seed otherwise.

**A database that predates `state` is migrated, not refused.** Such a database
can hold two models on one root — the engine stored the second and refused to
run it — and the index could never be created over that, so the engine would
never boot again. `ensure_schema` retires all but the lowest revision per root
*before* creating the index, which records what the engine was already doing
rather than changing which model runs, and warns when it fires.

**Two engines booting at once can both find a line unclaimed**, and the loser
hits the index. It retries once and settles for a draft rather than failing the
boot. Only a unique violation is retried: every other refusal is the seed
file's own problem and gets one attempt.

**The tests that could not fail, made able to.** Postgres is in the dev
container, so this increment's tests actually run rather than sitting
`#[ignore]`d. Thirteen mutations of the lifecycle were applied and all thirteen
caught, which took three new tests:

- The racing seeds are forced, not hoped for: an uncommitted active row is
  invisible to the seeder's `SELECT` but owns the index entry, so the seeder
  *must* read an unclaimed line and then block on its own `INSERT`. The test
  waits for it to be blocked — the proof the first pass really did lose —
  before committing the row it is blocked on.
- "Only a lost race is retried" is counted, not assumed: a trigger refuses the
  insert with a chosen SQLSTATE and counts attempts in a sequence, which
  `nextval` advances outside the transaction the refusal rolls back.
- The torn-read test was rewritten. Its old scenario — a revision's rows
  replaced under a reader — is no longer reachable by any path, since seeding
  skips an existing revision and the control API will refuse one. What *is*
  reachable is activation churn, so the test now flips which of two revisions
  holds a line while loading, and a load that mixes them is visible twice over:
  as two active revisions of one line, and as a rule pointing at an attribute
  the same load did not read.

`activated_at` is asserted null on a draft, because "activated" on something
that never ran is a lie no amount of UI can correct.

One find in passing: `make test-integration` was reporting success while
suites failed. Its recipe is one shell command built with backslash
continuations, and a comment line in the middle of it ends the continuation —
so `status=1` was being set in one shell and read in another. The comments now
sit above the target.

#### I6.2 — The raw topic encoding, in Rust — **built**

`engine/crates/topic`: `raw_topic`, `encode_node_id`, `decode_node_id`. The
control API has to compute an attribute's `raw_topic` from the
`(gateway, source, node_id)` a person picked in a form, and `router.rs` matches
`raw_topic` byte for byte — so an attribute escaped differently from the
gateway receives nothing, for ever, silently. Neither shipped fixture contains
a character that escapes, which is why §7 names this as one of the two places
an unfailable test is easiest to write by accident.

**The gateway owns the encoding, and the parity test is generated from it.**
`gateway/topic/vectorgen` writes `testdata/topic-vectors.json` from
`topic.EncodeNodeID` itself: the whole of ASCII twice over — alone, to pin
which bytes escape, and inside an identifier, to pin that position does not
matter — plus S7 ids carrying `/ + # %`, already-escaped text whose own `%`
must escape, multi-byte runes, a tab, DEL and NUL. A hand-written vector file
could agree with a wrong implementation; one derived from the publisher cannot.

Three guards, each proved able to fail:

- **Divergence** — `engine/crates/topic/tests/parity.rs` checks every vector,
  so changing the Rust encoder fails there. Sixteen mutations applied, all
  sixteen caught, including the one actually written by mistake first time:
  pushing each byte onto a `String` as a `char`, which re-encodes every
  multi-byte rune and turns `Außen` into mojibake while passing all 256 ASCII
  vectors.
- **A stale file** — `gateway/topic`'s own test holds the committed vectors to
  the Go encoder, so changing Go without `make gen` fails in Go, naming the
  command. (`topic` is now the third gateway package whose tests read outside
  its own tree, so `make test-go` re-runs it uncached with the other two.)
- **A vacuous pass** — the Rust test refuses a file holding fewer than 256
  encode vectors, because a path that resolved to nothing would otherwise be
  green.

`decode_node_id` differs from Go in one way, deliberately: Go's returns a
string that may hold arbitrary bytes and Rust's cannot, so a level decoding to
non-UTF-8 is refused rather than mangled. It is unreachable from anything
`encode_node_id` produced — only an escape can introduce a byte the input did
not have.

The anti-goal scan caught the first draft of the vectors using the rig's
`Conveyor.Speed`, which is exactly what it is for. The scan now also walks the
new crate, since its own comment says a new crate is where the demo line's
vocabulary leaks in.

#### I6.3 — Reachability — **built**

`modelling::reach::check(model, active, configs, writable) -> Vec<Finding>`,
beside `validate` rather than in the control API, so "the API accepted it" and
"the engine will run it" are answered by one piece of code — the same reason
`validate` is called and never reimplemented. It is one function run from two
places: on a model write against the stored gateway configurations, and on a
gateway-config write against the active models, which is how removing a tag an
active model depends on gets reported.

Seven findings. Six warn: the gateway has published no configuration; it has
published one addressed to a different `gateway_id`, which
`gateway/internal/config.Validate` refuses outright so the gateway is
collecting nothing at all; it has no such source; the source does not collect
that tag; the source's protocol is not one this build knows, so coverage
cannot be judged and silence would read as "fine"; and the root is outside
every prefix the broker's ACL lets the engine publish to. The seventh refuses:
a topic collision with another line's active model, because two models
publishing one topic corrupts data rather than merely producing none.

**Each protocol is asked in its own terms, and the comparison is made on the
finished topic.** OPC UA names a node id, Modbus names its tag's `name` (not
its register, so a register that moves keeps its topic), and MQTT ingest names
neither — it names a `topic_filter`, and its raw topics exist only once a
message arrives. So for ingest the check says the one thing it can say for
certain: a topic the filter cannot match will never be published. That needed
`topic::filter_matches`, MQTT 5 §4.7 including the rule that a leading
wildcard does not reach `$SYS`; ten mutations of it, all caught, against the
spec's own examples.

Comparing finished topics is the point of I6.2: a check that joined the config
string to the topic prefix would call a correctly percent-encoded S7 attribute
unreachable and an incorrectly encoded one fine — exactly backwards.

**The baseline is the shipped pair.** `testdata/models/rig.json` and
`deploy/rig-gateway-config.json` name the same sixteen points, so the check
returns nothing for them, and the test asserts that both sides are non-empty
and the same size first — a baseline that was already wrong would make every
other case here meaningless. The other cases perturb one of those two real
documents, or use the gateway-config examples under `schemas/examples/valid`,
rather than inventing both sides and agreeing with itself. The shipped
`water-treatment` fixture names a gateway that exists nowhere, which is why
this layer warns: refusing would make a document the repo ships undeployable.

Twelve mutations of the check, all caught, including "an empty prefix list
forbids every root" — no list configured means the question cannot be answered,
not that every root is forbidden, because warning on everything trains people
to ignore warnings.

#### I6.4 — The model write path — **built**

Two halves. `modelling::schema` gained the lifecycle operations — `lines`,
`load_model` (any state, in a `REPEATABLE READ, READ ONLY` snapshot),
`store_draft`, `activate`, `delete_draft` — and `control::write` is the HTTP
over them:

```
GET    /v1/lines                      every line, its revisions, which is active
GET    /v1/models/{revision}          the stored document, in the shape
                                      model.schema.json describes
POST   /v1/models                     201 {revision, state, warnings, refusals}
POST   /v1/models:validate            200 {valid, problems, warnings, refusals}
POST   /v1/models/{revision}/activate 200 {root, retired, already_active, warnings}
DELETE /v1/models/{revision}          204, drafts only
```

`write.rs` keeps every HTTP decision — the status a refusal is, what its body
says, how a finding is shaped on the wire — in pure functions, and calls
`modelling` for everything else. `tests/write_shapes.rs` tests those functions
with no database and no socket; `tests/write_http.rs` drives the real router
against a real Postgres, and reads the `models` table directly rather than
trusting the reply, because a handler that answered `201` while writing
nothing would pass any test that only read responses.

**Four calls this design left open, settled here:**

1. **A topic collision warns on a draft write and refuses at activation.**
   §6.4 said reachability warns and only a collision refuses, without saying
   at which call. A draft publishes nothing, and may exist precisely to fix
   the collision, so refusing it would block the repair. The refusals come
   back in the `201` regardless, so a console can show the activation that
   will be refused before anyone reaches for it.
2. **`:validate` answers `200` even for a document that will not parse**,
   with `valid: false` and the parse message as its one problem. An editor
   checking as someone types asked a question; "this is not a model yet" is
   the answer, not a failed request. Non-2xx there means the request was wrong
   about something other than the document. The same call reports the problems
   a POST would refuse with, and a test holds the two to the same list, so
   `:validate` is a preview of the write rather than a second opinion.
3. **An invalid model is `422`, not `400`.** The body parsed and what is wrong
   with it is semantic, which is the distinction that lets a console put each
   problem under the field it belongs to; a `400` means nothing could be read
   and there is nothing to show. Each problem is its own array element,
   because the error's own `Display` joins them with newlines and a problem
   may contain one.
4. **Activating a model that carries KPIs returns a `kpi_window_restarts`
   warning.** `engine_checkpoints` is keyed on the revision string, so a newly
   activated revision finds no checkpoint and its current window starts from
   empty. Per §6.6 the API states this rather than solving it — §8.1 holds the
   fix for when KPIs matter. The warning is on the activation, not the draft,
   because the draft is not where the discontinuity happens.

Database and encoding failures never reach the caller's body: those messages
name tables, columns and filesystem paths. The log takes the detail and the
caller is told only that something failed, which a test asserts by searching
the response for the strings the message contained.

**`--writable-root`** feeds the reachability check, because this service
cannot read the broker's ACL file. `deploy/docker-compose.yml` sets it to
`demo`, matching the engine's own ACL line. An empty list disables the check.

Twenty-nine mutations, all caught. They include every status mapping, a
collision that refuses the draft as well as the activation, an activation that
reports success without activating, a delete that always answers `204`, a
router with the token check removed, a `:validate` that calls every parseable
document valid, and warnings and refusals swapped. A run that reported the
reachability check against an empty active-model list — so no collision could
ever be found — is caught by the collision test, which is the one that matters
most, because that mutant looks like working code.

#### I6.5a — The gateway-configuration contract, in Rust — **built**

The control API refuses a configuration *before* publishing it. Without that,
a `PUT` would answer `202` and the gateway would answer `rejected` seconds
later on a topic the person who wrote it is not watching — §4's third
anti-goal. That means a second implementation of rules the gateway already
has, which is the thing this repository is most careful about.

**`contracts::shape::validate_document(doc) -> Result<GatewayConfig, Vec<String>>`**
is the whole acceptance path in the gateway's own order: the schema (embedded
with `include_str!`, because the API runs in a container with no checkout),
then the decode, then the hand-written rules. One call, because all three must
pass before a gateway will run a document. It is `config.Parse` in Rust, minus
the parts that depend on the gateway's own environment — `GW_ALLOW_INSECURE`
and whether a `password_env` is set are properties of the gateway's process,
not of the document, and the API cannot see them.

It is hand-written and sits beside the generated modules, mirroring
`source.go` beside `contracts.go`, so both halves of one contract are found in
one place in both languages. `make gen-rust` declares it in the generated
`lib.rs`.

**How the two are kept in step.** `testdata/gateway-config-vectors.json`, 194
cases generated by `make gen` from the Go path — 75 accepted, 37 refused by
the schema, 82 by the rules. The cases are perturbations of known-good
documents rather than hand-written verdicts: every protocol against every
combination of settings blocks (21), a sweep of topic filters, the payload /
pointer / type matrix, every Modbus area against every type (36), and each
type's own address-space boundary. Only `accepted` is compared: two languages
wording one refusal identically is not the contract, and pretending it is
would make every improved message a cross-language failure.

Three guards, each proved able to fail by planting the fault:

| | |
|---|---|
| Go rules change, vectors not regenerated | `TestCommittedVectorsMatchThisValidator` fails, naming `make gen` |
| Rules diverge after a regeneration | the Rust parity test fails, printing both verdicts and the document |
| Vector file emptied or truncated | three Rust tests and the Go test refuse a file under 150 cases |

**Twenty-five mutations, all caught — two only after the vectors were fixed,
and both were real holes in the generator rather than in the rules:**

1. *A 64-bit type is two registers wide.* The boundary addresses were
   `65535-words` and `65536-words`, which for a four-register type are both
   *valid* — the straddling pair is `65536-words` and `65537-words`. The
   generator now walks each width's own boundary, and the mutant dies.
2. *The schema layer is skipped.* Every vector was marshalled from a Go
   struct, so none could carry a misspelled field or a missing required one —
   and the decode refused everything the schema would have. The generator now
   also emits nine raw hand-written documents (a misspelled field, a missing
   revision, an empty sources list, a duplicated OPC UA node id, an unknown
   protocol), whose verdicts still come from the Go path.

Both are the same mistake: a vector file that cannot distinguish two
implementations proves they agree when it has not looked. That is the failure
mode a generated-vector guard has, and it is worth stating plainly here
because it is invisible while every test passes.

#### I6.5b — The gateway configuration endpoints — **built**

Onboarding a device stops being a hand-published MQTT message. Three
endpoints, one of which writes:

| | |
|---|---|
| `GET /v1/gateways` | every gateway the broker knows, with `desired`, `reported` and health kept apart |
| `GET /v1/gateways/{id}/config` | one gateway's retained desired document beside its last report, with `next_revision` and the mismatch detail |
| `PUT /v1/gateways/{id}/config` | publishes a document retained on `config/<id>/desired` |

**Retained MQTT is still authoritative, and the API does not pretend
otherwise.** `PUT` answers `202` with the revision it published, not `200` and
not "applied"; `"applied"` reads *"not yet: poll this gateway for the revision
it reports"*. The service publishes and then reads its own message back
through the same subscription every other client uses — the cache is filled by
the read, never by the write — so `GET` can say "desired 7, reported 6, last
report 40 s ago" instead of guessing. Holding the request open until a gateway
answered would turn a draining gateway into an API timeout and teach whoever
is watching that timeouts are normal. The two existing writers of that topic,
the `rig-config` compose service and the e2e suite, keep working untouched
because nothing here claims to own it.

**The order of the checks is the design.** Authorisation, then the JSON parse
(`400`), then `addressed_to` and `contracts::shape::validate_document`
together (`422`, with *every* problem, not the first), then the revision floor
(`409`), then the model warnings, and only then the publish (`503` if the
broker refuses). Nothing reaches the broker that a gateway would refuse,
because a published rejection is a `202` followed by silence on a topic nobody
is watching.

**The revision floor is the check that is easy to miss.** A gateway *silently
ignores* a desired revision at or below the one it is running and publishes no
report at all — that is the normal case on every reconnect, because the
message is retained (`gateway/internal/config/apply.go`). So a `PUT` of a
revision at or below either what the gateway reports running or what is
already retained as desired would be accepted, published, and then never
applied, with nothing anywhere saying so. `Floor::blocks` refuses it with
both halves of the reason and the next usable number. A gateway nobody has
heard from has no floor and the write is allowed: refusing there would make a
never-configured gateway impossible to configure, which is the first thing
onboarding does.

**`model_warnings` runs `reach::check` from the other side.** The model write
path checks one new model against the stored configurations; here one new
configuration is substituted into the cache and every active model is checked
against it. Dropping a tag an active model depends on is a warning rather than
a refusal — the model may be about to change too — but a warning naming the
model, the root and the attribute. Findings about *another* gateway, and the
two findings that belong to the model rather than to any gateway (an
unwritable root, a topic collision), are filtered out: telling whoever is
onboarding `gw1` that `gw2` is misconfigured sends them to a file they have
never seen.

The publisher is a trait (`control::publish::Publisher`) rather than a
`rumqttc` handle on `AppState`, so the decisions above are testable without
Mosquitto. A test that needs a broker to find out whether a `409` is returned
is a test that will be skipped. `NoPublisher` refuses rather than silently
succeeding, because a write path that accepted a configuration and dropped it
would be worse than one that was never wired up.

**Mosquitto's ACL grants `control` write on `config/+/desired` and nothing
else** — in particular not `config/+/reported`, so the service cannot forge a
gateway's answer to its own write.

**Thirty mutations, 27 caught.** Four needed new tests, and three of those
were real gaps:

1. *The published payload is rebuilt from the decoded document.* The test
   compared parsed JSON, so a re-serialisation passed. It now sends
   pretty-printed bytes and asserts the broker received those bytes, which is
   what protects a field the generated types do not model from being silently
   dropped on the way through.
2. *Findings about other gateways are reported too*, and *a model's own faults
   are blamed on the gateway.* Both survived because every test had one
   gateway and one model whose root was writable. A pure test of
   `model_warnings` now holds two models, one of them pointing at an
   unconfigured `gw2`, with the roots outside what the deployment may publish
   to.
3. *Only the first active model is checked* — the same one-model test, fixed
   by the same two-model fixture, with the warning coming from the second.

**The three that survive are the three lines inside `BrokerPublisher`**:
`QoS::AtLeastOnce`, `retain = true`, and turning the client's error into a
string. No in-process test can reach them — there is no broker in the test
environment, which is why the seam exists — and faking one would test the
fake. They are covered by the compose drill: bring the stack up, `PUT` a
configuration, then subscribe *after* publishing and see the message arrive,
which is the only thing that proves `retain`:

```
make stack-up
curl -sS -XPUT -H 'Authorization: Bearer $CONTROL_TOKEN' \
  -H 'content-type: application/json' --data-binary @config.json \
  localhost:8081/v1/gateways/gw1/config
mosquitto_sub -h localhost -p 1883 --cafile deploy/mosquitto/certs/ca.crt \
  -t 'config/gw1/desired' -C 1 -v
```

A fourth survivor was not a gap in the rules but in test isolation: two test
binaries share one database, and the warning test asserted the *total* number
of warnings, so any active model another test left behind broke it. It now
filters the reply to its own model, which is also what makes it correct when
the rig's own model is loaded.

#### I6.6 — The trail, the figures, and a readiness check that means something — **built**

Three things a write path needs before anyone depends on it, and one of them
was already there: the bearer token has guarded every write since I6.4. What
this increment adds is the record of what the token did, the figures that say
what is happening now, and a `/healthz` that can say no.

**The trail: `control_audit(id, at, actor, action, subject, document, outcome,
detail)`.** Appended by `modelling::schema::record`, and for the model
lifecycle *inside the operation's own transaction* -- `store_draft`,
`activate` and `delete_draft` take an `Audit` rather than a `created_by`
string, so a stored draft with no row for it, and a row describing a change
that rolled back, are both impossible by construction. A refusal has rolled
that transaction back, so the handler records it afterwards; a trail holding
only the writes that succeeded answers "what is configured" and not "what has
been attempted", and the second question is why anyone opens it.

`document` is the body exactly as submitted, which is the only reason the trail
can answer *what did we activate on the 14th* after the revision is retired or
the draft deleted. A body that is JSON is kept whether or not it is a model --
that is the attempt -- and one that is not JSON is dropped rather than stored
as a blob of somebody's mistyped YAML. A document too broken to name a
revision is recorded under `(no revision)` rather than not at all.

`outcome` separates **refused** (the caller's document or state was wrong) from
**failed** (we meant to make the change and could not: a query that failed, a
broker that would not take the publish). Read straight off the HTTP status, so
the two cannot disagree. Filed under one word, neither of the queries an
operator runs would work: *what is this token being refused?* and *what are we
failing to do?*

The gateway write path is the exception to "same transaction", because its
change is a retained MQTT message and not a row. Its `accepted` row is written
*after* the broker has taken the publish, so a row saying accepted is never
stronger than what happened; the opposite gap -- a publish that succeeded and a
row that did not -- is what `control_audit_write_failures_total` is for.

**The figures.** `control::metrics` declares its own table with the engine's
`figures!` macro, which this increment exported along with the Prometheus
rendering, so the two services share the shape and the text format and share
no figures. Six counters -- writes accepted, refused and failed, unauthorised
requests, reachability warnings reported, audit rows that could not be written
-- and three gauges read at scrape time rather than tracked: drafts
outstanding (a query), gateways behind and gateways silent (the retained
cache). A gauge every write path has to remember to adjust is a gauge that
drifts, and "behind" moves without anybody writing: a gateway that reconnects
and applies an hour-old configuration fixes it by itself. *Behind* and
*silent* are counted apart, because a fleet of dead gateways must not read as
a fleet of slow ones.

**`/healthz` can now say no.** Ready requires that Postgres answers `SELECT 1`
*and* that the broker connection is up, as the event loop last reported it.
The database is probed rather than assumed: `tokio_postgres` hands back a
client whose connection task has died exactly as readily as a live one, so
holding a client says nothing -- which is the historian's failure, in this
repository's own history. The probe is bounded, and a probe that does not
answer in time is not a healthy database. The link starts *down*: a service
that has not connected yet is not ready, and starting optimistic would report
ready before anything was subscribed. Compose's healthcheck now acts on the
503, like the historian's.

Both `/healthz` and `/metrics` stay unauthenticated, as everywhere else in this
stack, which is only defensible while they carry counts and verdicts. A test
holds them to it: neither body may contain a gateway id, a source id, a root, a
protocol or the token.

**Thirty-five mutations, all caught.** Three needed new tests, and all three
were the same kind of hole -- an assertion that could not tell two things
apart:

1. *Warnings are counted one per request.* Nothing asserted how far the figure
   moved, so counting a request rather than its findings passed. A write with
   two unreachable attributes now has to move it by two.
2. *Every model counts as a draft.* The gauge was asserted as a before-and-
   after delta, and writing two drafts moves the count of *all* models by two
   as well. Activating one of them now has to take it out of the gauge.
3. *A collision refusal records nothing.* The one refusal with no `ModelError`
   behind it, so the only one whose row the handler has to remember by itself
   -- and the only refusal no test had looked for a row for.

Four more mutants that first appeared to survive were bad mutants rather than
gaps: `let _ = record(...)` keeps the trailing `.await`, so the row was still
written. A mutant that does nothing proves nothing, and a battery that counts
it as a survivor sends you looking for a hole that is not there.

#### I6.7 — The engine says which revisions it is actually running — **built**

The last piece of I6, and the one that keeps the model half honest. Activating
a revision writes a row; it does not start anything. The engine adopts models
once, in `service::boot`, and this API cannot restart it -- so from I6.4 until
now `GET /v1/lines` could call a revision active for as long as the engine's
process lived while the previous one did all the work, with nothing in the
product able to contradict it. The gateway half never had this problem: it has
`config/<gw>/desired` against `config/<gw>/reported`, and *behind* is a number
anyone can see. The asymmetry was indefensible, which is why this is in I6 and
not in *Later*.

**The engine publishes what it loaded.** `health.schema.json` gains
`revisions`, a unique array of non-empty strings, and
`broker::health_payload` fills it from `Router::revisions()` on every
`_meta/modelling/health` report. Two properties of that field are the whole
design and both are tested:

- **Absent is not empty.** An engine that loaded nothing publishes `[]`, which
  is an answer. A message with no list at all is a service that does not answer
  the question -- a gateway, or an engine older than this field -- and the two
  must not collapse, because "running nothing" sends an operator to the engine
  and "we have not heard" sends them to the broker.
- **The last will carries no list.** The will and the live report share one
  retained topic, so a list in the will would outlive the process and go on
  naming models that nothing is running. `health_payload` takes
  `Option<&[String]>` and the will passes `None`; `control::engine::Loaded::of`
  reads `status` first and believes a list only while it says `online`. Either
  rule alone would leave the hole open, so both exist and a test pins each.

**`GET /v1/lines` reports configured and running side by side.** Each line
gains `running` (the revisions of *this* line the engine reports -- a list,
because the engine's list is flat and this API is the only thing that knows
which root a revision belongs to) and `in_step`. Both are `null`, never empty,
when the engine has not said, and the reply's new `engine` block carries `why`:
`control::engine` distinguishes silent, offline, no list and an unreadable
list, and serves the reason rather than a guess. A line with no active revision
and nothing running is *in step*: that is a retired line both sides agree on.

`engine.unaccounted` names revisions the engine runs that no stored line claims
at all -- a model deleted from the database while the engine still publishes it
to the tree, which is the one direction a per-line answer cannot show. A
revision a line holds as a draft or as retired is **accounted for**: the engine
running a retired revision is the ordinary out-of-step case, which `running`
and `in_step` already describe, and naming it twice would send somebody looking
for a model that is right there.

**Two gauges, read at scrape time.** `control_lines_out_of_step` counts lines
configured one way and running another; `control_engine_reporting` is 1 while
the engine's health carries a readable list. Lines whose running set is unknown
are *not* counted as disagreements -- nothing is known to disagree -- which is
exactly why the second gauge exists: alerting on the first alone would be
silent for an engine that had stopped answering.

**Thirty-four mutations, all caught.** One needed a new test: *only active
revisions count as stored*, in `unaccounted`. Treating a line's retired and
draft revisions as unknown would report the ordinary behind-the-database case
twice, and no test distinguished "no line has this revision" from "no line has
it active" until one loaded a retired revision and demanded it not be listed.

What stays unreachable in-process, as in I6.5b: the publish itself. There is no
broker in the container, so the retained flag and QoS on the health message are
covered by the compose drill (`make stack-up`, then
`mosquitto_sub -t '_meta/modelling/health' -F '%r %p'` must show `1` and a
`revisions` list, and killing the engine must leave an `offline` message with
no list), not by a unit test.

### I7 — Onboarding UI, with discovery

The workflow the rest exists to serve: point the platform at a device, see what
it offers, pick tags, give them addresses and units, activate.

**Discovery degrades per protocol, and the UI says which it is doing:**

| Protocol | Discovery |
| --- | --- |
| OPC UA | Address-space browse, via `Browser`. Typing node ids by hand is the step that makes onboarding feel like programming. |
| MQTT ingest | Subscribe to the filter and list the topics actually seen, with a sample payload each. Discovery by observation. |
| Modbus TCP | **None.** Manual entry of area, address and type. Probing a register range blind reads arbitrary memory on a live PLC; it is not worth the risk for a worse answer than the device's own manual. The form says so rather than offering a scan that might disturb equipment. |

**This is the increment at which the intent's four verbs — onboard, collect,
store, see — are all true through a UI.**

I7 is four sub-increments. The split follows the one thing the console cannot
do at all today — send an authenticated write — and then adds the three
workflows in the order a person meets them.

#### I7.1 — The token, the client, and the lines view

Nothing in the console writes, and the reason is not the forms: it is that the
browser has no way to authenticate. The dev proxy in `vite.config.ts` injects
the bearer token and its comment defers the production answer to I6. I6 shipped
and deliberately did not bring sessions: one shared token, one actor in the
trail. So the answer is now due, and it is this:

**The console asks for the token and keeps it in `sessionStorage`.** There is
nobody to sign in as, so "signing in" is pasting the shared token, and the gate
says exactly that rather than dressing it up as a login. `sessionStorage` and
not `localStorage`: it dies with the tab, which is the weakest promise that is
still true. The token is never compiled into the bundle. The dev proxy stops
injecting the header, so development and production take the same path and the
authenticated path is the one that gets exercised.

What this is not: a sign-in. Per-user identity, revocation and a trail that
names a person rather than a token are still ahead, and `control_audit`'s
`actor` column already takes a user id unchanged for when they arrive.

**One client module**, `src/data/client.ts`, is the only thing that talks to
the API. It attaches the token, and it turns a reply into a discriminated
result read from the API's own shapes -- `error`, `problems`, `warnings`,
`next_revision` -- so a form renders a refusal rather than "request failed". A
401 clears the stored token and raises the gate: a token that stopped working
and a token that was never given are the same thing to a person.

**And the lines view**, because I6.7 published configured-against-running and
nothing displays it. It is the cheapest proof that the authenticated read path
works end to end, and it is the screen an operator needs before they trust an
activation button.

The console's test runner is `node --test` over `.ts` files with no DOM, which
is a constraint worth keeping: decisions go in plain modules with tests and the
`.tsx` stays thin, exactly as the HTTP handlers stay thin over `overview`,
`gateways` and `engine`.

#### I7.2 — Gateway onboarding

A form that writes `config/<gw>/desired` through `PUT /v1/gateways/{id}/config`:
gateway id, the revision taken from `next_revision` rather than typed, sources
with the fields their protocol actually has, and tags. Every refusal the
endpoint can give is a thing the form shows in place: 422 with `problems`, 409
with the revision floor and what is running, 503 when the broker would not take
it and nothing changed.

The shape rules are already generated into `web/src/types/gateway-config.d.ts`;
what is not generated is "exactly one protocol object, matching the
discriminator", which `contracts::shape` enforces in Rust. The form enforces it
by construction -- one protocol, one set of fields -- and the API remains the
authority.

*As built.* Two things turned out differently from this sketch.

The 422's `problems` **carry no paths**: `jsonschema`'s `ValidationError`
renders as `"endpoint" is a required property` with nothing saying which
source it belongs to, so a form that only showed them in place could not. The
schema's own constraints are therefore restated in `lib/gatewayDraft.ts` as
field problems -- ids, URL schemes, numeric bounds, the Modbus address span --
and the API's sentences are shown as it wrote them for what only it knows: a
topic filter that could match `raw/`, the revision floor, the reachability
warnings on an accepted publish. More of the API's refusals than planned are
prevented rather than displayed, because the pairings it checks (bit area to
`bool`, `word_order` to a multi-word type, `pointer` to `json_pointer`,
`type` to a JSON payload) are all expressible as what the form offers.

The 503 **did not exist**. `PUT .../config` answered 202 with the broker down,
because `AsyncClient::publish` queues the request and returns `Ok` regardless.
`BrokerPublisher` now refuses when the link is down and otherwise confirms by
reading its own retained document back off the subscription; see the I7.2
section of `docs/handoff-2026-12-10.md`.

#### I7.3 — Discovery

The gateway holds the device connection, so the control API cannot browse
anything by itself. This needs a request/response channel: `discover/<gw>/request`
and `discover/<gw>/response` with a correlation id, a new `discovery.schema.json`,
and `POST /v1/gateways/{id}/discover` that publishes and waits with a bounded
timeout. Per the table above: OPC UA browses its address space, MQTT ingest
lists the topics it has actually seen with a sample payload each, and Modbus
answers with a refusal the form shows as the reason it does -- probing a
register range blind reads arbitrary memory on a live PLC.

A timeout is an answer here, not an error: a gateway that is offline cannot
browse, and the form says so and falls back to manual entry.

*As built.* Four things turned out differently from this sketch.

**Two schemas, not one.** `discovery.schema.json` would have had to describe a
request and an answer in one document, and they share no field but the
addressing. `discovery-request.schema.json` and
`discovery-response.schema.json` are separate, and the request carries a
**connection**, not a source: `gateway-config.schema.json#/$defs/source`
requires `opcua.tags` with `minItems: 1`, so a device nobody has chosen tags on
yet -- the only device worth browsing -- cannot be expressed as one. The two
spellings of an OPC UA connection are held together by a reflection parity test
(`TestTheTwoSpellingsOfAnOpcuaConnectionAgree`) rather than a `$ref`, because
`cargo typify` panics outright on an external reference:
`external references are not supported`.

**`nodes` is required, and that is load-bearing.** An *optional array*
serialises identically whether it is empty or absent -- `go-jsonschema` emits
`omitempty`, `cargo typify` emits `skip_serializing_if = "Vec::is_empty"` --
so the rule "nodes is present when status is `ok`" would have been broken by a
gateway's own correct message about an empty folder. This is the third
generation defect this repository has had to design around, and it is now a
working agreement in `CLAUDE.md`.

**One `nodes` array for every protocol**, which is the open question at the
end of this document ("How `Node` is shaped for `Browser` ... should not make
MQTT's observed-topics case awkward") answered: adding optional `sample` and
`seen` to a found node makes an observed topic the same shape as a browsed
variable, so the console draws one table with two extra columns rather than
two panels.

**Three nested bounds**, so that the innermost party who can explain a cut-off
is the one that fires: the MQTT observation window is capped at 15s by the
schema, the gateway's own budget is 20s, and the control API waits 25s. A
timeout is `504` with `"answered": false` and a sentence saying the tags can
still be entered by hand.

Also found and fixed along the way: the historian subscribes to `#`, so
without `discover/` in its ignore list it counted one malformed-UNS-envelope
decode error per browse.

#### I7.4 — From chosen tags to a running model

The selected tags become a model document -- paths, units, kinds -- posted as a
draft, validated, shown with its reachability warnings, and activated. The
lifecycle endpoints exist and are tested; what is missing is the editor over
them and the screen that shows a draft against the revision it would replace.

*As built.* Four pieces, three of them plain modules with tests because the web
runner has no DOM:

- `web/src/lib/rawTopic.ts` is the **third** implementation of the gateway's
  topic encoding, after Go and Rust, and like the Rust one it is held to
  `testdata/topic-vectors.json` -- all 276 encode vectors -- rather than to a
  reading of the rule. It walks UTF-8 *bytes*, not characters, which is what
  the vectors catch. On top of it, `collectedTags` turns a gateway's retained
  configuration into the tags a model could address: a node id for OPC UA, a
  tag *name* for Modbus, the foreign topic for MQTT ingest. A source
  subscribed to a wildcard filter yields nothing, deliberately -- it publishes
  whatever arrives and no configuration can enumerate it, so the editor says
  so in those words and points at the Gateways tab.
- `web/src/lib/modelDraft.ts` holds every rule the screen enforces, restated
  from `modelling::model::validate`: unique ids and paths, the
  `<root>/<asset>/state/<name>` shape, `raw/<gateway>/<source>/` prefixes, and
  the per-kind constraints on transforms. It also holds `suggestPath` (a guess
  at what the plant calls a thing, always editable) and `diff`, which compares
  a draft against the revision it was copied from **by path, not by id**,
  because a renumbered id publishes to the same topic.
- `web/src/data/verdict.ts` reads what the API said. It exists because the
  three replies that carry findings -- validate's 200, create's 201 and
  activate's **409** -- all spell them `warnings` and `refusals`, and reading
  the wrong key is silent: the screen shows an empty list and reads as
  "nothing to report" on the one reply that refused. That bug was written and
  then caught by driving the editor against a stub shaped like `write.rs`.
- `web/src/components/ModelForm.tsx` draws it, in the Lines tab. Three buttons
  in one order -- **Check** asks without writing, **Save draft** writes
  something that publishes nothing, **Activate** starts values flowing -- and
  activate appears only once a draft is stored and is disabled while any
  refusal stands, because the API can refuse on grounds no editor can check.
  Editing an existing line opens a *copy* with a blank revision: two revisions
  publishing to one topic is what the engine refuses at boot, so the editor
  never offers to overwrite one in place.

The editor carries `rules`, `kpis`, `shifts` and `sealing_fallback_s` through
untouched. Saving a model from this screen must not delete a line's event
rules because the screen cannot draw them.

## What is left to the builder

- Endpoint paths, payload shapes and pagination for the read API.
- Template structure, page layout and htmx swap granularity.
- Which Go Modbus library, after the due diligence in I4 — or the decision to
  write it.
- How `Node` is shaped for `Browser`, which only has to serve OPC UA at first
  but should not make MQTT's observed-topics case awkward. *Settled in I7.3:
  one array of found nodes for every protocol, with optional `sample` and
  `seen`.*
- Whether I4 and I5 swap order. I5 is cheaper and I4 proves more of the seam;
  either first is defensible.

## Recorded elsewhere, not forgotten

`docs/roadmap.md`'s *Later* section still holds the items this programme does
not touch: standards-based models (OPC Companion Specs, CESMII, AAS — probably
the most commercially load-bearing thing on the list and not costed),
warehouse egress, EtherNet/IP, OPC UA server certificate trust (ADR 0003),
fleet management, and the two recorded defects in the KPI layer (ADR 0004 and
the unbounded `WindowAccum.events` accumulator). None blocks anything above.
