# Phase 4b: OPC UA Alarms, Export and Backup Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Alarms that a device already has are shown with ours, a setup can be copied to another install, and a lost machine can be set up again from one file.

**Architecture:** Three independent parts, each a pull request. **A** carries OPC UA alarm events from the runtime to the `alarms` service of Phase 4a. **B** and **C** are in control, which owns every table they read.

**Tech stack:** Go (runtime, `gopcua` 0.7.4), Rust (control, alarms, the OPC UA test server), React. One new Rust library for C, chosen in its first step.

**Spec:** `docs/strategy/2026-12-21-platform-parity.md`, Phase 4: item 4, export / import, backup and restore. **Needs:** [Phase 4a](2026-12-29-phase-4a-alarms.md) merged. Read this plan again then; it names tables that do not exist yet.

> **2026-12-30:** Parts B and C are built, in one branch. Part A waits until
> it is asked for. No library was needed for C: `ring` and `argon2` were there.
> There is no `bundle.schema.json`: only `control` reads and writes the file.

## Global Constraints

- As in Phase 4a, and:
- The runtime writes nothing to a device. `TestNoWriteCalls` stays as strict as it is.
- An export holds no password, not even an encrypted one. A backup holds them, and cannot be opened without the passphrase.
- Neither import nor restore deletes or replaces something without showing it first.

## What the code says that the strategy did not

1. **Acknowledging at the device is a call that changes something in it,** and the runtime is built never to make one. See D1.
2. **The test server has no alarms.** Its library can send events, but has no ready-made alarm conditions. A small part of that has to be written before anything can be tested. Task A1.
3. **"Backup of the control database" is not a file copy.** Configuration and history share one database, and TimescaleDB's documentation advises against dumping single hypertables. The configuration is about 15 ordinary tables that control can read by itself. See D5.
4. **Stored passwords are encrypted with a key that is not in the database.** A backup without that key would restore devices that cannot sign in. See D6.

## Decisions

| | Decision | Why | If wrong |
| --- | --- | --- | --- |
| D1 | Acknowledging here does not acknowledge at the device. If somebody does it there, that is shown | See 1 above. A platform that is read-only can be put in a plant without a safety discussion | Two places to acknowledge; the page says so |
| D2 | Device alarms are off until somebody turns them on for that device | A server can have thousands, which nobody asked for | One switch on the device's page |
| D3 | Severity 1 to 1000 becomes info up to 333, warning up to 666, critical above | An even split of OPC UA's range | Three numbers |
| D4 | Import matches by name, says what is new, different or the same, and applies what is chosen. It never deletes | Nothing is lost by a wrong file | Renamed things come twice |
| D5 | A backup is configuration, people, alarms and the audit trail. Not the history of values | History can be many GB, and belongs in the database's own backup, which the README describes | Two backups for people who want everything |
| D6 | A backup asks for a passphrase and holds the key, encrypted with it. After a restore the passwords are encrypted with the new install's own key | One file is then enough on a new machine | A forgotten passphrase makes the file useless, and the page says so |
| D7 | A backup can be restored only into an install that has nobody in it yet: from the screen that creates the first administrator | "Replace everything on a running plant" is one wrong click away from an outage | To go back to an earlier state, install anew; export and import cover the smaller cases |

## Review Focus

1. The runtime was offline while an alarm at the device began and ended, or while it stayed on: after reconnecting, what is on is on and what is over is over. Task A2.
2. A device reports 5,000 conditions at once: values keep flowing. Task A2.
3. A bundle from an install with another site name: tags, routes and rules arrive under this one's. Task B1.
4. A backup from an older version, or one cut short in transfer: refused or brought up to date before anything is written. Task C2.
5. An import with a device whose password is missing: it arrives turned off and says why; nothing tries to sign in without one. Task B2.

---

## Part A: alarms a device already has

### Task A1: a test server with alarms

**Files:** `engine/crates/opcua-testserver/src/{server,scenario}.rs`, `testdata/scenarios/alarms.json`.

- [ ] A scenario can say when a condition becomes active, inactive or acknowledged. The server sends it as an event with the fields of `AlarmConditionType`, and answers `ConditionRefresh`
- [ ] A test with the client in the same library sees both
- [ ] Commit

### Task A2: the runtime reads them

**Files:** create `gateway/internal/source/alarms.go`; modify `source.go`, `gateway/internal/driver/driver.go`, `gateway/cmd/gateway/supervisor.go`, `schemas/gateway-config.schema.json` (`opcua.alarms`, a boolean), `schemas/device-alarm.schema.json`, `deploy/mosquitto/acl.template` (`pattern write _alarm/device/%u`).

**Produces:** on `_alarm/device/<runtime>`, through the queue on disk that values use: `{source, condition, state: "active" | "inactive" | "acknowledged" | "refreshed", severity, message, source_name, ts, gw_ts}`.

- [ ] Failing tests against the server of A1: one alarm through its life; after a reconnection a refresh, then `refreshed`, which ends what it did not mention (Review Focus 1); a server without events is no error, and its page says that it has none; a flood goes through a bounded channel of its own (Review Focus 2)
- [ ] `ConditionRefresh` is a method call that changes nothing in the device. `TestNoWriteCalls` allows that one method id in that one file, and a test shows that any other is caught
- [ ] Implement
- [ ] Mutation: skip the refresh
- [ ] Commit

### Task A3: they become alarms like the others

**Files:** `engine/crates/alarms/src/{watch,store}.rs`, `web/src/components/alarms/`, `web/src/components/connections/ConnectionPage.tsx`.

- [ ] Failing tests: once per condition, also when the message comes twice; severity as in D3; late as in 4a; acknowledged at the device is shown as "at the device" and leaves ours open; the device disconnecting leaves them open and says the state is not known
- [ ] The switch on the device's page (D2), with what the server offers. They appear under **Machines**, marked with the device
- [ ] Commit; pull request

---

## Part B: export and import

### Task B1: one file with the setup

**Files:** `engine/crates/control/src/bundle/{mod,http}.rs`, `schemas/bundle.schema.json`.

**Produces:** `GET /v1/bundle?what=connections,lines,integrations,alarms` (`connection:write`): `{format: 1, site, made_at, connections, lines, destinations, routes, code_tables, alarm_rules}`. Things refer to each other by name. Of a line, the running revision.

- [ ] Failing tests: no password, sealed or not, and no webhook address beyond its host; what is exported from one database and imported into an empty one exports the same again; another site name (Review Focus 3)
- [ ] Implement; the audit trail says who exported
- [ ] Commit

### Task B2: bringing it in

**Files:** the same, and `web/src/components/admin/Transfer.tsx`, `web/src/lib/bundle.ts`, `deploy/web/nginx.conf` (20 MB for these two endpoints).

**Produces:** `POST /v1/bundle:check` answers, for each thing, `new`, `different` (with which fields), `same` or `refused` (with why). `POST /v1/bundle:import` takes the bundle and the names chosen, in one transaction, through the same rules as the forms.

- [ ] Failing tests: a wrong line refuses only itself and what needs it; a missing password (Review Focus 5); lines arrive as drafts, and nothing starts by itself; an editor cannot import into something that needs an admin
- [ ] **Admin → Export and import:** download, choose a file, see the list, choose, import, and what is left to do by hand ("3 devices need their password")
- [ ] Commit; pull request

---

## Part C: backup and restore

### Task C1: the backup

**Files:** `engine/crates/control/src/backup/{mod,http}.rs`, `web/src/components/admin/Backup.tsx`.

**Produces:** `POST /v1/backup` `{passphrase}` (a new permission, `backup:admin`, admins only) answers with a file: a header with format, version and date; then everything else encrypted and authenticated with a key made from the passphrase with Argon2, which control already uses.

- [ ] Choose the encryption library with its documentation at hand, and state the choice in the commit
- [ ] Failing tests: every table that control or `alarms` makes is either in the backup or in a list of those left out, with the reason, so that a new one cannot be forgotten; sessions are left out; a wrong passphrase and one changed byte are both refused with their own words; no password readable in the file
- [ ] Admin page: passphrase twice, at least 12 characters, and when the last backup was made
- [ ] Commit

### Task C2: the restore

**Files:** the same; `web/src/components/Setup.tsx`; `e2e/install_test.go`; `README.md`.

- [ ] Failing tests: refused as soon as one user exists, also when two requests come at once; everything or nothing (Review Focus 4); passwords open with the new key and not with the old; devices, lines and routes run without anybody touching them; API tokens still work
- [ ] The first screen of an empty install offers **Restore from a backup** beside creating an administrator
- [ ] `TestCleanInstall`: backup, a second empty install, restore, sign in with the old password, values arrive
- [ ] README: what a backup holds, what it does not, and how to back up the history with it
- [ ] Commit; pull request

## Not in this plan

- Backups on a schedule or to another machine. A script can call the endpoint.
- Going back to an earlier state inside a running install (D7).
- Alarms native to S7 and Logix controllers, and acknowledging at the device (D1).
