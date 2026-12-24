# Phase 2: Connections Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** From an empty install, a person connects a device, picks signals, models a line and sees values in the tree, without leaving the browser.

**Architecture:** Three parts, each its own pull request, each useful alone. **A** makes the engine adopt an activated line while it runs. **B** stores connections and signals in Postgres and has control compile the gateway's configuration from them; the gateway learns to treat its sources one by one. **C** is the console: Connect, Model, Explore, Admin.

**Tech stack:** Rust (modelling, control), Go (gateway), React, Postgres, MQTT 5.

**Spec:** `docs/strategy/2026-12-21-platform-parity.md`, Phase 2 and decisions 1 to 3.

## Global Constraints

- A person configures a *Connection*. The word "gateway" appears on no screen for adding a device; it is "runtime", and only under Admin.
- Postgres is the source of truth for connections and models. The retained `config/<runtime>/desired` message is derived from it.
- `raw/<runtime>/<connection key>/<tag>` is the lineage a model refers to, so a connection's key never changes after it is created.
- Schema rules in `CLAUDE.md`: no `oneOf`, no `if/then`, no cross-file `$ref`, no rule about an optional array being present.
- A test that cannot fail is not a test: each task ends with a mutation that its tests catch.
- KPIs get no new surface and no continuity work.

## What the code says that the strategy did not

1. **The gateway applies a configuration all or nothing.** `supervisor.start` stops every source, starts the new set, and rolls back if any one has not connected in 20 s. With one source per configuration that is a safe deploy. With twenty connections on one runtime, one PLC that is switched off stops anybody adding or changing any other, and every change interrupts all twenty. The strategy's "keep the data plane as is" cannot hold here. Task B1 changes it.
2. **The last connection cannot be removed.** `sources` has `minItems: 1`, and `config.Validate` repeats it.
3. **A device password can only be an environment variable on the gateway.** That is a terminal. Task B3.
4. **An unencrypted device is refused unless `deploy/.env` says otherwise.** Also a terminal. Task B4.
5. **Browsing is not a connection test for every protocol.** Modbus refuses to browse. Task B5.

## Decisions

| | Decision | Why | If wrong |
| --- | --- | --- | --- |
| D1 | The engine asks Postgres every 2 s which revisions are active | A poll cannot be missed. `LISTEN/NOTIFY` is lost with the connection and needs a poll behind it anyway. | One small query every 2 s |
| D2 | A line adopted while running starts clean: no replay, no KPI window carried over. Only each topic's `seq` carries on. | Contextualisation has nothing to carry (control API design, 5.1). `seq` has to continue or history drops rows as duplicates. | A KPI window restarts, which activation already warns about |
| D3 | A new line gets its first values by subscribing again, which makes the broker hand over every retained reading | A value read from Postgres can be seconds old, and a tag that changed in between would stay wrong until its next change | One burst of retained messages per activation |
| D4 | A topic no line publishes any more is cleared from the broker | Otherwise its last value sits in the tree looking live | None: history keeps it |
| D5 | A runtime applies a valid configuration at once and reports each source's state in health | One broken device must not hold back the others | A bad address shows as "not connected" on its own connection, not as a refused deploy |
| D6 | Passwords are sealed (AES-256-GCM) by control with a key `init` makes, which only control and the runtime can read | The database, the retained message, a backup and the audit trail never hold a password | A lost key means typing passwords again |
| D7 | "This device offers no encryption" is a tick on the connection, recorded in the audit trail | A person can see and decide it where it matters. The `.env` switch goes. | An editor can accept an unencrypted device; before, only whoever held the server could |
| D8 | A runtime's configuration is republished only when a connection on it changes, from a `dirty` mark set in the same transaction | The test stack publishes configurations directly and must not be fought | A configuration changed outside the platform stays until the next edit |

## Review Focus

- A connection is changed twice quickly, or by two people: neither edit is lost, and the runtime ends on the newer.
- Control stops between saving a connection and publishing it: the change still reaches the runtime after it starts.
- The database is unreachable while the engine is running: the lines it has keep running.
- A new line's raw topics include one whose gateway is offline: its values must not look live.
- A connection whose signals a running line uses is deleted: the person is told which line, first.

---

## Part A: an activated line runs at once

### Task A1: the router changes its models while it runs

**Files:** modify `engine/crates/modelling/src/router.rs`; test `engine/crates/modelling/tests/adopt.rs` (new).

**Produces:** `Router::adopt(&mut self, models: Vec<Model>, seqs: HashMap<String, i64>, now: DateTime<Utc>) -> Vec<Message>`. `models` is the whole set to run. Returns the empty retained messages of D4.

- [x] Failing tests: `a_line_added_while_running_publishes_its_next_reading`; `a_line_that_stays_is_not_disturbed`; `a_line_removed_stops_publishing`; `a_topic_nobody_publishes_any_more_is_cleared`; `a_new_revision_carries_on_each_topics_seq`; `an_older_revision_brought_back_does_not_reuse_a_seq`; `asking_the_broker_again_does_not_republish_what_has_not_changed`; `a_gateway_that_is_offline_does_not_make_a_new_lines_values_look_live`
- [x] Implement; the whole crate's tests pass
- [x] Mutations: skip the seq carry; clear shared topics; rebuild a line that stays
- [x] Commit

### Task A2: the engine notices

**Files:** modify `service.rs`, `schema.rs`, `main.rs`, `broker.rs` in `engine/crates/modelling/src`; test `tests/service.rs`, `tests/adopt.rs`.

**Produces:** `service::accept(Vec<Model>) -> (Vec<Model>, u64)`, used by `boot` and by the watcher; `schema::active_revisions(&Client) -> Result<Vec<String>, ModelError>`; `service::Watcher::poll(&mut self, &Client) -> Result<Option<Adoption>, BootError>`.

- [x] Failing tests, `#[ignore]`d for the database: `activating_a_line_is_noticed_once`; `a_line_that_cannot_run_does_not_stop_the_others`. No database: `accept_refuses_a_second_writer_to_a_topic`
- [x] A watcher task with its own database connection hands adoptions to the processing task, which saves checkpoints, adopts, publishes and subscribes again. Health is published at once, not at the next 10 s
- [x] Commit

### Task A3: the words, and the whole way through

**Files:** `web/src/lib/lines.ts`, `web/src/components/{ModelForm,Lines}.tsx`, `engine/crates/control/src/write.rs`, `schemas/health.schema.json` and what it generates, `CLAUDE.md`; test `web/src/lib/lines.test.ts`, `e2e/modelling_test.go`.

- [x] Nothing tells a person to restart the engine. "Behind" and "not running" say it takes a few seconds, and that the engine's log says why if it stays
- [x] `TestModellingAdoptsAnActivatedLine`: draft and activate over the API, then see the value on the UNS topic, with the engine's start time unchanged
- [x] Commit

## Part B: connections

### Task B1: a runtime treats its sources one by one (D5)

**Files:** `gateway/cmd/gateway/supervisor.go`, `gateway/internal/config/{apply,config}.go`, `schemas/gateway-config.schema.json` (`sources` may be empty).

- [x] A source whose settings did not change keeps its session through an apply; a changed one restarts; a removed one stops
- [x] A source that does not connect leaves the revision applied and shows `connected: false` in health
- [x] An empty `sources` stops collecting, is reported applied and is cached
- [x] The tests that pin rollback change to pin this; a configuration that is not valid is still refused whole

### Task B2: `connections` and `signals`

**Files:** create `engine/crates/control/src/connections/{mod,store,compile,http}.rs`; modify `http.rs`, `main.rs`.

**Produces:** tables `connections (id, runtime, key, name, protocol, settings, signals, enabled, version, …)` and `runtimes (id, wanted, published, revision)`. Signals are in the connection's row, and a runtime is waiting while `published < wanted`: the service shares one database connection between requests, so what must be saved together is one statement; `compile(runtime, &[Connection], revision) -> Value`, a pure function.

- [x] `GET/POST /v1/connections`, `GET/PUT/DELETE /v1/connections/{id}`. A stale `version` answers 409
- [x] Every compiled document validates with `contracts::shape::validate_document`. A connection that is off, or has no signals yet, is left out
- [x] Saving marks the runtime dirty in the same transaction; a publisher clears the mark once the broker has handed the document back
- [x] Deleting, or dropping a signal, answers with the lines that use it unless `?confirm=true`
- [x] `PUT /v1/gateways/{id}/config` answers 409 for a runtime that has connections

### Task B3: device passwords (D6)

**Files:** `deploy/init/init.sh`, `schemas/gateway-config.schema.json` and `discovery-request.schema.json` (`password_sealed` beside `password_env`), `gateway/internal/seal`, `engine/crates/control/src/seal.rs`.

- [x] One set of vectors, sealed in Rust and opened in Go
- [x] No reply, log line, audit row or retained message contains the password. The API says only `has_password`
- [x] The sealed form is not shown or accepted either, and a stored password has to be typed again when the address, username or encryption changes. Otherwise anybody who may edit a connection could point it at a machine of their own and have the runtime hand the password over

### Task B4: accepting an unencrypted device (D7)

- [x] `allow_unencrypted` on the OPC UA and MQTT settings. Without it an unencrypted connection is refused before it is saved, with a sentence that names the tick

### Task B5: Test connection

- [x] `mode: "connect"` on the discovery request: opens a session, or a TCP connection for Modbus, and answers without listing anything. `POST /v1/connections:test`, before anything is saved

### Task B6: existing gateway configurations become connections

- [x] On first start with no connections, each retained `desired` is imported once: a connection per source, keyed by its `source_id`, so no line's lineage changes. Compiling the result gives the same document back

## Part C: the console

B and C ship together. After B alone there is no way in the console to accept an unencrypted device, and the old gateway form is refused for a runtime that has connections.

### Task C1: Connect, Model, Explore, Admin

- [x] A router with an address per page, so reload and Back work. Gateways moves under Admin as "Runtimes", read only

### Task C2: New connection

- [x] Catalogue of three protocols, then settings, Test, browse and pick signals, save and start. Connections list with status. (Why a device is not connected is said by Test connection; health does not carry the reason yet.)
- [x] Simple before complete. The first person to use the gateway form found it confusing (24 December 2026), so this one is judged by that:
  - One step on the screen at a time: what kind of device, where it is, what to collect, a name.
  - A step asks only for what has no sensible default. For OPC UA that is the address. Sampling, queues, timeouts and unit ids are under "Advanced", closed, with their defaults shown.
  - Plain words: "Address" and "Encryption", not "Endpoint", "Security policy" and "Security mode". No revision, source id or environment variable anywhere.
  - Signals are picked from a list, by name. Typing a node id is the way out, not the way in.
  - A refusal appears beside the field it is about, and says what to do.

### Task C3: a connection's signals in the line editor

- [x] Attributes are suggested from signals, bringing their name and unit

### Task C4: a stale tag names its cause

- [x] A stale branch says which connection is down and since when

### Task C5: the whole way through

- [x] In a browser, from an empty install: connect the test OPC UA server, pick two signals, model a line, see both values. No terminal
