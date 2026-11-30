# UNS Platform — Plan 1: Foundations Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

> **Status: amended 2026-11-30, ready to execute.**
>
> 1. **Topics, envelopes and the quality enum changed.** `raw/v1`, `uns/v1` and `sys/v1` replace the
>    old four roots; contracts are versioned per asset type with the major version in the topic; the
>    quality enum is now i3X-aligned with staleness as a separate flag. Rationale:
>    [ADR-0003](../decisions/adr-0003-topic-convention.md),
>    [ADR-0004](../decisions/adr-0004-contracts-as-versioned-interfaces.md),
>    [ADR-0007](../decisions/adr-0007-quality-and-staleness.md). Authority:
>    [`docs/architecture/namespace-and-contracts.md`](../architecture/namespace-and-contracts.md).
> 2. **Go everywhere. OQ-4 is closed —
>    [ADR-0010](../decisions/adr-0010-go-and-typescript.md) is accepted.** The historian sink, the
>    generated types and the whole services layer are Go; the UI is TypeScript (Plan 4). One Go
>    module, one toolchain, shared contract types between the gateway and the platform. Interfaces,
>    test names and pass criteria below are unchanged from the original Rust versions — the
>    engineering design was sound and is not what was revised. What changed:
>    - **Task 1**: one generator (go-jsonschema) into a single shared `internal/contracts/`; the
>      Rust fixture tests and the CI `rust` job are gone.
>    - **Task 3**: the scripted OPC UA test server is a Python container using `asyncua` — see the
>      note in that task for why, and **OQ-9** if you want it decided differently. Scenario JSON,
>      CLI surface and tests are unchanged.
>    - **Task 9**: historian sink in Go — `pgx` with `CopyFrom` for binary COPY, the same
>      fastest-ingest path this plan originally cited for Rust.
>    - **Tasks 2, 4–8, 10**: unchanged except for file paths under the single module.
>
> Nothing in this plan had been executed at the time of review — every checkbox is unchecked and the
> repository contained no code — so these changes cost nothing.

**Goal:** A working, tested data pipeline from an OPC UA server to TimescaleDB: OPC UA → Go gateway (disk-buffered) → Mosquitto → historian sink, with no loss and no duplicates through broker, network and process failures.

**Architecture:** One Go module with JSON Schemas as the single source of message contracts,
generated into one shared Go package. The gateway subscribes to OPC UA monitored items, writes every
change to a bbolt write-ahead queue, and publishes from that queue to Mosquitto at QoS 1. The
historian keeps a persistent MQTT session, batches messages, and inserts them idempotently with
binary COPY, acknowledging MQTT messages only after the database commit. Two binaries, one
toolchain, shared types.

**Tech Stack:** Go 1.23+ (gopcua, paho.golang autopaho, bbolt, jackc/pgx v5 `CopyFrom`,
prometheus/client_golang, hdrhistogram-go, santhosh-tekuri/jsonschema v6, go-jsonschema),
Python 3.12 + `asyncua` (test fixture only, see Task 3), Mosquitto 2.x, TimescaleDB (Postgres 16),
Toxiproxy, Docker Compose, GitHub Actions.

**Spec:** [`docs/mvp/mvp-design.md`](mvp-design.md) — the MVP design, in this repository. Executors
read both, plus [`docs/architecture/namespace-and-contracts.md`](../architecture/namespace-and-contracts.md)
for the topic and envelope authority. (The original path
`docs/superpowers/specs/2026-11-26-uns-platform-mvp-design.md` never existed in this repository.)

**Plan series.** This is Plan 1. The remaining plans are now sequenced against the product roadmap
in [`docs/roadmap.md`](../roadmap.md) §Implementation plans, and are to be written at the start of
the phase each one serves rather than up front — this plan itself needed revision before any of it
was executed. The original outline:
1. **Foundations** (this plan): contracts, local stack, OPC UA test server, gateway, historian, drills, load tests.
2. Modelling engine: asset model, transforms, event rules, event-time KPIs, stale marking, persisted state.
3. Control API and configuration management: revisions, validation, deploy over `sys/v1/config/<gw>/desired`, browse.
4. Web UI and consumers: tree browser, mapping editor, gateway management, health, REST and webhook API, browser tokens.
5. Rig integration and hardening: rig model, count accuracy, 72-hour soak, demo script.

## Global Constraints

- MQTT 5 everywhere; all publishing is QoS 1.
- Mosquitto: TLS on 8883, persistence on, services authenticate with client certificates.
- OPC UA: Basic256Sha256 Sign & Encrypt with a dedicated read-only user. Security `None` is accepted only when the gateway runs with `GW_ALLOW_INSECURE=1` (test and dev only).
- The gateway is read-only: no OPC UA Write, Call or any other mutating service call exists in its code.
- Gateway: Go + gopcua, paho MQTT 5, bbolt buffer, single static binary (`CGO_ENABLED=0`).
- Historian: Go (paho.golang autopaho, pgx v5), binary COPY into TimescaleDB in batches.
- Contracts are defined once in JSON Schema under `schemas/`; Go types are generated into `internal/contracts/`; CI fails on drift.
- Topics: `raw/v1/<gateway-id>/<source-id>/<encoded-node-id>`; `sys/v1/config/<gateway-id>/desired` and `sys/v1/config/<gateway-id>/reported` (retained); `sys/v1/health/<service-id>` (retained, also the last-will); `sys/v1/metrics/<service-id>` (not retained, every 10 s). The modelled plane `uns/v1/...` is produced in Plan 2, not here.
- `quality` is one of `good`, `uncertain`, `bad`, `good_no_data`; `stale` is a separate boolean. Raw messages carry `seq`, a per-source sequence number.
- Dedup key: source + source timestamp + sequence number.
- Gateway product configuration arrives only over `sys/v1/config/<gateway-id>/desired`; the local file is a last-good cache, never hand-edited. Bootstrap settings (identity, broker, certificates, data dir) come from environment variables.
- Each service exposes a `/metrics` endpoint in Prometheus text format. No Prometheus server is run.
- Performance (MVP): 1,000 tag changes/s sustained per gateway; PLC change to broker p95 under 1 s excluding the OPC UA sampling interval; no data lost across a broker outage; 1 hour of backlog caught up in under 5 minutes (≥ 12,000 msg/s replay); no duplicates stored.

## Review Focus

1. **Node IDs with MQTT-reserved characters.** S7 string node IDs can contain `/`, `+`, `#`, spaces or quotes (`ns=3;s="DB_Main"."Station/1"`). The topic must stay valid, unique and reversible. → Task 6, `TestTopicEncodesReservedCharacters`.
2. **Historian down while data flows.** The broker must queue for the historian's persistent session, and every message must land after restart. → Task 2 sets `max_queued_messages`; Task 10 `TestHistorianOutageLosesNothing`.
3. **Gateway killed mid-publish (crash, power loss).** Unacked messages republish on restart, and `seq` continues instead of resetting, so dedup neither drops new data nor stores duplicates. → Task 5 `TestSeqSurvivesReopen`; Task 10 `TestGatewayKillResumes`.
4. **Buffer cap reached in a long outage.** The oldest messages are dropped and counted; the gateway keeps running and recovers. → Task 5 `TestCapDropsOldestAndCounts`.
5. **OPC UA server restart or PLC to STOP.** The gateway reconnects with backoff, re-subscribes, and health shows the source disconnected and then connected. → Task 6 `TestReconnectAfterServerRestart`.

---

## File Structure

```
go.mod                           ONE module, "uns"
schemas/                         JSON Schema contracts (source of truth)
  raw-envelope.schema.json
  uns-envelope.schema.json
  health.schema.json
  metrics.schema.json
  gateway-config.schema.json
  config-reported.schema.json
  examples/{valid,invalid}/*.json   fixtures, one dir per schema name
internal/contracts/              GENERATED Go types (do not edit) — SHARED by both binaries
gateway/                         edge gateway deployable (ADR-0011)
  cmd/gateway/main.go            wiring: env bootstrap, run loops, shutdown
  internal/bootstrap/env.go      env-var bootstrap settings
  internal/config/config.go      validate, last-good cache, apply desired
  internal/buffer/buffer.go      bbolt write-ahead queue + per-source seq
  internal/source/source.go      OPC UA connect/subscribe/reconnect
  internal/raw/raw.go            topic encoding + raw envelope
  internal/publish/publish.go    ordered QoS 1 publisher from buffer
  internal/health/health.go      health, last-will, metrics topic, /metrics
platform/                        site platform deployable (ADR-0011); historian is its first module
  cmd/historian/main.go          MQTT → TimescaleDB sink binary
  internal/historian/classify.go topic plane classification
  internal/historian/decode.go   envelope → rows
  internal/historian/batch.go    size/time batching
  internal/historian/store.go    topic cache + idempotent CopyFrom flush
tools/opcua-testserver/          scripted OPC UA server, Python + asyncua (test fixture only)
  server.py scenario.py Dockerfile
deploy/
  docker-compose.yml             PRODUCTION SHAPE ONLY: mosquitto, timescale, gateway, historian
  docker-compose.dev.yml         overlay, test-only: testserver, toxiproxy, env overrides
  mosquitto/{mosquitto.conf,acl}
  certs/make-certs.sh            CA, server and client certs (gw1, historian, tester)
  timescale/init.sql             schema, hypertable, policies
testdata/scenarios/              basic.json, pulses.json, odd-node-ids.json, load-1000.json
e2e/                             drills and load tests (build tag e2e)
Makefile                         gen, test, e2e, certs, up, dev
.github/workflows/ci.yml

Both binaries build from the one module with `CGO_ENABLED=0`; the import graph, not the module
boundary, is what keeps platform code out of the gateway binary. `gateway/internal/...` is reachable
only from `gateway/...`, which is the intent. `internal/contracts/` at the root is shared — the
concrete benefit ADR-0010 was accepted for.
```

---

### Task 1: Contracts and code generation

**Files:**
- Create: `go.mod` (module `uns`), `schemas/*.schema.json` (6 files above), `schemas/examples/{valid,invalid}/<schema>/*.json`
- Create: `internal/contracts/contracts.go` (generated)
- Create: `Makefile` (`gen`, `test` targets), `.github/workflows/ci.yml`
- Test: `internal/contracts/schema_test.go`

**Interfaces:**
- Produces Go types in package `contracts` (import path `uns/internal/contracts`), shared by both
  binaries: `RawEnvelope`, `UnsEnvelope`, `Health`, `Metrics`, `GatewayConfig`, `Source`,
  `ConfigReported`.
- Schema content (draft 2020-12, `additionalProperties: false` on every object):
  - `raw-envelope`: required `value` (number | boolean | string | null), `type` (enum `Boolean, SByte, Byte, Int16, UInt16, Int32, UInt32, Int64, UInt64, Float, Double, String, DateTime`), `quality` (enum `good, uncertain, bad, good_no_data`), `ts` (date-time, source timestamp), `gw_ts` (date-time), `seq` (integer ≥ 1); optional `stale` (boolean, default false).
  - `uns-envelope`: required `value`, `quality` (same enum), `stale` (boolean), `ts`, `contract` (string, pattern `^[a-z0-9_]+@\d+\.\d+\.\d+$`), `model_rev` (integer ≥ 1), `seq` (integer ≥ 1), `source` (array of strings, minItems 1); optional `unit` (string). `seq` is **required**, not optional — see Task 9 and OQ-3's resolution: without it, a recomputed KPI is silently dropped.
  - `health`: required `status` (enum `online, offline`), `ts`, `version`; optional `sources` (map of source id → `{connected: boolean, since: date-time}`), `clock_skew_ms` (integer), `config_revision` (integer).
  - `metrics`: required `ts`, `values` (map string → number).
  - `gateway-config`: required `revision` (integer ≥ 1), `gateway_id` (pattern `^[a-z0-9_]+$`), `sources` (minItems 1). `source`: required `source_id` (same pattern), `endpoint` (pattern `^opc\.tcp://`), `security_policy` (enum `Basic256Sha256, None`), `security_mode` (enum `SignAndEncrypt, None`), `tags` (array of strings, minItems 1, uniqueItems); optional `username`, `password_env`, `sampling_interval_ms` (integer ≥ 0, default 0), `queue_size` (integer 1–10000, default 100).
  - `config-reported`: required `revision`, `status` (enum `applied, rejected, failed`), `ts`; optional `error` (string).

- [ ] **Step 1: Write the fixture tests (both languages)**

  For every schema, each file in `examples/valid/<schema>/` must validate and each file in `examples/invalid/<schema>/` must fail. `TestValidExamplesPass`, `TestInvalidExamplesFail` using santhosh-tekuri/jsonschema v6. Required invalid fixtures: raw with `quality: "stale"` (staleness is a separate boolean, not a quality value); raw with `seq: 0`; uns with `contract: "line@1.2"` (not a full semantic version); uns with `source: []`; config with `gateway_id: "GW-1"`; config with empty `tags`; config with `queue_size: 0`. Also `TestRoundTrip`: each valid fixture unmarshals into its generated type and re-marshals to JSON equal to the input.

- [ ] **Step 2: Run the tests and verify they fail** (`make test`) — schemas and generated types do not exist yet.

- [ ] **Step 2a: Add `tools.go` pinning go-jsonschema and staticcheck**, so versions are in `go.mod` and CI matches local.

- [ ] **Step 3: Write the six schemas and their fixtures; add `make gen`**

  `make gen` runs go-jsonschema (pinned in `tools.go` with a `//go:build tools` tag) into
  `internal/contracts/contracts.go` (package `contracts`). One generator, one output. Generated files
  start with a `// Code generated ... DO NOT EDIT.` header.

- [ ] **Step 4: Run tests and verify they pass** (`make gen && make test`): all fixture and round-trip tests pass.

- [ ] **Step 5: CI with a drift check**

  `.github/workflows/ci.yml` jobs: `contracts` (`make gen && git diff --exit-code`) and `go`
  (`go vet ./... && staticcheck ./... && go test ./...`). Verify: edit a schema without regenerating
  → `contracts` job fails locally under `act` or via `make gen && git diff --exit-code` exiting 1.

- [ ] **Step 6: Commit** — `feat(contracts): JSON Schema contracts with Go codegen and drift check`

---

### Task 2: Local stack — certificates, Mosquitto, TimescaleDB

**Files:**
- Create: `deploy/certs/make-certs.sh`, `deploy/mosquitto/mosquitto.conf`, `deploy/mosquitto/acl`, `deploy/timescale/init.sql`, `deploy/docker-compose.yml`, `deploy/docker-compose.dev.yml`
- Test: `e2e/stack_test.go` (build tag `e2e`)

**Interfaces:**
- Produces: broker at `mqtts://localhost:8883`; client certs `deploy/certs/out/{gw1,historian,tester}.{crt,key}` plus `ca.crt`, CN = client name, used as the MQTT username. Database `uns` at `postgres://uns:uns@localhost:5432/uns`.
- Produces tables: `topics(id SERIAL PK, topic TEXT UNIQUE NOT NULL, kind TEXT NOT NULL CHECK (kind IN ('raw','uns','meta')))` and hypertable `samples(time TIMESTAMPTZ NOT NULL, topic_id INT NOT NULL REFERENCES topics(id), num DOUBLE PRECISION, txt TEXT, quality SMALLINT NOT NULL, stale BOOLEAN NOT NULL DEFAULT false, seq BIGINT NOT NULL DEFAULT -1, received_at TIMESTAMPTZ NOT NULL DEFAULT now())`, unique index `samples_dedup (topic_id, time, seq)`. Quality codes: good 0, uncertain 1, bad 2, good_no_data 3.

- [ ] **Step 1: Write the stack tests**

  `TestGatewayCertCanWriteRawOnly`: as `gw1`, publishing to `raw/v1/gw1/x/y` succeeds; publishing to `uns/v1/demo/lab/x/state/conveyor_v1/y` and to `raw/v1/gw2/x/y` is denied (MQTT 5 PUBACK reason code ≥ 0x80). `TestTesterCannotConnectWithoutCert`: TLS connection without a client cert fails. `TestRetainedSurvivesRestart`: publish a retained message, `docker compose restart mosquitto`, a new subscriber receives it. `TestSchemaExists`: `samples` is a hypertable with a compression policy of 7 days and a retention policy of 90 days.

- [ ] **Step 2: Run and verify they fail** (`make e2e RUN=Stack`): no stack yet.

- [ ] **Step 3: Write the certificates script, broker config, ACL, init.sql and compose file**

  `mosquitto.conf` must contain: `persistence true`, `listener 8883`, `require_certificate true`, `use_identity_as_username true`, `allow_anonymous false`, `acl_file`, `persistent_client_expiration 7d`, `max_queued_messages 5000000` (one hour at 1,000 msg/s for a disconnected historian, with headroom), `autosave_interval 30`.
  ACL: `gw1` writes `raw/v1/gw1/#`, `sys/v1/health/gw1` and `sys/v1/metrics/gw1`, reads `sys/v1/config/gw1/desired`, writes `sys/v1/config/gw1/reported`; `historian` reads `raw/v1/#`, `uns/v1/#` and `sys/v1/#` and writes `sys/v1/health/historian` and `sys/v1/metrics/historian`; `tester` read/write `#`. (From Plan 5 these are generated from grants rather than hand-written — [ADR-0008](../decisions/adr-0008-rbac-generates-broker-acls.md) — so treat this file as the generator's expected output.)
  `init.sql`: tables above, `create_hypertable('samples','time', chunk_time_interval => INTERVAL '1 day')`, compression segmented by `topic_id`, compression policy 7 days, retention policy 90 days. Pin the image tags (`eclipse-mosquitto:2.x`, current `timescale/timescaledb` 2.x pg16) in the compose file.

  **Two compose files, and the split is a safety property, not tidiness.** `docker-compose.yml`
  holds only what a customer runs: mosquitto, timescale, gateway, historian.
  `docker-compose.dev.yml` is an overlay holding the test-only services — the scripted OPC UA test
  server (Task 3) and Toxiproxy (Task 10) — plus the env overrides that point the gateway at
  Toxiproxy instead of straight at the broker. The test server is an unauthenticated OPC UA endpoint
  by default, so the production file must not be *able* to start it; a compose profile would leave it
  one stray environment variable away from running at a customer site. Everything test-related is
  therefore started explicitly:

  ```
  docker compose -f deploy/docker-compose.yml -f deploy/docker-compose.dev.yml up
  ```

  The `Makefile` wraps this as `make dev` (full stack with fixtures) and `make up` (production
  shape), and `make e2e` uses the dev overlay.

- [ ] **Step 4: Run and verify they pass** (`make certs && make e2e RUN=Stack`)

- [ ] **Step 5: Commit** — `feat(deploy): mosquitto with TLS/ACL/persistence, timescale schema, compose stack`

---

### Task 3: Scripted OPC UA test server

**Files:**
- Create: `tools/opcua-testserver/{server.py,scenario.py,Dockerfile,requirements.txt}`, `testdata/scenarios/{basic,pulses,odd-node-ids,load-1000}.json`
- Test: `e2e/testserver_test.go` (build tag `integration`, drives the container)

> **Why Python for this one file.** ADR-0010 put the services in Go, and this is the one place that
> needed a judgement call rather than a translation. The fixture must serve a *scripted* OPC UA
> address space with reliable 20 ms pulses, 1,000 generated tags and a stats endpoint. `gopcua`'s
> server package is experimental — rejecting `async-opcua` for client immaturity and then depending
> on an experimental Go server would be inconsistent. `asyncua` (Python) has a mature, widely used
> server implementation, needs no compiled toolchain, and this artefact **ships in nothing**: it is a
> container used by CI and local development only, so it adds no runtime dependency, no
> cross-compilation and no production surface. The alternatives, in order of preference if you
> disagree: keep it in Rust with `async-opcua-server` as originally planned (one isolated CI-only
> crate), or move it to `gopcua`'s server package once that stabilises — which is the eventual
> consolidation. Tracked as **OQ-9**; low stakes and reversible, since the scenario format, CLI and
> tests below are identical either way.

**Interfaces:**
- Produces CLI: `opcua-testserver --scenario <path> --port 4840 --security none|basic256sha256 --user <name>:<password> --stats-port 9103`, as the container entrypoint.
- Produces `GET :9103/stats` → `{"changes": <total value changes applied since start>}`, used by drills to know how many rows to expect.
- Scenario JSON: `{ "tags": [ { "node_id": "ns=2;s=...", "type": "Boolean|Int32|Double|String|...", "script": [ {"at_ms": 0, "value": false}, ... ], "repeat_ms": 2000 } ], "generators": [ { "prefix": "ns=2;s=Load.Tag", "count": 1000, "type": "Double", "rate_hz": 1 } ] }`. `script` values are set at `at_ms` from start, then repeat every `repeat_ms` if given. A generator creates `count` tags named `<prefix>0001…` that change at `rate_hz` each.
- `pulses.json`: `ns=2;s=Reject.Cylinder` goes `true` at 1000 ms and `false` at 1020 ms (a 20 ms pulse), repeating every 2000 ms.
- `odd-node-ids.json`: node IDs `ns=3;s="DB_Main"."Station/1"`, `ns=3;s=a+b`, `ns=3;s=hash#tag`, `ns=3;s=space tag`, `ns=3;s=ünïcode`.

- [ ] **Step 1: Write the tests**

  Driven from Go with `gopcua` as the client, so the fixture is tested through the same library the
  gateway uses. `TestScriptedValuesFollowSchedule`: against `basic.json`, reading a Boolean tag at
  500 ms returns `false` and at 1500 ms returns `true`. `TestGeneratorCreatesCountTags`: browsing
  `load-1000.json` finds exactly 1000 nodes with the prefix. `TestRejectsWrongPassword`:
  Basic256Sha256 with a bad password fails to activate a session. `TestOddNodeIDsAreReadable`: every
  node in `odd-node-ids.json` reads. `TestStatsCountsChanges`: with `load-1000.json` at 1 Hz,
  `changes` after 3 s is between 2,000 and 4,000.

- [ ] **Step 2: Run and verify they fail** (`make e2e RUN=TestServer`)

- [ ] **Step 3: Implement `scenario.load(path)` and `server.run(scenario, options)`** on `asyncua`'s
  server. An asyncio task applies scripted and generated values to the address space on a monotonic
  clock, so a 20 ms pulse is a 20 ms pulse under load. Pin `asyncua` in `requirements.txt`.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Add the `testserver` service to `deploy/docker-compose.dev.yml`** — the test-only
  overlay, never the production file (Task 2 Step 3). Scenario chosen by env var `SCENARIO`, default
  `basic.json`. Verify: `docker compose -f deploy/docker-compose.yml config --services` does not list
  `testserver`. Commit — `feat(test): scripted OPC UA test server and scenarios`

---

### Task 4: Gateway bootstrap and config validation

**Files:**
- Create: `gateway/internal/bootstrap/env.go`, `gateway/internal/config/config.go`
- Test: `gateway/internal/bootstrap/env_test.go`, `gateway/internal/config/config_test.go`

**Interfaces:**
- Consumes: `contracts.GatewayConfig`, `contracts.Source`, `contracts.ConfigReported` (Task 1).
- Produces:
  - `type bootstrap.Settings struct { GatewayID, MQTTURL, CAFile, CertFile, KeyFile, DataDir, MetricsAddr string; AllowInsecure bool }`
  - `func bootstrap.FromEnv() (Settings, error)` — reads `GW_ID`, `GW_MQTT_URL`, `GW_CA`, `GW_CERT`, `GW_KEY`, `GW_DATA_DIR`, `GW_METRICS_ADDR` (default `:9101`), `GW_ALLOW_INSECURE`.
  - `func config.Parse(b []byte) (*contracts.GatewayConfig, error)` — schema validation plus generated-type decode.
  - `func config.Validate(c *contracts.GatewayConfig, s bootstrap.Settings) error`
  - `func config.LoadLastGood(dataDir string) (*contracts.GatewayConfig, error)` — returns `nil, nil` when none exists.
  - `func config.SaveLastGood(dataDir string, c *contracts.GatewayConfig) error` — atomic write (temp file, fsync, rename) to `<dataDir>/config.last-good.json`.

- [ ] **Step 1: Write the tests**

  `TestFromEnvRequiresIdentity`: missing `GW_ID` → error naming `GW_ID`. `TestValidateRejectsForeignGatewayID`: config `gateway_id: "gw2"` with settings `gw1` → error. `TestValidateRejectsDuplicateSourceIDs`. `TestValidateRejectsInsecureUnlessAllowed`: `security_policy: None` → error unless `AllowInsecure`. `TestValidateRequiresPasswordEnvSet`: `password_env: "PLC1_PW"` unset → error. `TestSaveLastGoodIsAtomic`: a stale `config.last-good.json.tmp` left behind does not affect `LoadLastGood`; after save, load returns an equal config. `TestLoadLastGoodNoneReturnsNil`.

- [ ] **Step 2: Run and verify they fail** (`go test ./internal/bootstrap/ ./internal/config/`)

- [ ] **Step 3: Implement the functions above**

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit** — `feat(gateway): env bootstrap, config validation, last-good cache`

---

### Task 5: Write-ahead buffer (bbolt)

**Files:**
- Create: `gateway/internal/buffer/buffer.go`
- Test: `gateway/internal/buffer/buffer_test.go`

**Interfaces:**
- Produces:
  - `type Item struct { SourceID, Topic string; Enqueued time.Time; Encode func(seq uint64) ([]byte, error) }`
  - `type Message struct { Key uint64; Topic string; Payload []byte; Enqueued time.Time }` — `Enqueued` is the sample's gateway time, stored with the message so publish latency can be measured after a restart.
  - `type Stats struct { Depth int; Bytes int64; Dropped uint64 }`
  - `func Open(path string, maxBytes int64) (*Buffer, error)`
  - `func (b *Buffer) Append(items []Item) error` — one bbolt transaction: assigns the next per-source `seq` (persisted, starts at 1), encodes, appends with an increasing `Key`, then drops oldest messages while `Bytes > maxBytes`.
  - `func (b *Buffer) Peek(after uint64, n int) ([]Message, error)` — up to `n` messages with `Key > after`, in key order.
  - `func (b *Buffer) Ack(keys []uint64) error`
  - `func (b *Buffer) Stats() Stats`
  - `func (b *Buffer) Close() error`

- [ ] **Step 1: Write the tests**

  `TestAppendAssignsSeqPerSource`: appending items for sources `a,a,b` gives seqs `1,2,1`. `TestPeekReturnsKeyOrder`. `TestAckRemoves`: acked keys no longer peek; `Depth` decreases. `TestSeqSurvivesReopen`: append 3 for `a`, close, reopen, append 1 → seq 4. `TestUnackedSurviveReopen`: append 5, ack 2, reopen → 3 remain, in order. `TestCapDropsOldestAndCounts`: `maxBytes` fits about 10 messages; append 15 → the oldest 5 are gone, `Stats().Dropped == 5`, newest present. `BenchmarkAppend1000`: appending 1,000 items in one call must exceed 12,000 items/s on CI hardware (`b.ReportMetric`, asserted in `TestAppendThroughput`).

- [ ] **Step 2: Run and verify they fail** (`go test ./internal/buffer/`)

- [ ] **Step 3: Implement**

  Buckets: `q` (key = big-endian uint64 → value = 8-byte `Enqueued` Unix nanos + uvarint topic length + topic + payload), `seq` (source id → big-endian uint64), `meta` (`bytes`, `dropped`, `next_key`). Open with `NoSync: false`, so every `Append` is durable before it returns.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit** — `feat(gateway): bbolt write-ahead buffer with persisted per-source seq and cap`

---

### Task 6: OPC UA source and raw encoding

**Files:**
- Create: `gateway/internal/source/source.go`, `gateway/internal/raw/raw.go`
- Test: `gateway/internal/raw/raw_test.go`, `gateway/internal/source/source_test.go` (needs the test server; build tag `integration`)

**Interfaces:**
- Consumes: `contracts.Source`, `contracts.RawEnvelope` (Task 1); test server (Task 3).
- Produces:
  - `type source.Sample struct { SourceID, NodeID, DataType string; Value any; Status ua.StatusCode; SourceTime time.Time; GatewayTime time.Time }`
  - `type source.StateFunc func(sourceID string, connected bool, at time.Time)`
  - `func source.Run(ctx context.Context, cfg contracts.Source, allowInsecure bool, out chan<- Sample, state StateFunc) error` — connect, subscribe every tag with `sampling_interval_ms` and `queue_size` (`DiscardOldest: false`), reconnect with exponential backoff (1 s to 30 s) and re-subscribe; returns only when `ctx` is done.
  - `func raw.EncodeNodeID(nodeID string) string` / `func raw.DecodeNodeID(s string) (string, error)` — percent-encode `%`, `/`, `+`, `#` and bytes < 0x20; reversible.
  - `func raw.Topic(gatewayID, sourceID, nodeID string) string` → `raw/v1/<gw>/<source>/<EncodeNodeID(node)>`
  - `func raw.Envelope(s source.Sample, seq uint64) ([]byte, error)` — OPC UA Good → `good`, Uncertain → `uncertain`, Bad → `bad` (the original mapped Uncertain to `bad`, which discarded information — [ADR-0007](../decisions/adr-0007-quality-and-staleness.md)); `ts` = SourceTime, or GatewayTime when SourceTime is zero; DateTime values → RFC 3339 string; unsupported variants (arrays, structures, ByteString) → `value: null`, `quality: "bad"`.

- [ ] **Step 1: Write the tests**

  `TestTopicEncodesReservedCharacters`: for each node ID in `odd-node-ids.json`, the topic contains no `+`, `#` or extra `/` levels (exactly 5 levels, given the `v1` prefix), and `DecodeNodeID` returns the original. `TestEnvelopeQualityMapping` (Good → `good`, Uncertain → `uncertain`, Bad → `bad`; `stale` always false at the gateway, since staleness is assigned by the modelling service from source health). `TestEnvelopeFallsBackToGatewayTime`. `TestEnvelopeUnsupportedTypeIsBad`. `TestEnvelopeValidatesAgainstSchema`: every produced envelope validates against `raw-envelope.schema.json`.
  Integration: `TestSubscribeReceivesScriptedChanges` (basic.json). `TestShortPulseNotMissed` (pulses.json, `sampling_interval_ms: 0`, `queue_size: 100`): over 10 s, both the `true` and `false` transitions arrive for all 5 pulses. `TestReconnectAfterServerRestart`: stop the test server container, `state` reports `connected=false`; start it, `state` reports `connected=true` within 35 s and samples flow again. `TestSecureSessionWithUser`: Basic256Sha256 + SignAndEncrypt + user succeeds; a wrong password fails without crashing.

- [ ] **Step 2: Run and verify they fail** (`go test ./internal/raw/ && go test -tags integration ./internal/source/`)

- [ ] **Step 3: Implement the functions above** with gopcua (pin the current release in `go.mod`). Do not import or call any gopcua write, call or node-management method; add `TestNoWriteCalls`, which greps `gateway/` for `\.Write\(|\.Call\(|AddNodes|DeleteNodes` on gopcua types and fails on a match.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit** — `feat(gateway): OPC UA subscriber with reconnect, reversible raw topic encoding`

---

### Task 7: Publisher, health and metrics

**Files:**
- Create: `gateway/internal/publish/publish.go`, `gateway/internal/health/health.go`, `gateway/cmd/gateway/main.go`
- Test: `gateway/internal/publish/publish_test.go`, `gateway/internal/health/health_test.go` (integration tests use the compose broker; build tag `integration`)

**Interfaces:**
- Consumes: `buffer.Buffer` (Task 5); `source.Run`, `raw.Topic`, `raw.Envelope` (Task 6); `bootstrap.Settings` (Task 4).
- Produces:
  - `type health.Metrics struct` with methods `ObserveLatency(d time.Duration)`, `IncPublished(n int)`, `SetBuffer(buffer.Stats)`, `ObserveSkew(d time.Duration)`, `Snapshot() contracts.Metrics`, and `Handler() http.Handler` (Prometheus text). Metric names: `published_total`, `publish_latency_p95_ms`, `buffer_depth`, `buffer_bytes`, `buffer_dropped_total`, `clock_skew_ms_max`. The p95 is computed over the last 10 s with hdrhistogram-go.
  - `type health.Publisher interface { Publish(ctx context.Context, topic string, payload []byte, retain bool) error }` (QoS 1; implemented over autopaho in `main.go`)
  - `type health.SourceState struct { Connected bool; Since time.Time }`
  - Health messages carry `clock_skew_ms` = `clock_skew_ms_max` over the last 10 s, where skew = |GatewayTime − SourceTime| per sample.
  - `func health.Will(gatewayID string) (topic string, payload []byte)` — `sys/v1/health/<gw>`, `{"status":"offline",...}`, retained, QoS 1.
  - `func health.Run(ctx, pub Publisher, gatewayID string, m *Metrics, sources func() map[string]SourceState) error` — publishes health (retained) on start, on every source state change, and every 10 s; publishes `sys/v1/metrics/<gw>` (not retained) every 10 s.
  - `func publish.Run(ctx context.Context, cm *autopaho.ConnectionManager, b *buffer.Buffer, m *health.Metrics, inflight int) error` — publishes buffer messages in key order, retained, QoS 1, with up to `inflight` (default 500) unacknowledged; acks buffer keys only after PUBACK; on disconnect, resumes from the oldest unacked key.
  - Latency = from `Message.Enqueued` to PUBACK.

- [ ] **Step 1: Write the tests**

  Unit: `TestWillPayloadIsOfflineHealth` (validates against `health.schema.json`). `TestSnapshotValidatesAgainstMetricsSchema`. `TestP95OverWindow`: 100 observations 1–100 ms → p95 = 95 ± 1 ms.
  Integration: `TestPublishesInOrder`: append 10,000 messages, a `tester` subscriber receives all in key order. `TestAcksOnlyAfterPuback`: block the broker with Toxiproxy `timeout`, buffer depth stays > 0; remove the toxic, depth reaches 0. `TestReplayRate`: with the broker stopped, append 60,000 messages; start the broker; depth reaches 0 in ≤ 5 s (≥ 12,000 msg/s). `TestWillFiresOnKill`: SIGKILL the gateway process; a subscriber sees `offline` on `sys/v1/health/gw1`. `TestMetricsEndpoint`: `GET :9101/metrics` returns `published_total`.

- [ ] **Step 2: Run and verify they fail**

- [ ] **Step 3: Implement**, plus `main.go` wiring: bootstrap → open buffer at `<DataDir>/buffer.db` (max 2 GiB by default, `GW_BUFFER_MAX_BYTES`) → connect autopaho (TLS client cert, will, CleanStart true) → start health, publish and, per source in the active config, `source.Run`. Samples go to `buffer.Append` in batches of up to 500 or every 50 ms. SIGTERM: stop sources, flush pending appends, wait up to 5 s for inflight PUBACKs, close.

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit** — `feat(gateway): ordered QoS1 publisher, health with last-will, metrics topic and endpoint`

---

### Task 8: Gateway applies desired config

**Files:**
- Modify: `gateway/internal/config/config.go`, `gateway/cmd/gateway/main.go`
- Test: `gateway/internal/config/apply_test.go`, `gateway/cmd/gateway/apply_integration_test.go` (tag `integration`)

**Interfaces:**
- Consumes: `config.Parse`, `config.Validate`, `config.SaveLastGood` (Task 4).
- Produces: `func config.HandleDesired(payload []byte, current *contracts.GatewayConfig, s bootstrap.Settings, apply func(*contracts.GatewayConfig) error) (next *contracts.GatewayConfig, report contracts.ConfigReported)`.
  - Parse or validate failure → `status: rejected`, `error` set, `next == current`.
  - `revision` ≤ current revision → ignored, no report (a retained desired message re-delivered on reconnect).
  - `apply` error → `status: failed`, previous sources restarted, `next == current`.
  - Success → `status: applied`, last-good saved, `next` = new config.
- `main.go`: subscribe `sys/v1/config/<gw>/desired`; publish each report retained to `sys/v1/config/<gw>/reported`; on start, run from `LoadLastGood` if present, else idle with health `online` and no sources until a desired config arrives. Health carries `config_revision`.

- [ ] **Step 1: Write the tests**

  Unit: `TestRejectsInvalidKeepsCurrent`. `TestIgnoresOldRevision`. `TestFailedApplyKeepsCurrent`. `TestAppliedSavesLastGood`. Each report validates against `config-reported.schema.json`.
  Integration: `TestDeployThenRestartUsesLastGood`: publish desired rev 1 → `reported` shows `applied`, raw data flows; restart the gateway with the broker unreachable → raw data is buffered from the last-good config. `TestBadRevisionKeepsDataFlowing`: publish rev 2 with an unreachable endpoint → `reported: failed`, rev 1 data keeps flowing.

- [ ] **Step 2: Run and verify they fail**

- [ ] **Step 3: Implement `HandleDesired` and the wiring**

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Commit** — `feat(gateway): versioned desired/reported config with last-good fallback`

---

### Task 9: Historian sink

**Files:**
- Create: `platform/internal/historian/{classify.go,decode.go,batch.go,store.go}`, `platform/cmd/historian/main.go`
- Test: `platform/internal/historian/{decode_test.go,store_test.go}` (store tests need the compose database; build tag `integration`)

**Interfaces:**
- Consumes: `contracts.{RawEnvelope, UnsEnvelope, Health, Metrics}` (Task 1); tables (Task 2).
- Produces:
  - `type TopicKind int` with `KindRaw, KindUns, KindMetaHealth, KindMetaMetrics, KindIgnore`;
    `func Classify(topic string) TopicKind` — `raw/v1/…` Raw; `uns/v1/…` Uns; `sys/v1/health/<svc>`
    MetaHealth; `sys/v1/metrics/<svc>` MetaMetrics; `sys/v1/config/…` Ignore; anything else Ignore.
    Classification is by explicit prefix rather than by elimination, so an unrecognised topic is
    never silently treated as modelled data.
  - `type Row struct { Topic string; Kind string; Time time.Time; Num *float64; Txt *string; Quality int16; Stale bool; Seq int64 }`
  - `func Decode(topic string, payload []byte) ([]Row, error)` — booleans → `Num` 1/0; numbers →
    `Num`; strings → `Txt`; null → both nil; raw and uns use `Seq`, meta rows `-1`; health → one row,
    `Txt` = status; metrics → one row per entry, topic `sys/v1/metrics/<svc>/<name>`. Returns a
    `*DecodeError` carrying the topic and the failing field.
  - `type Batcher struct { MaxRows int /* 5000 */; MaxWait time.Duration /* 500 ms */ }`
  - `func Flush(ctx context.Context, tx pgx.Tx, topics *TopicCache, rows []Row) (FlushStats, error)` —
    one transaction: upsert unknown topics into `topics`, `CopyFrom` into a temp table `samples_in`,
    `INSERT INTO samples SELECT … FROM samples_in ON CONFLICT DO NOTHING`;
    `FlushStats{Attempted, Inserted int}`. `pgx`'s `CopyFrom` is the binary COPY protocol — the same
    fastest-ingest path this plan originally cited for Rust.
  - Binary: `paho.golang` autopaho, client id `historian`, `CleanStart: false`, session expiry
    604800 s, `EnableManualAcknowledgment: true`, subscribing `raw/v1/#`, `uns/v1/#` and `sys/v1/#`
    at QoS 1 (explicit prefixes, not `#`, so the ACL in Task 2 is exactly what the client needs).
    MQTT acks are sent only after `Flush` commits. A decode error is logged, counted
    (`decode_errors_total`) and acked, so a poison message never blocks the queue. Publishes
    `sys/v1/health/historian` and `sys/v1/metrics/historian` (`rows_inserted_total`,
    `duplicates_dropped_total`, `flush_ms_p95`, `decode_errors_total`) and serves `/metrics` on
    `:9102`.

- [ ] **Step 1: Write the tests**

  Decode: `TestRawBoolBecomesNum` (true → 1.0, seq kept). `TestUnsStringBecomesTxt` (seq preserved from the envelope). `TestMetricsExpandPerValue` (3 entries → 3 rows with suffixed topics). `TestMalformedJSONIsDecodeError`. `TestSchemaInvalidRawIsDecodeError` (quality `stale`, which is not a quality value). `TestClassifyPlanes` (one case per plane, plus an unknown prefix → `KindIgnore`).
  Store: `TestSameMessageTwiceStoresOnce` (first flush `Inserted == 1`, second flush of the same row `Inserted == 0`). `TestTopicCacheReusesIDs` (two flushes, one `topics` row). `TestOutOfOrderTimesAllStored`. `TestRecomputedKpiIsStoredNotDropped` — two uns rows with the same topic and the same `time` but different `seq` and different values both land, which is the regression test for the defect that closed OQ-3; with `seq` fixed at `-1` the second row would be discarded by `ON CONFLICT DO NOTHING`. `TestFlush5000RowsUnder500ms` (local compose DB; asserted, guards the 12,000 msg/s replay path).

- [ ] **Step 2: Run and verify they fail** (`go test ./platform/...`)

- [ ] **Step 3: Implement the functions above and `cmd/historian/main.go`**

- [ ] **Step 4: Run and verify they pass**

- [ ] **Step 5: Add `historian` to the compose file and commit** — `feat(historian): idempotent batched COPY sink with ack-after-commit`

---

### Task 10: End-to-end drills and load tests

**Files:**
- Create: `e2e/pipeline_test.go`, `e2e/drills_test.go`, `e2e/load_test.go`, `e2e/helpers.go`; Toxiproxy between gateway and broker in `deploy/docker-compose.dev.yml` (test-only overlay, not the production file)
- Modify: `Makefile` (`e2e` target with `RUN` filter), `.github/workflows/ci.yml` (e2e job)

**Interfaces:**
- Consumes: the whole stack (Tasks 2–9).
- Produces helpers: `func deployConfig(t, rev int, scenario string)` (publishes desired as `tester`), `func rowCount(t, topicPrefix string) int`, `func duplicateCount(t) int` (raw rows minus distinct `(topic_id, seq)` among raw rows), `func generatedCount(t) int` (from the test server's stats endpoint), `func waitDepthZero(t, timeout)` (reads `sys/v1/metrics/gw1`).

- [ ] **Step 1: Write the tests**

  `TestEndToEndBasic`: deploy `basic.json`; within 10 s every scripted tag has rows in `samples` whose values match the script. `TestBrokerOutageLosesNothing`: run `load-1000.json` for 30 s, stop Mosquitto for 60 s, start it; after `waitDepthZero`, the raw row count equals `generatedCount`, duplicates = 0. `TestNetworkCutLosesNothing`: same with Toxiproxy cutting gateway→broker for 60 s. `TestHistorianOutageLosesNothing`: stop the historian for 60 s under load; after restart, all rows present, duplicates = 0. `TestGatewayKillResumes`: SIGKILL the gateway mid-load, restart; no gaps per source (`seq` contiguous across the kill), duplicates = 0. `TestSustained1000PerSecond` (CI runs 2 min, nightly 10 min): `publish_latency_p95_ms` < 1000 in every metrics message; buffer depth stays under 2,000. `TestCatchUpRate`: covered by Task 7 `TestReplayRate`, re-run here end to end with 60 s of backlog: drained in ≤ 5 s.

- [ ] **Step 2: Run and verify they fail or are incomplete** (`make e2e`)

- [ ] **Step 3: Fix any defects the drills expose in Tasks 5–9**, keeping each fix in the owning package with a unit test that reproduces it.

- [ ] **Step 4: Run and verify all pass** (`make e2e`), then run `TestSustained1000PerSecond` for 10 minutes locally.

- [ ] **Step 5: Commit** — `test(e2e): outage, network-cut, kill drills and 1000 msg/s load test`

---

## Done when

- `make gen && git diff --exit-code`, `make test` and `make e2e` all pass in CI, with one Go
  toolchain and no second language in any shipped artefact.
- The 10-minute sustained load test passes locally, and the 1-hour broker outage drill has been run once manually (`E2E_OUTAGE=3600s make e2e RUN=BrokerOutage`) with zero loss and zero duplicates.
- Pointing the gateway at your existing OPC UA simulator through a desired config shows its tags in `samples`.
