# Platform parity: from a data plane to a product

*21 December 2026. Supersedes `docs/roadmap.md` as the order of work.*

This document decides what the platform becomes, measured against MaestroHub
(the reference, running locally as `context-platform` 3.2.0) and Litmus Edge.
It was written from the running code and the running competitor, not from this
repository's README or earlier roadmaps, which describe the system as its
authors intended it rather than as a customer meets it.

The test for every decision below: **can a plant engineer who has never seen a
terminal install it, sign in, connect a device, see the data in a tree, and
send it somewhere else — entirely from the UI?** Today the answer is no at
the first step.

---

## 1. What MaestroHub actually is

Observed on the running instance, with what is product separated from what is
demo content. The workspaces, the `Caliperline-*` connections and the `DFS …`
pipelines all come from MaestroHub's *Digital Factory Simulator* demo and are
**not** evidence of product design.

**Built into the product:**

| Area | What it is |
| --- | --- |
| Packaging | One container. Embedded MQTT broker, on-disk historian (Pebble), SQLite for logs and executions. No external database. Port 8080 serves UI and API. First visit runs a setup that creates the first administrator. Secrets are generated on first boot. |
| The unit of onboarding | A **Connection**: a typed, versioned config (`/api/v1/connections`) with a status, labels, and a test button. One concept covers devices (OPC UA, Modbus, S7…) *and* integrations (Kafka, Snowflake, REST, Postgres, Slack…). There is no "gateway" for the user to think about. |
| Connector catalogue | 144 types in 9 categories, each self-describing (`/api/v1/connections/protocols`): category, **effects** (`read`, `stream`, `write`, `query`, `invoke`, `discover`, `delete`), prerequisites, features, doc link. The UI's "New connection" is this catalogue, searchable. |
| The create form | Tabs: Connection · Authentication · Advanced · Functions · Address Space · Scaling · Health. **Test Connection** before save. Address Space (browse) and Functions open only after the connection exists. |
| Functions | Named operations on a connection — for OPC UA: Browse Nodes, Monitor Nodes, Read Node, Write Node. A Read Node function is effectively a tag with a name and a description. |
| How data reaches the UNS | **Through a pipeline.** A trigger (schedule, or a Monitor/subscribe function) runs functions, and a *UNS Publish* node writes the topic. The docs call UNS Publish "the primary way pipelines push … telemetry … into the Unified Namespace", the connection form has no UNS mapping, and the Subscriptions page says a live feed exists only while a pipeline uses it. Devices may also publish MQTT to the embedded broker directly. |
| UNS | Topic tree with per-topic **freshness and a cause** ("late — upstream connection X is failing"), Data Explorer, a beta Dictionary (semantic words with units, plausible ranges, cadence; PackML built in), alerts, dashboards, the broker and historian as visible pages. |
| Identity | Users with a **system role** and **per-workspace roles**. 24 built-in roles (`tier: builtin`), permissions as `resource:action` across ~55 resources. Groups, SSO (OIDC, LDAP, SAML), API clients, personal access tokens, an audit trail, break-glass elevation. |
| Licensing | Limits on users, connections, pipelines and "topics with a meaning". |

**What we have that it does not, and should keep as the differentiator:**

- **Declarative collection.** Our path is device → pick tags → model → tree,
  with no flow to build. MaestroHub needs a pipeline even to poll one tag into
  the UNS. For the 80% case — collect, contextualise, store — ours is fewer
  steps and nothing to debug.
- **Edge store-and-forward per gateway**, with event-time backfill that lands
  in history where it belongs.
- **Exact large integers**, corrections visible via `seq`, explicit staleness.

## 2. What we are, measured honestly

| | Today |
| --- | --- |
| Install | 12 containers from a Makefile; host toolchains for Go, Rust, Node; certificates from a shell script. |
| Sign in | One shared bearer token pasted into the console. No users. |
| Onboard a device | Possible from the UI **onto a gateway that already exists**. A new gateway needs a certificate, an ACL block, and a compose service written by hand. |
| See the data | Tree, live values, a tag's history, model editor. Grafana for dashboards. |
| Send it elsewhere | Not possible. The MQTT tree and TimescaleDB are the only exits. |
| Connectors | 3 in (OPC UA, Modbus TCP, MQTT ingest), 0 out. |

Hand-written configuration a customer would have to touch today:
`deploy/docker-compose.yml` (a service per gateway), `deploy/mosquitto/acl`
(a block per gateway), `deploy/certs/make-certs.sh` (the client list), and
secrets as compose defaults. Every one of those is a product gap, not a design
requirement; section 4 removes each.

## 3. Target architecture

```
                       ┌──────────────────── one install ─────────────────────┐
 Browser ── :8088 ──▶  │ web (console)  ──/v1──▶  control (API, identity, audit)│
                       │                              │ desired config          │
 PLCs / servers ◀───── │ runtime "edge" (gateway) ◀───┤ (compiled from          │
                       │      │ raw/…                 │  connections)           │
                       │      ▼                       ▼                          │
                       │   broker ──▶ modelling ──▶ UNS tree ──▶ egress ──────────┼──▶ Kafka, MQTT,
                       │      │                                    (store &      │    HTTP, SQL, S3
                       │      └──▶ historian ──▶ TimescaleDB        forward)     │
                       └──────────────────────────────────────────────────────────┘
   remote sites:  runtime "site-b" (same gateway binary) ── enrols over mTLS ──▶ broker
```

Decisions, each with its reason:

1. **The user-facing unit becomes the Connection**, as in MaestroHub, covering
   devices and integrations. *Reason:* it is the concept every competitor
   converged on, and it is the one a plant engineer already has in their head.
2. **The gateway becomes an internal "runtime".** One runtime, `edge`, ships
   inside the install and every connection is assigned to it by default. A
   remote runtime is an advanced option (Phase 6). *Reason:* the gateway's
   design — buffering at the edge, per-identity credentials — is right; making
   the user create one before they can connect anything is what is wrong.
3. **Control compiles each runtime's desired configuration from the
   connections assigned to it** and publishes it on the existing
   `config/<gw>/desired` path. *Reason:* the gateway, its config contract, its
   report-back and its tests stay exactly as they are. Only the authoring unit
   changes, which is cheap and keeps the proven data plane untouched.
4. **Integrations are declarative routes, not pipelines.** A route is
   *(integration connection, UNS topic filter, format, batching)*, executed by
   a new `egress` service that reuses the gateway's disk buffer for
   store-and-forward. *Reason:* it covers "send this subtree to Kafka/SQL/HTTP"
   without a flow editor, which is the most expensive thing MaestroHub has and
   the thing we would build "late and badly".
5. **Identity is ours, in Postgres, with three roles** (Admin, Editor,
   Viewer) behind `resource:action` permissions. *Reason:* the permission
   strings are MaestroHub's scheme and let roles grow without a schema change;
   three roles are all a single-site install needs. Workspaces and SSO come
   later and slot in as a scope and an identity source respectively.
6. **Keep Postgres/Timescale and the separate services.** *Reason:* a single
   container is MaestroHub's packaging choice, not a capability. Ours is a
   compose project with one `.env` and one command; that is the same customer
   experience at a fraction of the cost of merging processes.

## 4. Keep, hide, rewrite, strip

| Part | Verdict | Why |
| --- | --- | --- |
| Gateway data plane: driver seam, buffer, raw envelope, publish, health, discovery, OPC UA, Modbus, MQTT ingest | **Keep as is** | Correct, tested by failure drills, and protocol-neutral. It becomes the runtime. |
| Historian, TimescaleDB schema | **Keep** | Storage correctness is done. |
| Modelling: raw → ISA-95 tree, event time, staleness, `seq` | **Keep** | This is the contextualisation layer and our differentiator. |
| Modelling: KPI kinds | **Hide** | Dormant, costs nothing while no model configures one. No UI, no plans. |
| Contracts in `schemas/`, generation, drift checks | **Keep** | They are why Go and Rust agree. |
| Control: model lifecycle, gateway config publish, discovery, audit, `/healthz` | **Keep, extend** | Becomes the product API. |
| Control: single shared token | **Rewrite (P1)** | Users, roles, sessions, API tokens. The env token survives as a bootstrap credential. |
| Console shell: three tabs, no router, token gate | **Rewrite (P1 login, P2 navigation)** | Connect / Model / Explore / Admin sections, like the competitors. |
| Console: browse panel, model editor, tree, tag history, `verdict.ts` | **Keep** | Re-homed under the new navigation. |
| Gateway form (one gateway's whole config) | **Replace (P2)** | Becomes the per-connection form; gateway config is compiled, not edited. |
| Compose: 12 services in one file | **Split (P0)** | Product services vs. test rig (`testserver*`, `gateway-lab`, `rig-config`, `toxiproxy`). |
| Per-gateway ACL blocks, cert client list | **Strip (P0, P5)** | `pattern` rules with `%u` now; dynamic security and enrolment later. |
| Host-built binaries packaged into images | **Keep for dev, add release images (P0)** | The host build exists for a sandbox without registry access. Customers need images that build anywhere. |
| Grafana | **Optional profile** | Useful, not required: the console shows history. |
| `docs/roadmap.md` | **Superseded** by this document | Its connector analysis remains valid reference. |

## 5. Phases

Each phase ships something a person can use and ends with every test green.
Each gets its own implementation plan when it starts; Phase 1's is written:
`docs/superpowers/plans/2026-12-21-phase-1-users-and-roles.md`.

### Phase 0 — Installable (≈ 1 week) — *built*

> Two things differ from the list below, for the reasons in
> `docs/superpowers/plans/2026-12-23-phase-0-installable.md`. The secrets are
> made by a service that runs on first start, not by `make up`, because a
> machine with only Docker has no `make`; `deploy/.env` holds choices and no
> secret. And the product is the compose project `uns-platform`, apart from the
> test stack's `uns`, so their data cannot mix.
>
> Left for Phase 2, and since done: activating a model took effect only when
> the engine restarted.

- Split compose: `deploy/compose.yml` (product: broker, timescale, control,
  modelling, historian, runtime `edge`, web) and `deploy/compose.test.yml`
  (overlay: test servers, demo line, toxiproxy, e2e gateway). `make stack-up`
  runs both; `make up` runs the product alone.
- One `deploy/.env`: database password, bootstrap token, site name —
  generated on first `make up` if absent, never compose defaults.
- Release images: multi-stage Dockerfiles (`make images`) that build in the
  container. The host-build path stays for the sandbox.
- ACL: replace per-gateway blocks with `pattern` rules on `%u`, so a runtime
  needs a certificate and nothing else.
- Fix: `make stack-up` fails on a running stack because `up --wait` counts the
  one-shot `rig-config` exiting 0 as a failure.
- Done when: a clean machine with Docker only runs `make up`, opens
  `http://localhost:8088`, and sees an empty, healthy platform.

### Phase 1 — Users and roles (≈ 1–2 weeks) — *built*

- First-run setup creates the first administrator, as MaestroHub's does.
- Sign in with email and password; HttpOnly session cookie; sign out.
- Roles: **Admin** (everything, including users and tokens), **Editor**
  (connections, models, integrations, discovery), **Viewer** (read).
- Admin pages: users (create with a temporary password, change role, disable,
  reset password), API tokens (create, shown once, revoke), audit trail.
- Every write is attributed to a person in `control_audit`.
- The console hides what the signed-in role cannot do; the API refuses it
  anyway.

### Phase 2 — Connections: UI onboarding for devices (≈ 3 weeks) — *built*

> Plan: `docs/superpowers/plans/2026-12-24-phase-2-connections.md`. It lists
> what the code required that this section did not foresee.

- `connections` and `signals` tables. A device connection: protocol, settings,
  runtime (default `edge`), enabled. A signal: address (node id, register,
  topic), name, unit, description, data type.
- Control compiles `config/<runtime>/desired` from the enabled connections on
  that runtime; per-connection status comes from the runtime's report and
  health `sources`.
- **Test connection**: a connect-only discovery request with a bounded
  timeout, before save — the browse round trip already exists.
- Console: router and navigation (Connect · Model · Explore · Admin).
  *Connect → New connection*: catalogue (three protocols, with effects and
  prerequisites, the MaestroHub card shape) → settings → Test → browse and
  pick signals → save and start.
- Model editor suggests attributes from a connection's signals (it already
  does from a gateway's tags).
- Topic freshness with a cause: a stale tree node names the connection that
  is down.
- Migration: existing gateway configurations import as connections on first
  start; the Gateways page moves under Admin as "Runtimes".
- Done when: from an empty install, a user connects the test OPC UA server,
  picks two signals, puts them in a model and sees values in the tree —
  without leaving the browser.

### Phase 3 — Integrations: UI onboarding for northbound (≈ 3 weeks) — *built*

- Integration connections in the same table: **MQTT** (external broker),
  **HTTP webhook**, **PostgreSQL**. Each with Test. Kafka is left for Phase 7.
- Routes: topic filter on the UNS tree, payload format (our envelope, or flat
  `{path, value, ts}`), batch size and interval.
- `egress` service (Go, beside the gateway so it reuses `internal/buffer`):
  subscribes to the routed subtrees, delivers at-least-once, buffers to disk
  while a destination is down, reports lag, failures and a dead-letter count
  on `_meta/egress/health`.
- Console: *Integrations*, per-route lag and last error. Values are sent and
  events are not: Phase 4 decides that together with alarms.
- Done when: a user routes `demo/lab/#` to a webhook and to Postgres from the
  UI, kills the webhook, restores it, and loses nothing.

### Phase 4 — Operability and alarms — *4a built; export, import and backup built; OPC UA alarms later*

In two halves: [4a](../superpowers/plans/2026-12-29-phase-4a-alarms.md) is alerts,
alarms on tags, codes to text and each device's connection history;
[4b](../superpowers/plans/2026-12-29-phase-4b-opcua-alarms-and-backup.md) is OPC UA
alarms, export / import and backup.

- Connection health history and a status page.
- Alerts and alarms, in this order, delivered through Phase 3's integration
  connections (webhook, Slack and Teams via webhook):
  1. **Device disconnected** and **data stopped**. About the platform, and kept
     apart from what the plant's own signals say.
  2. **Alarms on tags.** A rule on a tag: a number past a limit, or a bit or
     code that is on. Each has a severity, a message, a deadband and a delay.
     An alarm is active, cleared or acknowledged, with who and when, and its
     history is kept by event time: readings that arrive late after an outage
     enter the history and notify nobody.
  3. **Codes to text.** A table that says what an alarm word's 417 means.
  4. **OPC UA Alarms & Conditions**, through the driver we have.
- Only if a customer asks: alarms native to S7 and Logix controllers, and
  anomaly detection, which would be one rule, "far from its recent average",
  raising an ordinary alarm. No machine learning.
- From the documentation of both on 29 December 2026, neither product tried:
  MaestroHub has limits on numbers, acknowledging, shelving and escalation, and
  documents no OPC UA alarm events; Litmus receives those events and leaves
  alarms to be built from flow blocks. Neither documents reading S7 or Logix
  alarms, or a table from codes to text. Some of Litmus's pages did not open,
  so for it "not documented" is "not found".
- Export / import: connections, models and routes as one bundle, credentials
  optional — MaestroHub's "Dependencies" export.
- Backup and restore of the control database from the Admin page.

### Phase 5 — MCP: using the platform from an AI assistant — *to be planned after Phase 4*

- An MCP server, so that somebody can use the platform from Claude Code,
  ChatGPT or another assistant that speaks MCP.
- A page in the console, like MaestroHub's, where an admin chooses which APIs
  an assistant may use and gets a token for it.
- What there is to build on: every API is a row in one table
  (`control::endpoints`) with its label, its permission and what it does, and
  API tokens already exist, each with a role. A token does not yet say which
  APIs it is for; this phase needs that.
- Left for its plan: how MaestroHub's page works in detail, how each assistant
  connects and signs in, how one reaches an install inside a plant's network,
  and whether an assistant may change things or only read.

### Phase 6 — Remote runtimes (≈ 3 weeks)

- Control as enrolment authority: holds the CA, issues a runtime certificate
  for a one-time enrolment token, adds the broker identity through mosquitto's
  dynamic-security plugin. The per-runtime isolation stays; the risk moves into
  one audited service.
- *Admin → Runtimes → Add runtime* shows a one-line install command with the
  token. Connections can then be assigned to that runtime.
- Checked against MaestroHub's documentation on 24 December 2026. It has no
  small collector for a site: a site runs the whole product or nothing, each
  installation is configured on its own, and its Fleet Manager watches and
  licenses but pushes no configuration. Configuring every site from one place
  is the difference worth keeping. What theirs does that ours must state or
  add: a site keeps its own screens when the link is down, and the buffer is
  sized from the free disk (ours is a fixed 2 GiB).

### Phase 7 — Breadth

Connectors by demand (S7, EtherNet/IP, Sparkplug B in; Kafka, S3/Parquet,
Snowflake out), model templates (a type instantiated per machine), semantic
types and units (PackML first, as MaestroHub chose), SSO (OIDC), workspaces
for multiple sites.

## 6. Deliberately not built

- **A flow / pipeline editor.** MaestroHub needs one because collection itself
  is a pipeline; ours is declarative, and routes cover delivery. Revisit only
  when a customer needs multi-step logic that a model transform and a route
  cannot express.
- **144 connectors.** Breadth follows demand; the driver seam makes each one a
  bounded piece of work.
- **App studio, AI agents, licensing.** Phase 5 lets somebody's own assistant use
  the platform; it does not put one inside it.
- **A single-container build.** Packaging, not capability (decision 6).
