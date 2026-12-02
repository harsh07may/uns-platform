# UNS platform

OPC UA tags off a PLC, into MQTT as a unified namespace, into TimescaleDB as
history. This repository holds Plan 1: the contracts, the gateway, the
historian, the stack they run in, and the failure drills that say whether any
of it survives contact with a bad day.

What is here now collects, publishes and stores. The UNS tree, transforms,
KPIs, the control API and the web UI are later plans.

## Layout

| Path | What it is |
| --- | --- |
| `schemas/` | The message contracts. Edited by hand; everything else is generated from them. |
| `gateway/` | Go. Reads OPC UA, buffers to disk, publishes to MQTT. |
| `engine/crates/historian/` | Rust. Subscribes to the tree, writes to TimescaleDB. |
| `engine/crates/opcua-testserver/` | Rust. A scripted OPC UA server, so a drill reproduces. |
| `e2e/` | The drills. A separate Go module, behind the `e2e` build tag. |
| `deploy/` | Compose stack, broker config, database schema, certificates. |
| `docs/decisions/` | ADRs. Read these before changing what they decide. |
| `docs/plan-1-rulings.md` | Every smaller judgement call, with what it costs if it is wrong. |
| `testdata/scenarios/` | What the test server plays. |

## Getting the stack up

Needs Docker, Go 1.24+, a Rust toolchain, and `cargo-typify` (`make tools`).

```bash
make stack-up
```

That issues the certificates, builds the three images and waits for every
container to report healthy. It takes a few minutes the first time, most of it
Rust. `make stack-down` removes the containers and their volumes.

The images package binaries built on the host rather than compiling inside the
container, because the build sandbox gives containers no route to crates.io.
`make stack-up` runs those builds for you.

## Running the tests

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
Narrow it with `make e2e RUN=TestBrokerOutageLosesNothing`.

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

## Topics

| Topic | Who writes it | What |
| --- | --- | --- |
| `raw/<gw>/<source>/<node-id>` | gateway | One value change. Retained, QoS 1. |
| `config/<gw>/desired` | operator | The configuration to run. Retained. |
| `config/<gw>/reported` | gateway | What it did with it. Retained. |
| `_meta/<gw>/health` | both | `online` or `offline`, plus a per-source `connected` map. Retained; also the last will. |
| `_meta/<gw>/metrics` | both | Counters and the p95. |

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
| `GW_ALLOW_INSECURE` | unset | Permits `security_mode: None` to an OPC UA server. Development only. |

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

**Both containers run as root** and the broker's dev ACL grants `tester`
`readwrite #`. Neither is fit for a line; both are deliberate for a dev stack
and belong to the hardening work, not here.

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
- **Both containers run as root** and the dev ACL grants `tester` `readwrite
  #`. Fine for a laptop stack, not for a line.
