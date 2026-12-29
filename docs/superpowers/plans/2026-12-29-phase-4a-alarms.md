# Phase 4a: Alerts and Alarms Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Somebody is told when a device drops out, when data stops, or when a tag goes where it should not; they see it in the console, acknowledge it, and find it again later.

**Architecture:** Three parts. **A** repairs what alarms would stand on. **B** is a new Rust service, `alarms`: it reads the tree and the health messages with a kept session, compares them with rules from Postgres, and stores what it finds before it acknowledges a message. Notices go to `egress`, which delivers them with the queues it has. **C** is the console. A is a pull request of its own; B and C ship together. OPC UA alarms, export/import and backup are [Phase 4b](2026-12-29-phase-4b-opcua-alarms-and-backup.md).

**Tech stack:** Rust (alarms, control, engine), Go (egress), React, Postgres, MQTT 5. New Go module: `wneessen/go-mail` (MIT), for email.

**Spec:** `docs/strategy/2026-12-21-platform-parity.md`, Phase 4, items 1 to 3 and connection history.

## Words

An **alarm** is one occurrence: it began, perhaps ended, and perhaps somebody acknowledged it. A **rule** says when there is one. A **code table** says what the numbers or bits of an alarm word mean. A **notice** is the message sent when an alarm begins or ends. On screen, alarms from tags are under **Machines** and those about devices under **Platform**.

## Global Constraints

- An alarm is in the database before the message that caused it is acknowledged. A restart of any service neither loses one nor makes a second.
- An alarm's times are event times. What arrives late enters the history and notifies nobody, except as D4 says.
- Alarms can be wrong, slow or down without history being any of these.
- Integers stay exact: a bit or a code is never read from a float.
- No notice, log line or audit row holds a password or a webhook's address.
- Product compose: Docker only, no fixed credential, no new published port. An install from before this phase gets what it needs on update.
- Schema rules in `CLAUDE.md`: no `oneOf`, no `if/then`, no cross-file `$ref`, no rule about an optional array being present.
- The console says "device" and "line". The names of programs appear only under Admin.
- **Tests:** a few per task, on what would lose an alarm, invent one, or tell the wrong people. One run each; mutations only where named below; the full suite once per pull request.

## What the code says that the strategy did not

1. **Lateness cannot be judged from `ts`.** It is the device's clock. A PLC two hours behind would make every alarm "late", and nobody would ever be told. The raw message says when the runtime read the value (`gw_ts`); the modelled one drops it. Task A2.
2. **An engine restart keeps only the newest value of each tag** (`router.rs`, `pending_state`). An alarm that came and went meanwhile would never be seen, and since Phase 3 a route misses those values too. Events have the same defect ([ADR 0004](../../decisions/0004-events-are-not-replayed.md)). Task A3.
3. **The historian takes every topic it does not know for a value.** Each notice would count as a decode error. Task B1.
4. **Values arrive when they change.** A device that is silent may be fine, so "data stopped" cannot be on by itself. See D7.

## Decisions

| | Decision | Why | If wrong |
| --- | --- | --- | --- |
| D1 | A service of its own, not a part of the historian or the engine | A bad rule must not be able to stop history. The engine rebuilds from history on restart and is made not to repeat itself, the opposite of what an alarm needs | One more container, about 20 MB of memory |
| D2 | Rules have a table of their own, by tag. They are not in the line's model | Limits change often. In the model each change would be a new revision of the line | A renamed tag leaves its rule behind; the rule then says that its tag is gone |
| D3 | Late is judged by `gw_ts`: more than 60 s before it is handled | It is this side's clock, and covers a runtime catching up, a slow engine and a restart of `alarms` alike | Installs on machines with different clocks need them set, as they do already |
| D4 | An alarm that began while nobody could be told, and is **still on** once its tag is up to date, is announced once, with its real start | Otherwise an outage hides exactly the alarms that matter | One notice more than the strategy's words allow |
| D5 | A tag that goes stale or bad neither begins nor ends an alarm | Not knowing is not the same as normal | An alarm stays open while a device is away, and says so |
| D6 | Three severities: critical, warning, info. An alarm is finished when it is over **and** acknowledged; info needs no acknowledging | Enough to choose who is told | A fourth is a word in a list |
| D7 | "Disconnected" is on for every device, after 60 s. "Data stopped" is off until somebody gives a device a number of minutes | See 4 above. A false alarm every night teaches people to ignore the page | Nobody turns it on; the device's page offers it |
| D8 | When a runtime stops, that is one alarm, not one for each of its devices | 50 messages for one cause hide the cause | None seen |
| D9 | Admins and editors acknowledge, viewers do not. It is a permission of its own, `alarm:acknowledge` | It takes responsibility for something | Agreed with Harsh on 29 December 2026. One line in `role.rs` to change |
| D10 | Notices go to email, webhooks (JSON, Slack or Teams) and MQTT brokers, not to PostgreSQL. Email is a fourth kind of destination and carries alarms only | Harsh asked for a mail server on 29 December 2026. As a destination it gets the queue, Test, the encrypted password and the status page for nothing | An install without a mail server uses the others, and the console itself |
| D11 | Finished alarms are kept for one year, whatever the history's own limit is | They are few, and people compare months | A constant |

## Review Focus

1. `alarms` is stopped for an hour while alarms begin and end: history has them all, the one still on is announced once, and the others are not. Task B3.
2. `alarms` is not running, and the console shows an empty list: it must say that nothing is being watched, not that all is well. Task C1.
3. A rule is changed or deleted, or its tag retired, while its alarm is on: the alarm ends with that reason and does not stay open for ever. Task B2.
4. A value flickers around its limit, or a code word changes from 417 to 500 without passing 0: no storm in the first case; one ends and another begins in the second. Task B2.
5. Slack answers "too many requests" during a flood: notices wait and go together, and none is thrown away. Task B6.

---

## Part A: what alarms stand on

### Task A1: what the Phase 3 review left

**Files:** `engine/crates/control/src/connections/{mod,http}.rs`; `gateway/cmd/egress/main.go`, `gateway/internal/egress/{service,route}.go`; `web/src/lib/integration.ts`.

- [ ] Failing test `a_refused_device_does_not_put_a_password_in_the_trail`: `opc.tcp://user:s3cret@plc:4840`, `mqtts://user:s3cret@broker` and an unknown setting that holds one, for saving and for Test. The refusal's words and the stored document both
- [ ] Implement as `integrations::settings_without_secrets` does: only known settings, addresses without what stands before the host
- [ ] egress takes nothing from the broker until a configuration has been applied; `TestNothingIsAcknowledgedBeforeTheFirstConfiguration`
- [ ] `delivered_at` is stored beside the queue's counts, so "Nothing sent yet" is true. A certificate that is not one says so
- [ ] Commit

### Task A2: a modelled value says when it was read

**Files:** `schemas/uns-envelope.schema.json` and what it generates; `engine/crates/modelling/src/{transform,router,publish,replay}.rs`; one line in the README's table of what another system receives.

**Produces:** optional `gw_ts` in the envelope: when the runtime read the value, by this side's clock. A value the engine rebuilt from history carries the time it was stored.

- [ ] Failing test: a raw message's `gw_ts` arrives unchanged in the state message, for a value whose `ts` is two hours old; a message marked stale keeps the last one
- [ ] Implement; the historian and egress accept the field and need no change beyond the types
- [ ] Commit

### Task A3: an engine restart keeps every value and every event

**Files:** `engine/crates/modelling/src/{router,service,checkpoint}.rs`, `docs/decisions/0004-events-are-not-replayed.md`, `e2e/modelling_test.go`.

**Produces:** a replay leg knows whether it closes a **gap** (there was a checkpoint) or is a **rebuild** (there was none). In a gap, states and events are kept in order and published once the engine publishes; in a rebuild, only the newest state is, as today. At most 100,000 are kept; beyond that the oldest go and are counted in a metric.

- [ ] Failing tests: `a_restart_publishes_every_state_of_the_gap_in_order`, `a_restart_publishes_the_events_of_the_gap_once`, `a_rebuild_publishes_no_old_event`
- [ ] Implement; ADR 0004 becomes "Fixed", with how
- [ ] The restart drill in `e2e/modelling_test.go` also counts the events and the states, not only the KPI
- [ ] Mutation: treat a gap as a rebuild
- [ ] Commit

---

## Part B: the service

| File | Responsibility |
| --- | --- |
| `engine/crates/alarms/src/rule.rs` | One rule against one value: pure |
| `engine/crates/alarms/src/watch.rs` | All rules, tags and devices: what begins, ends and is announced. Pure, with the clock handed in |
| `engine/crates/alarms/src/store.rs` | Tables and transactions; control uses it too |
| `engine/crates/alarms/src/main.rs` | Broker, database, rules read again every 2 s, health and metrics |
| `engine/crates/control/src/alarms/{mod,http}.rs` | The API |

### Task B1: an `alarms` service in every install that watches nothing yet

**Files:** create the crate; modify `deploy/release/engine.Dockerfile`, `deploy/alarms.Dockerfile`, `deploy/compose.yml`, `deploy/compose.test.yml`, `deploy/init/{init.sh,test.sh}`, `deploy/mosquitto/acl.template`, `Makefile`, `engine/crates/historian/src/decode.rs`, `README.md`.

**Produces:** the client `alarms`: reads `<site>/#` and `_meta/+/health`, writes `_alarm/notice` and its own health. Metrics on `:9107`. Tables, made by `alarms::store::ensure_schema`:

- `code_tables`: `name`, `reads` (`number` or `bits`), `entries` (a list of `{code, text, severity?}`), version and who, as for `destinations`
- `alarm_rules`: `name`, `kind`, `tag` or `connection_id`, `limit_value`, `deadband`, `delay_s`, `bit`, `code_table_id`, `severity`, `message`, `enabled`, version and who
- `alarms`: `rule_id` (null once the rule is deleted), `about` (`tag`, `device`, `runtime`), `subject`, `code`, `severity`, `message`, `value`, `began_at`, `ended_at`, `end_reason`, `late`, `announced_at`, `acked_at`, `acked_by`, `comment`. At most one open per rule and code: a partial unique index
- `alarm_state`: per rule and code, since when the condition holds and the last time handled
- `alarm_notices`: what is still to be published

- [ ] Failing tests: `deploy/init/test.sh` (an install without `alarms` gains its certificate and changes nothing else; the rights are the four above); the historian ignores `_alarm/`
- [ ] Implement; `TestCleanInstall` finds it healthy and sees that it reads only its own secrets
- [ ] Commit

### Task B2: when there is an alarm

**Files:** `rule.rs`, `watch.rs`, with their tests.

**Produces:**

```rust
pub enum Kind { Above, Below, On, Off, Bit, Codes, NoData }
/// What is wrong now. Empty: nothing. One entry for most kinds; one per bit or code for `Codes`.
pub fn wrong(rule: &Rule, codes: Option<&CodeTable>, value: &Value, open: &BTreeSet<i64>) -> BTreeSet<i64>;

impl Watch {
    pub fn rules(&mut self, all: Vec<Rule>, tables: Vec<CodeTable>, now: DateTime<Utc>) -> Vec<Change>;
    pub fn value(&mut self, tag: &str, v: &Reading, now: DateTime<Utc>) -> Vec<Change>;
    pub fn health(&mut self, service: &str, h: &Health, now: DateTime<Utc>) -> Vec<Change>;
    pub fn tick(&mut self, now: DateTime<Utc>) -> Vec<Change>;
}
pub enum Change { Pending(..), Began(..), Ended(..), Announce(..) }
```

- **Above, below:** ends only when the value is back by more than the deadband. **Codes by number:** any code but 0 is an alarm of its own, also one the table does not have ("Code 500, not in the table"). **By bits:** one alarm per bit that is on.
- **Delay:** the condition must hold that long. It is counted from the first value that showed it, and `tick` ends the wait when no further value comes. Not while the tag is stale.
- **Announcing:** at once when the value is live (D3). For a late one, when a live value still shows it, or 30 s after its tag's last message (D4). An alarm that was announced also announces its end.
- **A rule changed, turned off or deleted, or its tag's topic cleared:** its open alarms end, with that reason. A new or changed rule is tried on the value its tag has now.

- [ ] Failing tests, as one table of rule, values and expected alarms: each kind, with the edges of Review Focus 4; the bits 0, 53 and 63 of a 64-bit word; a pulse shorter than the delay; a value that never repeats and outlasts the delay; stale in the middle; a PLC clock two hours behind, announced at once
- [ ] Failing tests for late data: began and ended in a backfill is stored and not announced; still on at its end is announced once, with the old start
- [ ] Implement
- [ ] Mutations: judge late by `ts`; end an alarm when its tag goes stale
- [ ] Commit

### Task B3: none lost, none twice

**Files:** `store.rs`, `main.rs`; `e2e/alarms_test.go`.

A message is acknowledged after the transaction that holds its changes. One without changes costs no transaction. Notices are written in that transaction and published afterwards, then marked; a crash in between publishes one again with the same `id` and `state`.

- [ ] Failing test against a database: the same messages twice make the same alarms; an acknowledgement made by a person during a write is kept
- [ ] Failing `TestAlarmsSurviveBeingAway` (Review Focus 1): 200 alarms begin and end and one stays on while `alarms` is stopped, and it is killed once more while catching up
- [ ] Implement, with the historian's way of keeping the poll loop free
- [ ] Mutation: acknowledge first
- [ ] Commit

### Task B4: a device that is gone

**Files:** `watch.rs`, `store.rs`; `schemas/health.schema.json` (`sourceHealth.last_value`, optional); `gateway/cmd/gateway/supervisor.go`, `gateway/internal/health/health.go`.

- [ ] Failing tests: disconnected for 59 s is nothing and for 60 s is an alarm, with the reason Phase 3 brought; back again ends it; a device that is turned off or deleted ends it with that reason; a runtime that is offline or silent for 60 s is one alarm and its devices none (D8), and when it is back only devices that are really away have one; no value for the minutes given is an alarm, counted from the last value or from connecting, whichever is later
- [ ] Every disconnection of 60 s or more is thereby a row in `alarms`: this is the device's history
- [ ] Implement
- [ ] Commit

### Task B5: the API

**Files:** `engine/crates/control/src/alarms/{mod,http}.rs`, `endpoints.rs` (label `Alarms`), `identity/role.rs`, `connections/http.rs`, `openapi` examples.

| Endpoint | Permission |
| --- | --- |
| `GET /v1/alarms?open=true` and `?from=&to=&subject=&about=&before=<id>`: 100 at a time, newest first, with `watching: {ok, since}` | `data:read` |
| `POST /v1/alarms/{id}/acknowledge` `{comment?}`, and `POST /v1/alarms:acknowledge` `{ids}` | `alarm:acknowledge` |
| `GET, POST /v1/alarm-rules`, `GET, PUT, DELETE /v1/alarm-rules/{id}` | read `data:read`, write `line:write` |
| `GET, POST /v1/code-tables`, `GET, PUT, DELETE /v1/code-tables/{id}`; one in use is refused with the names of its rules | the same |

- [ ] Failing tests: a viewer cannot acknowledge; acknowledging twice keeps the first name and time; a rule on a tag no line has, a limit for a boolean tag, a bit above 63 or a code table with a code twice is refused in words; `watching.ok` is false when the health of `alarms` is older than 30 s or offline; changes are in the audit trail
- [ ] Implement
- [ ] Commit

### Task B6: somebody is told

**Files:** `schemas/alarm-notice.schema.json`, `schemas/egress-config.schema.json` (`route.carries: "values" | "alarms"`, `least_severity`, formats `slack` and `teams`); `gateway/internal/egress/{service,format,route}.go`, `gateway/internal/egress/dest/webhook.go`; `engine/crates/control/src/integrations/`; ACL: egress reads `_alarm/notice`.

**Produces:** the notice `{id, state: "began" | "ended", about, subject, severity, message, value, began_at, ended_at, late}`. A route that carries alarms has no filter, a least severity, and "also when it is over" (on by default).

- **Slack:** `{"text"}` with one line per notice. **Teams:** a message with one Adaptive Card; the older message cards were retired with the Office 365 connectors. **JSON:** a list of notices. To a broker: `[<prefix>/]_alarm/notice`.
- One line reads: `CRITICAL · Oven 2 temperature is above 80 (82.4) · since 10:02 UTC`. What a person typed as the message replaces the middle, and is escaped for where it goes.
- A new alarms route starts with nothing, unlike one for values.

- [ ] Failing tests: 429 is the destination's trouble, never a refused message, and `Retry-After` is waited for, up to 5 minutes; 30 notices make one post; `<!channel>` in a tag's name or message pings nobody; severity and "ended" are filtered; a values route gets no notice, nor an alarms route a value; Test for Slack or Teams sends a short "Test from <site>", because both refuse an empty list
- [ ] Implement
- [ ] Commit

### Task B7: email

**Files:** `schemas/egress-config.schema.json` (`email_destination`), `gateway/internal/egress/dest/email.go` and its test, `gateway/internal/contracts/egress.go`, `engine/crates/control/src/integrations/mod.rs`, `gateway/go.mod`.

**Produces:** the kind `email`: `{host, port = 587, security: "starttls" | "tls", username?, from, to: [1 to 50 addresses], ca_certificate?, allow_unencrypted?}`, and a password beside it like the others. Port 465 suggests `tls`. Without encryption only when somebody accepts it; STARTTLS is required, never "if offered".

- One mail for all notices of a batch, to every address, in text and in HTML. The subject is the notice itself when there is one, and "5 alarms at plant-1" when there are more. A route to email waits 10 s for more by default.
- Test connects, signs in and sends a short mail to the addresses: a mail server that accepts a sign-in can still refuse the sender.
- 4xx from the server is its trouble and is tried again. 5xx about one address does not keep the others from getting the mail. 5xx about the message is a refusal.

- [ ] Failing tests against a small SMTP server in the test: the two kinds of encryption, and a server that offers none is refused; sign-in; the password goes nowhere before encryption; one bad address among three; line breaks in a tag's name or message add no header; values cannot be routed to email
- [ ] Implement
- [ ] Commit

---

## Part C: the console

### Task C1: the Alarms page

**Files:** `web/src/lib/alarms.ts` and its test, `web/src/data/useAlarms.ts`, `web/src/components/alarms/{Alarms,Open,History,AlarmRow}.tsx`; `App.tsx`, `lib/route.ts`, `Icon.tsx`, `styles.css`.

`/alarms`, with tabs **Now**, **History**, **Rules**, **Codes**, **Notifications**. The sidebar shows how many are open and not acknowledged.

- [ ] Failing tests in `lib/alarms.ts`: order (not acknowledged first, then severity, then newest), words and colours, how long, the three empty states: nothing is wrong, no rules yet, not watching
- [ ] **Now:** Machines, then Platform. Each: severity, what, value, since, and **Acknowledge** with an optional comment, or all that are shown at once. An alarm whose tag is stale says that its value is not known since then
- [ ] A bar across the page when nothing is being watched (Review Focus 2)
- [ ] **History:** by time, device or tag; began, ended, how long, who acknowledged it and what they wrote; "arrived late" where it did
- [ ] Commit

### Task C2: rules and codes

**Files:** `web/src/components/alarms/{Rules,RuleForm,Codes,CodeForm}.tsx`; `TagDetail.tsx`.

- [ ] Failing tests: which kinds a tag's type allows; what is typed becomes what the API takes, and back; reading a pasted list of codes, from a spreadsheet or with `;` or `,`, with the lines it could not read; the sentence a rule makes
- [ ] A rule is one short form: the tag from the tree, when, how serious. Deadband, delay and own message are under Advanced. It shows its sentence, "Critical when temperature is above 80", and the tag's value now, and whether that would be an alarm
- [ ] **Add an alarm** on a tag in the Data Catalog opens it with the tag filled in. The tag's page lists its rules and open alarms
- [ ] **Codes:** paste a list, or add rows. Numbers or bits
- [ ] Commit

### Task C3: devices and integrations

**Files:** `web/src/components/connections/ConnectionPage.tsx`, `web/src/components/integrations/{NewRoute,RoutePage,WhatToSend,HowToSend}.tsx`, `web/src/lib/integration.ts`.

- [ ] A device's page: when it was away in the last 30 days, for how long and why, and "Tell me when nothing arrives for … minutes"
- [ ] **Send data somewhere** asks *Values* or *Alarms*. For alarms: how serious at least, and whether also when over. An address at `hooks.slack.com` or of a Teams workflow chooses its format by itself; it can be changed
- [ ] **Alarms → Notifications:** who is told, how serious it must be, and whether it is getting through, with **Notify somebody**: email, Slack, Teams, another web address or a broker. These are the same routes as under Integrations, asked for in the words of alarms
- [ ] **Now** says so when nobody is being notified
- [ ] Commit

### Task C4: the whole way through

- [ ] In a browser, from a preview with devices: a limit on a tag, sent to a webhook; cross it, see it on the page and at the webhook, acknowledge it, bring it back. Stop a device; see it under Platform and in its history. Stop `alarms`; see the console say so
- [ ] `README.md`, `CLAUDE.md` (known gaps) and the strategy say what is now true
- [ ] Commit; show the screens to Harsh before the pull request

## Not in this plan

- Shelving, escalation, on-call lists, and one rule for many tags. Import in 4b makes many rules at once possible.
- Alarms from calculations over several tags, and from KPIs.
- Sounds or pop-ups in the browser, and a different list of people per rule. A second route with another severity covers part of that.
- Telling anybody that the whole machine is off: nothing on it can. It takes something outside that watches `/healthz`.
