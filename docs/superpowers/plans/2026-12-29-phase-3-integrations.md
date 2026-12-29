# Phase 3: Integrations Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person sends part of the tree to a webhook, a PostgreSQL database, another MQTT broker or Kafka, from the browser, and an outage at the other end loses nothing.

**Architecture:** Four parts, each its own pull request. **A** closes what Phase 2 left open. **B** is a new Go service, `egress`, beside the runtime: it subscribes to the tree, keeps one queue on disk per route, and delivers. Control stores destinations and routes in Postgres and compiles egress's configuration from them, as it does for a runtime. **C** is the console. **D** adds Kafka.

**Tech stack:** Go 1.26 (egress, runtime), Rust (control), React, Postgres, MQTT 5, bbolt. New Go modules: `jackc/pgx/v5`, `twmb/franz-go`.

**Spec:** `docs/strategy/2026-12-21-platform-parity.md`, Phase 3 and decisions 3 and 4.

## Words

A **destination** is somewhere data can be sent: a kind, an address, a password. A **route** says which part of the tree goes to which destination, and how. The console page that holds both is **Integrations**. "Egress" is the name of a program and appears on no screen outside Admin.

## Global Constraints

- Delivery is at least once and, within a route, in order. A destination may see a message twice and never misses one, apart from the two cases that are counted and shown: over the disk limit (D4) and refused by the destination (D5).
- One route's trouble never holds back another.
- Postgres is the source of truth. The retained `config/egress/desired` is derived from it.
- No reply, log line, audit row or retained message contains a password. A stored one has to be typed again when the address, username or encryption changes.
- Something unencrypted is refused until somebody accepts it for that destination, as for a device. A certificate is always verified; a private authority's certificate can be given.
- Integers stay exact through every format.
- Schema rules in `CLAUDE.md`: no `oneOf`, no `if/then`, no cross-file `$ref`, no rule about an optional array being present.
- Product compose: Docker only, no fixed credential, no new published port.
- Each task ends with a mutation that its tests catch.

## What the code says that the strategy did not

1. **Destinations do not fit in the `connections` table.** The strategy says "in the same table". Every row there has a runtime, signals and a key that is part of raw topics, and everything that reads the table compiles it into a runtime's document. A destination has none of those. They get tables of their own and share the code that matters: sealing, versions, audit, publishing.
2. **Control would treat `egress` as a runtime.** Anything under `config/` is listed as one, and `connections::store::unpublished` would send it an empty runtime document. Task B5.
3. **An engine restart can lose event messages** ([ADR 0004](../../decisions/0004-events-are-not-replayed.md)), and that record says it must be fixed before a webhook depends on events. See D7.
4. **Go 1.24 no longer gets security fixes,** and the current releases of both new modules need 1.25 or 1.26. Task B1 moves to 1.26, which the Go project supports today.
5. **Flat `{path, value, ts}` would make a stale value look live.** It gets a fourth field, `quality`.

## Decisions

| | Decision | Why | If wrong |
| --- | --- | --- | --- |
| D1 | egress makes one subscription, to `<site>/#`, and matches routes itself | Two overlapping filters can deliver a message twice, and changing a route would mean changing subscriptions while data flows | It reads the whole tree even for one small route |
| D2 | It keeps a 7-day session at the broker and acknowledges a message only once it is on disk for every route that wants it | While egress is down the broker holds the data | A longer stop loses what is older; history still has it |
| D3 | A new route starts with the current value of each of its tags, then every change | A receiver that starts empty stays wrong until each tag next changes | One burst per new route |
| D4 | One queue file per route, 1 GiB each. When full, the oldest go, are counted and shown | Routes stay independent, and disk use has a limit | A long outage of a busy route loses its oldest data at the destination; history has it |
| D5 | A message the destination refuses is set aside only when the destination accepts another one from the same attempt. If it refuses everything, the route waits and says why | One bad message must not block a route, and a wrong setting must not throw everything away | A lone bad message waits until the next one comes |
| D6 | What is set aside is counted and logged with its topic, and not kept a second time | History already holds it | No "send again" button |
| D7 | Routes carry values, not events. The page says so | See 3 above. The console cannot draw event rules, so nobody loses anything today | Needs the ADR's fix first; the filter is one function |
| D8 | egress sits on its own Docker network with only the broker | People type addresses into it. It must not reach our database or the control API by name | None on the plant's side |
| D9 | A webhook's path and query are hidden from viewers and from the audit trail | In many services the address is itself the secret | It is in our database unsealed |
| D10 | Test sends a webhook an empty list `[]` with the header `UNS-Test: true` | It proves address, encryption and sign-in without inventing a reading | A receiver that rejects an empty list shows its own message |

## Review Focus

1. egress restarts and the broker hands over waiting messages before the new configuration arrives: none is dropped. Task B4.
2. A webhook answers 400 to everything because its address is wrong: nothing is set aside, and all of it arrives once the address is corrected. Tasks B2, B5.
3. A line is retired and its topics are cleared: the other broker is cleared too, and the other kinds are sent nothing. Task B3.
4. An install from before this phase is updated: egress gets its certificate and key, and every existing password and certificate stays. Task B1.
5. An editor points a stored destination at a machine of their own: the password does not go there. Task B5.

---

## Part A: what Phase 2 left open

### Task A1: Test for a broker needs no topic

**Files:** `schemas/discovery-request.schema.json` (`mqtt_connection.topic_filter` optional) and what it generates; `gateway/internal/mqttin/browse.go`, `gateway/internal/contracts/discovery.go`; `engine/crates/contracts` (its discovery rules), `engine/crates/control/src/connections/http.rs`; `web/src/lib/connection.ts`.

- [ ] Failing tests. Go: `TestCheckWithoutATopicSubscribesToNothing` (the broker sees a connect and no SUBSCRIBE), `TestBrowseWithoutATopicIsRefused`. Rust: `a_broker_can_be_tested_before_its_topics_are_chosen` (and saving it without topics is still refused). Web: `settingsOf` leaves `topic_filter` out when none is typed
- [ ] Implement; `connection-test` is gone from the repository
- [ ] Mutation: subscribe to `#` when no topic is given
- [ ] Commit

### Task A2: "Not connected" says why

**Files:** `schemas/health.schema.json` (`sourceHealth.error`, optional, at most 300 characters); `gateway/internal/driver/driver.go` and its three drivers, `gateway/cmd/gateway/supervisor.go`, `gateway/internal/health/health.go`; `engine/crates/control/src/connections/mod.rs`; `web/src/components/connections/ConnectionPage.tsx`.

**Produces:** `type StateFunc func(sourceID string, connected bool, reason string, at time.Time)`; `health.SourceState{Connected bool; Since time.Time; Error string}`. `connections::status` puts the reason in `detail`, which the list and the device's page already show in plain words.

- [ ] Failing tests: each driver gives the reason of a refused connection; `set` changes the reason without moving `Since`; an empty reason does not replace a known one; connecting clears it; a changed reason is published at once; `TestAReasonNeverHoldsThePassword`; a broker that refuses the subscription is reported with that reason (today it reports nothing); Rust `not_connected_carries_the_runtimes_reason`
- [ ] Implement; remove the hint that sends people to Test connection for the reason
- [ ] Mutation: compare only `Connected` when deciding whether to publish
- [ ] Commit

### Task A3: opening a device does not browse it

**Files:** `web/src/components/connections/{What,BrowseTree,ConnectionPage}.tsx`; `web/src/lib/connection.ts`.

**Produces:** `browsesAtOnce(d: Draft, stored: boolean): boolean`: true for a new device, or a stored one with no signals.

- [ ] Failing test for the three cases
- [ ] A stored device shows what is chosen and a button, "Choose more signals", which opens the list. Once open, it is not asked again while the page is open
- [ ] In a browser: opening a stored OPC UA device sends no `:browse` request, and the button sends one
- [ ] Commit

## Part B: the service

New Go code is in the `gateway` module, because it uses `internal/buffer` and `internal/seal`.

| File | Responsibility |
| --- | --- |
| `gateway/cmd/egress/main.go` | Settings, wiring, `/healthz` and `/metrics` on `:9106` |
| `gateway/internal/egress/route.go` | One route: its queue, its worker, retry and setting aside |
| `gateway/internal/egress/format.go` | Our envelope, flat, and which topics are values |
| `gateway/internal/egress/service.go` | Applying a configuration, taking messages in, acknowledging |
| `gateway/internal/egress/dest/{mqtt,webhook,postgres,kafka}.go` | One destination each |
| `engine/crates/control/src/integrations/{mod,store,http}.rs` | Destinations and routes: rules, tables, API |

### Task B1: an empty egress in every install

**Files:** create `gateway/cmd/egress/main.go`, `schemas/egress-config.schema.json`; modify `health.schema.json`, `gateway/go.mod`, `e2e/go.mod`, `deploy/release/gateway.Dockerfile` (a second target), `deploy/compose.yml`, `deploy/compose.test.yml`, `deploy/init/{init.sh,test.sh}`, `deploy/mosquitto/acl.template`, `Makefile`, `README.md`.

**Produces:** `egress-config`: `revision`, `destinations[] {key, kind, mqtt | webhook | postgres}`, `routes[] {key, destination, filter, format: "envelope" | "flat", batch_size, interval_ms, enabled}`; both arrays required. `health.routes`: a map by route key of `{waiting, oldest, delivered_at, failing_since, error, set_aside, dropped}`, where `waiting`, `set_aside` and `dropped` are required.

- [ ] Go 1.26 in the two `go.mod` files, the Dockerfile and the README, in a commit of its own with every existing Go test passing
- [ ] Failing tests in `deploy/init/test.sh`: a state directory made without `egress` gains `egress/{ca.crt,tls.crt,tls.key,password-key}` and nothing that was there changes; the access rules let `egress` read `<site>/#` and write nothing in it
- [ ] The service: volume `egress-data`, network `outside` shared only with the broker, health published every 10 s and on change, reported configuration
- [ ] `TestCleanInstall`: egress is healthy, sees only its own secrets, and cannot resolve `timescale` or `control`
- [ ] Mutation: put egress on the default network
- [ ] Commit

### Task B2: one route delivers

**Files:** create `gateway/internal/egress/route.go`, `route_test.go`; modify `gateway/internal/buffer/buffer.go`.

**Produces:**

```go
type Message struct {
    Topic   string
    Payload []byte // the envelope as it arrived; empty when the topic was cleared
}
type Destination interface {
    Send(ctx context.Context, batch []Message) error // nil: every one was accepted
    Check(ctx context.Context) error                 // for Test; changes nothing
    Close()
}
type Refused struct{ Err error } // it read the message and said no to it; any other error is the destination's
```

`Buffer.SetAside(keys []uint64) error` removes like `Ack` and adds to a stored count, `Stats.SetAside`.

A worker sends when `batch_size` messages wait or the oldest has waited `interval_ms` (defaults 100 and 1000; limits 1 to 1000, and 0 to 3 600 000). One batch at a time, 30 s for each. After a failure it waits 1 s, doubling to 30 s. A `Refused` batch is halved until the refused messages are found, then D5 applies; with fewer than 10 in the batch it looks at up to 10 waiting messages, so that a batch size of 1 works too.

- [ ] Failing tests with a destination made for the test: `a down destination loses nothing and keeps order`; `waiting messages survive a restart`; `one refused message is set aside and the rest arrive`; `a destination that refuses everything loses nothing` (Review Focus 2); `a batch size of one gets past a refused message`; `the interval sends a part-full batch`; `an off route keeps what waits and sends it when it is on again`; `the counts survive a restart`
- [ ] Implement; `go test -race`
- [ ] Mutations: acknowledge before sending; set aside without another being accepted; reset the wait after each failure
- [ ] Commit

### Task B3: the formats and three destinations

**Files:** create `format.go`, `dest/mqtt.go`, `dest/webhook.go`, `dest/postgres.go` and their tests.

| | Sends | Refused means | Settings |
| --- | --- | --- | --- |
| MQTT | one message per value to `<prefix>/<path>` at QoS 1, retained; an empty one for a cleared topic | the broker answers that message with payload format invalid or topic name invalid, or it is larger than the broker's stated maximum | broker, prefix, username, password |
| Webhook | `POST` of a JSON list, even for one value. Any 2xx is accepted. Redirects are not followed | 400, 413, 422 | address, no sign-in, basic, or bearer token |
| PostgreSQL | one transaction per batch into one table | SQLSTATE class 22 or 23 | host, port, database, table (`uns_values`), username, password |

Envelope is our message, with its `topic` added where the destination does not already carry it (webhook, Kafka). Flat is `{path, value, ts, quality}`. PostgreSQL has columns, so it has no format:

```sql
CREATE TABLE IF NOT EXISTS uns_values (
  topic TEXT, ts TIMESTAMPTZ, seq BIGINT, number NUMERIC, text TEXT, quality TEXT, unit TEXT,
  PRIMARY KEY (topic, ts, seq)
);  -- INSERT … ON CONFLICT DO NOTHING, so a second delivery adds nothing
```

`number` holds numbers, and 1 or 0 for yes and no; `text` holds text; a message without `seq` is stored as 0. The table name is one or two identifiers matching `^[a-z_][a-z0-9_]{0,62}$`.

- [ ] Failing tests: 9223372036854775807 arrives exactly in each format and in `number`; a null value and a stale one keep their quality; an events topic is not a value (D7); a cleared topic (Review Focus 3); a batch sent twice is stored once; text holding `\u0000` is refused and its neighbours are stored; 401, 404, a redirect and a missing table are the destination's trouble, not the message's; `Check` on PostgreSQL finds a missing right to insert and leaves no table behind; an unencrypted address is refused unless accepted; a private authority's certificate is accepted when given and refused when not
- [ ] Implement. The PostgreSQL tests are tagged `integration` and use the test database container
- [ ] Mutations: read values as `float64`; treat 401 as `Refused`; drop `ON CONFLICT`
- [ ] Commit

### Task B4: taking messages in

**Files:** create `service.go`, `service_test.go`; modify `gateway/mqtt/mqtt.go` (manual acknowledgement, session length and "session present" as options; the runtime's behaviour does not change), `cmd/egress/main.go`.

**Produces:** `Service.Apply(cfg) error` and `Service.Take(msg)`. Messages are written in groups of up to 500 or 100 ms, one write per route and group.

- [ ] Failing tests against a real mosquitto: `a message is acknowledged only once it is on disk`; `messages that arrive before the configuration go to the routes of the last one` (Review Focus 1: the last good configuration is kept on disk and loaded first); `a new route gets current values and the others do not get them again`; `a lost session gives every route the current values`; `two overlapping routes each get one copy`; `a deleted route's queue is removed, an off one's is kept`; `a configuration that is not valid changes nothing`; `a full disk stops acknowledging`
- [ ] Implement. egress answers Test on `discover/egress/request` and `/response`, with its own two schemas, `destination-test-request` and `destination-test-response {gateway_id, correlation_id, ok, error}`, so that control's existing `Pending` matches the answers
- [ ] Mutations: acknowledge first; skip loading the last configuration
- [ ] Commit

### Task B5: control

**Files:** create `integrations/{mod,store,http}.rs`, `engine/crates/control/tests/integrations_http.rs`; modify `endpoints.rs` (label `Integrations`), `cache.rs`, `connections/{store,http}.rs`, `runtimes.rs`, `overview.rs`, `discover.rs`, `main.rs`, and `Action` in `engine/crates/modelling/src/schema.rs`.

**Produces:** tables `destinations (id, name, kind, settings, sealed_password, version, …)` and `routes (id, name, destination_id, filter, format, batch_size, interval_ms, enabled, version, …)`; `compile(&[Destination], &[Route], revision) -> Value`; `status(&Route, …) -> Status`. A route's key is `r<id>`, which is never used again, so a queue never gets another route's data.

| Endpoint | Needs |
| --- | --- |
| `GET`, `POST /v1/destinations`; `GET`, `PUT`, `DELETE /v1/destinations/{id}`; `POST /v1/destinations:test` | `DataRead` to read, `ConnectionWrite` for the rest |
| `GET`, `POST /v1/routes`; `GET`, `PUT`, `DELETE /v1/routes/{id}` | the same |

A route's status is one of `off`, `pending`, `refused`, `not_running` (egress is silent), `failing` (with the reason and since when), `catching_up` (the oldest has waited 30 s longer than its interval) and `sending`. Beside it: `waiting`, `delay_s`, `delivered_at`, `set_aside`, `dropped`.

- [ ] Failing tests: every compiled document validates; both tables are read and `wanted` marked in one statement each, as for connections; a stale `version` answers 409; a filter outside the site, or with `#` or `+` in the wrong place, is refused; deleting a destination that routes use answers 409 with their names, and with `?confirm=true` deletes both; the password must be typed again when the address changes, for saving and for Test (Review Focus 5); correcting an address keeps the route's key, and with it its queue (Review Focus 2); a viewer and the audit trail see only a webhook's host (D9); one test per status, in the order above
- [ ] Failing tests for "not a runtime": `egress` is not in `/v1/runtimes` or the overview's runtimes, is not sent a runtime's document, and no device can be given it as a runtime
- [ ] Implement
- [ ] Mutations: leave `egress` in `unpublished`; return the whole address to a viewer
- [ ] Commit

### Task B6: the outage, for real

**Files:** `e2e/integrations_test.go`, `deploy/compose.test.yml`.

- [ ] `TestAnOutageLosesNothing`: over the API, route `demo/lab/#` to a webhook on the host and to a second database on the test server (the test stack alone puts egress on the default network for this). Stop the webhook, keep values coming, restart egress in the middle, start the webhook again. Both hold every `(topic, ts, seq)` that history has for that time; the database's route never fell behind
- [ ] It fails when the worker acknowledges before sending
- [ ] Commit

## Part C: the console

B and C ship together: B alone has no screen.

### Task C1: Integrations

**Files:** create `web/src/lib/integration.ts` and its test, `web/src/data/useIntegrations.ts`, `web/src/components/integrations/{Integrations,NewRoute,RoutePage,DestinationPage,DestinationForm,WhatToSend}.tsx`; modify `route.ts`, `Sidebar.tsx`, `App.tsx`, `lib/api.ts`.

Addresses: `/integrations`, `/integrations/new`, `/integrations/routes/{id}`, `/integrations/destinations/{id}`. The sidebar link is under Lines.

- [ ] Failing tests in `integration.ts`: what each kind asks for and its defaults; the address as typed, read the way a device's is; problems beside their fields; `filterOf(folder | tag)`; how many tags a filter covers now; a word and colour for each status; the delay in words; reasons in plain words, sharing `plainly`
- [ ] The list. Each route: name, what it sends, where to, state, delay, waiting, last error. Below it, the destinations. Empty, it says what this is for and has one button, **Send data somewhere**
- [ ] Adding, one question at a time: where to (one there is, or a new one with Test), what (a folder or a tag from the tree, with the number of tags), name. Format, batch size and interval are under Advanced with their defaults
- [ ] A route's page: state and reason, the same settings, turn off or on, delete. Set-aside and dropped counts appear only when they are not zero, each with a sentence on what it means. It says that events are not sent (D7), and that values which change while a route is off are not sent later
- [ ] A viewer sees everything and changes nothing
- [ ] Mutations on `integration.ts`; commit

### Task C2: the whole way through

- [ ] In a browser, from an empty install with a device and a line: send a folder to a webhook and to PostgreSQL, stop the webhook, see the route fail with a reason and its delay grow, start it, see it catch up. No terminal but for the webhook itself
- [ ] `README.md`, `CLAUDE.md` (known gaps) and the strategy's Phase 3 say what is now true
- [ ] Commit; show the screens to Harsh before the pull request

## Part D: Kafka

### Task D1: a fourth kind

**Files:** create `gateway/internal/egress/dest/kafka.go` and its test; modify `egress-config.schema.json`, `integrations/mod.rs`, `web/src/lib/integration.ts`.

Settings: brokers, topic, encryption, and sign-in with PLAIN or SCRAM-SHA-256 or -512. The record's key is the path, so one tag stays in order within a partition; the value is the chosen format, one record per tag value. `RECORD_TOO_LARGE` and `INVALID_RECORD` are `Refused`. Test looks the topic up and sends nothing.

- [ ] Failing tests against franz-go's `kfake`: key and value; a broker that goes away and comes back; a record that is too large is set aside; a missing topic is the destination's trouble
- [ ] Implement; the console's form gains the kind from `integration.ts` alone
- [ ] Once by hand against a real broker, with encryption and sign-in, and the result written in the pull request
- [ ] Commit

## Not in this plan

- Slack and Teams messages, and alarms: Phase 4, which reuses the webhook destination.
- Sending stored history again, and transforms on the way out.
- Events in routes (D7).
- S3, Parquet and Snowflake: Phase 7.
