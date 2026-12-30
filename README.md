# UNS platform

OPC UA tags off a PLC, into MQTT as a unified namespace, into TimescaleDB as
history. This repository holds Plan 1 — the contracts, the gateway, the
historian, the stack they run in, and the failure drills that say whether any
of it survives contact with a bad day — and Plan 2, the modelling engine.

What is here now collects over three protocols, publishes, stores, and turns
raw tags into the UNS tree of states and events. Since I6 and I7 the control
API serves lines and devices over HTTP, and the console writes both: neither a device nor a line is a JSON file any more.
`CLAUDE.md` states what remains open against the intent — chiefly the number
of protocols, and the absence of standards-based models.

New to the project? `docs/what-this-is.md` explains what it does and what
every term means, without assuming any of the vocabulary this file uses.
`CLAUDE.md` states what the project is for, and
`docs/strategy/2026-12-21-platform-parity.md` is the current order of work.

## Installing it

Needs Docker 26 or later with Compose, and nothing else.

```bash
docker compose -f deploy/compose.yml up -d --wait
```

The first start builds the images, which takes several minutes. Then open
<http://localhost:8088> and create the administrator. **Whoever opens a new
install first becomes its administrator**, so do that before anyone else can
reach the machine. The platform starts empty, and healthy.

- **Collecting from a device.** Under **Devices**, choose **Add a device** and
  say what kind it is, where it is and what to collect. Then turn its signals
  into a line under **Lines**. Values arrive in the **Data Catalog** within
  seconds; nothing is restarted.
- **Sending data to another system.** Under **Integrations**, choose **Send data
  somewhere**: a web address (webhook), a PostgreSQL database or another MQTT
  broker, and which part of the catalog goes there. While the other system is
  away its values wait on disk, and the page says for how long and why. What
  the other system receives is below.
- **Alarms.** Under **Alarms**, say what is wrong on a tag: a value past a limit,
  something that is on or off, a bit, or a code from a list you paste. A device
  that loses its connection for a minute is an alarm by itself. **Notifications**
  sends them by email, to Slack or Teams, to a web address or to another broker.
  Email goes through a mail server you already have.
- **Copying a setup to another install.** **Admin**, **Export and import**
  gives the devices, lines, integrations and alarm rules as one file, without
  any password. Importing it shows what is new and what differs, brings in what
  you tick, and deletes nothing. Lines arrive as drafts.
- **Backup.** **Admin**, **Backup** makes one file of the whole install, device
  passwords, people and the audit trail included, encrypted with a passphrase
  that nobody can reset. To restore it, start an empty install with the same
  `SITE` and choose **Restore from a backup** on its first screen. The stored
  values are not in it: for those, stop the install and copy both volumes named
  below.
- **An OPC UA server or MQTT broker without encryption** is refused, and many
  older ones offer none, until somebody chooses **Not encrypted** for that device. The
  audit trail keeps who did. Modbus TCP has no encryption to ask for, so it is
  always accepted and its readings always cross the network in the clear.
- **Choices**: the site name, the port and a few more are in
  `deploy/.env.example`. Copy it to `deploy/.env`. If a start then says that
  `init` did not complete, `docker compose -f deploy/compose.yml logs init` says
  which choice it refused. Choose `SITE` before drawing
  a model: it is the first level of the tree, and every model's root starts
  with it.
- **Charts over history**: put `COMPOSE_PROFILES=grafana` in `deploy/.env` and
  run the start command again for Grafana on port 3000. The password for `admin` is in its container:
  `docker compose -f deploy/compose.yml exec grafana cat /secrets/admin-password`.
- **Scripts** sign in with an API token from **Admin**. The install also has a
  bootstrap token with administrator rights, for when nobody can sign in:
  `docker compose -f deploy/compose.yml exec control cat /secrets/bootstrap-token`.

Certificates and passwords are made on the first start and kept in the
`uns-platform_state` volume; there are no defaults to change. Back it up together
with `uns-platform_timescale-data`: the database cannot be opened without it.

| | |
| --- | --- |
| Stop, keeping everything | `docker compose -f deploy/compose.yml --profile grafana down` |
| Upgrade | `git pull`, then `docker compose -f deploy/compose.yml up -d --build --wait` |
| Delete it **and all its data** | `docker compose -f deploy/compose.yml --profile grafana down -v` |

`--profile grafana` is there so that Grafana, if you ever started it, goes too.
`make up` and `make down` are the same commands, for a machine with `make`. The
console is served over plain http: put it behind something that does HTTPS, and
set `CONTROL_SECURE_COOKIES=true`, before people sign in across a network.

### What another system receives

Every value under the chosen folder, starting with the current one of each tag.
Events are not sent. Alarms are sent separately, as below.

| To | As |
| --- | --- |
| A webhook | A `POST` with a JSON list, by default `[{"path", "value", "ts", "quality"}, …]`. Any 2xx answer means it was received. |
| PostgreSQL | One row per value in `uns_values` (`topic`, `ts`, `seq`, `number`, `text`, `quality`, `unit`), a table that is made when it is not there. |
| MQTT | One message per value on the same topic, with a prefix in front if you give one. |

A value can arrive twice after an interruption. None goes missing until 1 GB is
waiting for one route; then the oldest make way, and the page counts them. `topic`, `ts` and `seq` together tell a repeat from a new value.
PostgreSQL does that by itself; a webhook or a broker gets `seq` when the route
sends **the platform's own message**, under Advanced. That message also has
`gw_ts`, when the platform read the value; `ts` is the device's own time.

An alarm is sent when it begins and, unless that is turned off, when it is over.
People get a mail or a message in words. A webhook gets a list of the messages
[`alarm-notice.schema.json`](schemas/alarm-notice.schema.json) describes, and a
broker gets them one by one on `_alarm/notice`. `id` and `state` together tell
a repeat from a new one. Alarms that come together are sent together. An alarm
that was over before the platform heard of it is in the history and is not sent.

## Layout

| Path | What it is |
| --- | --- |
| `schemas/` | The contracts. Edited by hand. The six message schemas generate the Go and Rust types; `model.schema.json` does not, and says why. |
| `gateway/` | Go. Two programs: `gateway` reads devices, buffers to disk and publishes to MQTT; `egress` sends part of the tree to other systems. |
| `engine/crates/historian/` | Rust. Subscribes to the tree, writes to TimescaleDB. |
| `engine/crates/modelling/` | Rust. The modelling engine: raw tags in, the ISA-95 tree of states and events out. It can also compute KPIs over shift windows; no shipped fixture configures any, and `CLAUDE.md` says why. |
| `engine/crates/alarms/` | Rust. Follows the tree and every service's health, and stores what is wrong by the rules people made. |
| `engine/crates/control/` | Rust. The API the console calls. Reads the plant, and writes lines and connections behind a sign-in or a token, with every write recorded in `control_audit`. **Admin → API** in the console lists what it offers. Has its own README. |
| `engine/crates/opcua-testserver/` | Rust. A scripted OPC UA server, so a drill reproduces. |
| `e2e/` | The drills. A separate Go module, behind the `e2e` build tag. |
| `web/` | React. The console: the screen a person sees the platform in, and configures it from. It says so when the read API is not answering. Has its own README. |
| `deploy/` | The product (`compose.yml`), the test stack on top of it (`compose.test.yml`), broker config, database schema, first-start setup (`init/`), images. |
| `docs/decisions/` | ADRs. Read these before changing what they decide. |
| `docs/plan-1-rulings.md` | Every smaller judgement call, with what it costs if it is wrong. |
| `testdata/scenarios/` | What the test server plays. |
| `testdata/models/` | The two seeded models, and a README on their conventions. |

## Developing: the test stack

The product with test servers and a demo line on top, fixed passwords, and
every service's port published for the tests. It is for a developer's machine,
never for a plant. It uses port 8088 too, so stop one before starting the other
(or give the product another `UNS_PORT`); their data is separate.

Needs Docker, Go 1.26+, a Rust toolchain, Node 20+, and `cargo-typify`
(`make tools`).

```bash
make stack-up
```

That issues the certificates, builds the images and waits for every
container to report healthy. It takes a few minutes the first time, most of it
Rust. `make stack-down` removes the containers and their volumes.

These images package binaries built on the host rather than compiling inside the
container, because the build sandbox gives containers no route to crates.io.
`make stack-up` runs those builds for you. The product's images, under
`deploy/release/`, compile inside Docker; `make images` builds them.

## Opening the console

`make stack-up` serves the console on <http://localhost:8088>. The first visit
to a fresh install creates the administrator — whoever opens it first, as with
MaestroHub — and from then on people sign in with an email and a password.
An administrator adds people under **Admin** with one of three roles: *admin*
(everything), *editor* (devices and models), *viewer* (read only). The console
hides what a role cannot do and the API refuses it regardless.

`CONTROL_API_TOKEN` (`local-development-token` in the test stack, generated in
an install) is still accepted as a bearer token with administrator rights, for scripts, the e2e suite and
break-glass; the audit trail names it `token:bootstrap`. Integrations get their
own tokens, with a role each, under **Admin → API tokens**.

Devices are added under **Devices**, lines edited under **Lines**, and the values
are in the **Data Catalog**. **Live Data** draws up to eight tags of a line over
time, from `/v1/history/chart`: at most a few hundred points however long the
time is, each with the lowest and highest reading behind it.

nginx serves the built bundle and proxies `/v1` to the control API on the same
origin, so the console calls its API exactly as it does under `npm run dev`.
The image is built from a copy of `web/` in `build/web`, never from `web/`
itself, so `make stack-up` leaves a developer's `node_modules` alone — see
`web-image` in the `Makefile`. `npm run dev` in `web/` is still the way to work
on the console.

## Seeing it on a dashboard

`make stack-up` also brings up Grafana on <http://localhost:3000>. Reading is
anonymous, so there is no login in front of the demo; editing needs
`admin`/`admin`. One dashboard is provisioned, **UNS line**.

It reads TimescaleDB, not MQTT: the dashboard is the *history* the historian
stored, which is why a panel can show a value that was corrected after the
fact. The `$root` variable at the top picks which model's subtree to draw, so
the dashboard is not specific to the rig — any model that publishes
`<root>/<asset>/state/*` appears in the list.

What feeds it, end to end:

| Container | What it does |
| --- | --- |
| `testserver-rig` | Serves `testdata/scenarios/rig.json` over OPC UA: a 12-minute loop of 60 cycles, 7 rejects and 3 transport stops across 16 tags. |
| `rig-config` | Publishes `config/gw_lab_1/desired` retained, once, from `deploy/rig-gateway-config.json`. |
| `gateway-lab` | Picks that up and publishes the 16 tags to `raw/gw_lab_1/rig_plc/<node-id>`. |
| `modelling` | Maps them onto `demo/lab/assembly/line1/...` using `testdata/models/rig.json`. |
| `historian` | Stores both the raw topics and the UNS tree. |

Every panel fills within a few seconds. States are published as their readings
are derived and events as their rules fire, so nothing on this dashboard waits
on a window boundary.

There are no KPI panels, because neither shipped fixture configures a KPI. The
engine can compute six kinds over shift windows and the code is still there,
dormant; `CLAUDE.md` says why that is surplus to what this platform is for, and
`testdata/models-kpi/` holds the KPI-bearing versions of both fixtures for when
that code is the thing under test.

`make e2e` stops `gateway-lab` and `testserver-rig` first and starts them
again afterwards. The modelling tests drive `raw/gw_lab_1/rig_plc/#` with
readings of their own, which is the same place the demo gateway publishes —
one rig model, and a model names the gateway that feeds it. The suite also
wipes `demo/lab/%` as it cleans up, so the dashboard is blank for a few minutes
after a run while the scenario loops round again.

Two things in the logs that are not faults:

- `modelling` logs `raw topics mapped to no attribute`. The default stack also
  runs `gateway` against `testserver` for the end-to-end tests, and no seeded
  model maps those tags. The counter is there so an unmapped tag is visible
  rather than silent.
- **Corrected values** on the dashboard is empty. A row appears only when the
  engine republished a value for a moment it had already published — a backfill
  after an outage. Nothing to correct is the normal state.

## Seeing it in the console

```bash
npm ci --prefix web
npm run --prefix web dev
```

`http://localhost:5173`. With the stack up it reads the live plant through the
control API on `:9105`; with nothing else running it falls back to a fixture
built from this repository's own `testdata/models/` and says so in a banner on
the page.

It asks you to sign in, as the served console does. The
console configures a gateway on any of the three protocols, browses a device
to discover what it offers, and drafts, checks, saves and activates a line's
model. `web/README.md` has the rest.

The API it calls is `engine/crates/control/`. Every value it serves carries its
age, and the historian's lag is served beside them, because these are *newest
stored* values rather than live ones:

```bash
curl -sH "Authorization: Bearer local-development-token" \
  http://localhost:9105/v1/overview | jq '.freshness, .readings[0]'
```


## Running the tests

```bash
make test-install
```

Installs the product from nothing, beside whatever else is running, and checks
that it is empty, healthy, asks for an administrator, configures its gateway
and survives a restart. Then it removes it. Needs Docker and Go.

```bash
make test
```

Unit tests and vet for both languages, with no stack required. This is what CI
gates on, plus formatting.

```bash
make e2e
```

The drills, against a running stack: broker outage, network cut, historian
outage, SIGKILL of the gateway, backlog catch-up, two minutes of sustained
1,000 changes/s, and the pipeline and stack checks. About twenty minutes.
Narrow it with `make e2e RUN=TestBrokerOutageLosesNothing`. It stops the demo
line while it runs; see "Seeing it on a dashboard". The five tests of
the modelling engine are selected together by `make e2e RUN=Modelling`: they
share that prefix on purpose, because a name outside the regex would silently
not run.

```bash
make test-integration
```

The tests that need a real OPC UA server and a real broker but not the whole
pipeline: OPC UA reconnect, secure session, the 12,000 msg/s publisher gate,
and the historian's store tests. It stops the historian for the duration,
because the historian writing to the same Postgres on the same CPU cost the
throughput gate a quarter of its headroom.

### The long drill

The one-hour broker outage is not in CI — it takes about 65 minutes:

```bash
E2E_OUTAGE=3600s go test -C e2e -tags e2e -count=1 -v -timeout 108m -run TestBrokerOutageLosesNothing ./...
```

Last measured: 3,613,156 messages buffered and recovered, sequence numbers
30,881 to 3,644,036 contiguous, no duplicates.

## The modelling engine

`engine/crates/modelling` subscribes to `raw/#` and to every gateway's
`_meta/<gw>/health` and `_meta/<gw>/metrics`, and publishes the modelled tree:

| Topic | What | Retained |
| --- | --- | --- |
| `<root>/…/state/<attribute>` | A raw tag, transformed, with its unit | yes |
| `<root>/events/<event>` | One thing that happened: an edge, a crossing, a counter step | no |
| `<root>/…/kpi/<kpi>` | A KPI for a shift, stamped with the shift's end — only where a model configures one, and no shipped fixture does | the newest shift's |

It subscribes in parallel with the historian, not behind it, so a slow database
cannot stall the tree; the historian stores the tree beside the raw data.
Everything it publishes carries `source` (the raw topic it came from), `model`
(the model revision) and a per-topic `seq`.

**Environment contract.** It is configured by flags and one environment
variable, and holds no tag names: what to model is in the database.

| Flag / variable | Default | Meaning |
| --- | --- | --- |
| `DATABASE_URL` | required | The Timescale database. It creates and writes only its own tables (`models`, `model_*`, `engine_checkpoints`) and reads `samples` for its start-up replay. |
| `--mqtt-host`, `--mqtt-port` | `localhost`, `8883` | The broker. |
| `--ca`, `--cert`, `--key` | required | Client certificate. Its common name must be `modelling`: the broker's ACL is applied to it. |
| `--metrics-addr` | `:9104` | `GET /metrics` and `GET /healthz`. |
| `--seed-dir` | unset | Seed every `*.json` model in this directory at boot. |
| `--checkpoint-secs` | 10 | How often state is saved. It is also saved on shutdown. |
| `--replay-batch` | 5000 | Rows per query during the start-up replay. |

Port **9104**. `/healthz` answers 503 until the stored models have been read,
when every one of them was rejected, while a checkpoint cannot be saved, and if the processing task has stopped beating; it
answers 200 through a replay, however long.

**The two seeded models.** `testdata/models/` holds `rig.json` (an assembly
rig: counter deltas and rising edges) and `water-treatment.json` (two tanks, a
pump, a valve and a pH reading: thresholds). Neither configures a KPI, a shift
calendar or a sealing fallback; the KPI-bearing versions of both are kept under
`testdata/models-kpi/`, which is an alternative seed directory, not an
additional one. They are deliberately unlike each other, and
both run on the one binary with only configuration differing; that is what
`make e2e RUN=TestModellingRunsBothModelsOnOneBinary` checks. `rig.json` is
placeholder naming until the partner's tag list arrives; renaming a tag is a
configuration change. No source file may use the rig's vocabulary, and
`engine/crates/modelling/tests/no_rig_vocabulary.rs` fails if one does.

**Seeding another model.** Write a file like those two (the conventions are in
`testdata/models/README.md`; unknown fields are rejected, so a misspelling
fails the seed and is not ignored), then either put it in the seed directory
and restart the service, which seeds every file at each boot and replaces a
revision it has seen before, or write the `models` tables directly, which is
what the control API will do. Two things are easy to miss:

- **A model's `root` starts with the site.** Mosquitto's ACL has grants and no
  denials, so the engine is granted `<SITE>/#` and nothing broader: `demo/#` in
  the test stack. A model rooted elsewhere is silent: its publishes are refused.
- **The engine reads models at boot.** Restart it after changing the tables.

**What is stored.** Every reading is a row in `samples`, a modelled one with the
unit its line gave it at the time. `samples_hourly` summarises the good readings
of every numeric topic by the hour (how many, lowest, highest, average, first,
last) and is not deleted with them. Three things to know when reading it: the
average counts each reading once, however long it held; a corrected value counts
beside the one it corrects; and a reading that arrives more than six days late
is stored but not summarised.

**How far back history reaches.** `samples` is compressed after 7 days and
dropped after 90, or after what **Admin → Storage** says. Re-running a corrected
model over past data therefore reaches **that far back and no further**: older raw data no longer exists, the windows it
would have filled stay as they were published, and reading chunks older than 7
days means decompressing them. The replay path that would do the re-run exists,
and every restart exercises it. **What does not exist yet is the way to ask for
one.** The engine replays only from a checkpoint's per-source watermark, so a
model with no checkpoint (a fresh seed, or one whose checkpoint was deleted)
starts at the live stream and reads no history at all. Until a re-run is built,
a corrected model changes what is published from now on, and the past stays as
it was; the control API plan is where the missing entry point belongs. A window
is also only revisable for a **26-hour lateness horizon**: data arriving for a
shift more than 26 hours after it ended is counted (`late_dropped_total`) and
not folded in. The start-up replay is not subject to the horizon.

**Behaviours worth knowing before they surprise someone.** The first three
concern windows, so they apply only to a model that configures a KPI — none of
the shipped fixtures does.

- A KPI is published when its shift *closes*, not while it runs, so a dashboard
  shows the last closed shift. A shift closes when every source feeding it has
  passed its end, or 60 s after its end when nothing is feeding it
  (`sealing_fallback_s`, per model).
- Late data reopens a closed shift and the KPI is published again with a higher
  `seq`, so a revision is visible. A revision of a shift older than the newest
  published one is **not retained**: it reaches subscribers and the historian,
  and does not overwrite the retained current value.
- A gateway that is draining its buffer holds its models' shifts open. The
  signal is `buffer_depth` on `_meta/<gw>/metrics`, every 10 s; for 30 s after
  the engine (re)connects, and whenever a depth stops being refreshed, it is
  assumed to be draining until the gateway has spoken.
- A gateway going offline, by its own message or its last will, republishes
  every attribute it feeds with `quality: stale` and its original event time.
- A reading older than the newest the same attribute has produced is not passed
  through a rule, because a rule's last value has moved on. Counts come from
  edges and counter steps seen in order.
- An unsigned 64-bit counter above `i64::MAX` is counted as unrepresentable
  (`unrepresentable_values_total`), not silently wrong. See ADR 0001.
- The start-up replay's watermark is exclusive and in event time: a row stored
  with an event time older than the checkpoint's is never read, and a checkpoint
  falling between two topics stamped with the same instant loses the later one.

## Topics

| Topic | Who writes it | What |
| --- | --- | --- |
| `raw/<gw>/<source>/<node-id>` | gateway | One value change. Retained, QoS 1. |
| `config/<gw>/desired` | control | The configuration to run, made from the devices in the database. Retained. |
| `config/<gw>/reported` | gateway | What it did with it. Retained. |
| `_meta/<gw>/health` | both | `online` or `offline`, plus a per-source `connected` map. Retained; also the last will. |
| `_meta/<gw>/metrics` | both | Counters and the p95. |
| `_alarm/notice` | alarms | An alarm that began or ended, for `egress` to send. Not retained. |

Node ids are percent-escaped so `/`, `+`, `#`, `%` and control bytes cannot
break the topic structure; `gateway/topic` does it and reverses it.

## Configuration

The gateway is configured entirely by environment variables for its *identity
and plumbing*, and entirely by MQTT for *what to collect*. Tags never come
from the environment.

| Variable | Default | Meaning |
| --- | --- | --- |
| `GW_ID` | required | Gateway id. Appears in every topic it writes. |
| `GW_MQTT_URL` | required | e.g. `mqtts://broker:8883`. |
| `GW_CA`, `GW_CERT`, `GW_KEY` | required | Client certificate for the broker. |
| `GW_DATA_DIR` | required | Where the write-ahead buffer and the last-good configuration live. Must survive a restart. |
| `GW_METRICS_ADDR` | `:9101` | `/metrics`, `/healthz`. |
| `GW_BUFFER_MAX_BYTES` | 2 GiB | Buffer cap. At the cap the oldest messages are dropped and counted. |
| `GW_PUBLISH_CONNECTIONS` | 8 | Broker connections, each with one publish in flight. One connection measured 2,200 msg/s against 17,523 for eight. |
| `GW_ALLOW_INSECURE` | unset | Permits an unencrypted session to every device. Development only: a connection has `allow_unencrypted` of its own. |
| `GW_PASSWORD_KEY` | `/secrets/password-key` | The key that opens the device passwords people type into the console. |

The historian takes `--mqtt-host`, `--mqtt-port`, `--ca`, `--cert`, `--key`,
`--metrics-addr`, and `DATABASE_URL` from the environment.

## Operating notes

**The historian's `/healthz` reflects progress; the gateway's does not yet.**
The historian answers 503 while a batch cannot be stored, and the compose
healthcheck reads the endpoint rather than merely opening the port — a TCP
probe reported healthy for twelve minutes while its database connection was
dead and nothing at all was being written. The gateway's `/healthz` is still
process liveness: it answers 200 whenever the process is up, including when
every source is down and nothing is being collected. Judge the gateway by
`_meta/<gw>/health` and by `buffer_depth` on `/metrics` until that is fixed;
the reasoning for not fixing it in this plan is in *Known gaps* below.

**Nothing is acknowledged before it is durable.** The gateway writes to its
buffer before publishing and removes a message only on PUBACK; the historian
acknowledges a message only after the transaction holding it commits. Both
therefore redeliver after a crash, so duplicates are normal and the database
deduplicates on `(topic_id, time, seq)`.

**Large integers.** A tag value above 2^53 is exact in `samples.num_i64` and
approximate in `samples.num`. Query `num` for arithmetic, `num_i64` for a
counter or a serial number. See `docs/decisions/0001-large-integer-tag-values.md`.

**The end-to-end catch-up rate varies enormously** on a single host — 112 to
6,485 msg/s on identical code, tracking how much history the database already
holds. The 12,000 msg/s target is gated on the publisher, where it is
attributable. See `docs/decisions/0002-end-to-end-catch-up-rate.md`.

**The OPC UA server's certificate is not verified.** Sign & Encrypt currently
means encrypted, not authenticated. See
`docs/decisions/0003-opc-ua-server-certificate-trust.md` before deploying
anywhere it matters.

**Bumping a model's revision is not an upgrade.** In the `models` table
`revision` is identity and version at once, and seeding clears only the
revision it writes. So editing a model and giving it a new revision leaves the
old row in place, and both would publish to the same topics with independent
`seq` counters — identical `(topic, time, seq)` triples, one of which the
historian silently drops, and a retained topic flapping between two models'
values. The engine now refuses the collision instead: models load in revision
order, the first to claim a topic keeps it, the rest are refused with an error
naming both revisions and the topic, and counted in `models_rejected`. It does
not guess which revision you meant, because a revision string is not ordered by
age. **To replace a model, remove the old row.**

**A `seq` can repeat across an ungraceful restart.** `seq` is durable only to
the last checkpoint, so up to ten seconds of its advance can be lost. In the
normal path this is harmless: what the engine republishes after a restart is
reconstructed from checkpoint plus replay, so it carries the same content at
the same `(topic, time, seq)` and the historian's dedup drops it correctly, and
a later genuine revision takes a fresh, higher `seq`. Worth knowing if you read
MQTT directly and see a `seq` you have seen before.

**After a restart the engine publishes what it missed**, events and every value
of every tag, in order and up to 100,000 for each line, so an alarm or a webhook
sees them late and not never. An engine that is killed rather than stopped can
lose the last few. See `docs/decisions/0004-events-are-not-replayed.md`.

**The containers run as root**, in an install too, which is not fit for a line
and belongs to the hardening work. The `tester` identity, which may read and
write every topic, exists only in the test stack.

## Changing a contract

```bash
make gen
```

Schemas are the source; the Go and Rust types are generated and committed. CI
fails if they drift, so regenerate in the same commit as the schema change.

## Known gaps

Deliberate, with reasons, so none of them reads as something nobody noticed.

- **The gateway's `/healthz` does not reflect progress.** Four separate
  failures in this plan shared one shape — a component stopped doing its job
  while every signal said it was fine — and the gateway is the half still
  unfixed. It is not a one-line change: `make stack-up` waits on this
  healthcheck, and a gateway whose sources are legitimately not up yet (no
  configuration deployed, or a test server still binding its port) must not
  fail the wait. It needs a grace period and a configuration-in-effect
  condition, and it changes the startup path every drill runs on, so it wants
  its own change and its own full suite run rather than a ride on this one.
- **A device clock that is set back freezes its tags until it has caught up.**
  The engine publishes a value only when its `ts` is newer than the last one, so
  that readings which arrive late do not overwrite the current value. A device
  that stamps its values with local time therefore stands still for an hour at
  the end of summer time, in the catalog and for alarms. History has the values.
- **A temporary table is created and dropped per flush** in the historian's
  COPY path. At replay rates that is catalog churn the 72-hour soak will meet;
  a session-lifetime `samples_in` plus `TRUNCATE` is the fix. Deferred to the
  soak, where it can be measured rather than guessed at.
- **`max_queued_messages 5000000` with no byte cap.** The one-hour drill
  queued 3.6M messages in the broker and recovered all of them, so the number
  works on this host; what is not measured is the broker's RSS at that depth on
  an industrial PC. Measure before the soak and add `max_queued_bytes`.
- **A Float tag publishes the widened double** — `0.1` goes out as
  `0.10000000149011612`. That is the exact value the PLC reported, and
  prettifying a measurement to the shorter literal that happens to round-trip
  through `float32` would be inventing precision the device did not report. Kept
  deliberately; the same principle as ADR 0001.
- **Up to one append-batch of samples can be lost in a power cut** without the
  drills noticing. `seq` is assigned inside the `Append` transaction, so
  samples still in the channel or the pending batch when the process dies leave
  no gap in the sequence — contiguity cannot detect loss at the top of the
  range. Bounded by `appendInterval`. "Every value change is written to disk
  before it is published" is true of everything that reaches the buffer, not of
  the few milliseconds ahead of it.
- **The containers run as root.** Fine on a laptop, not for a line.
