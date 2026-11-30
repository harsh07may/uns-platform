# UNS Platform MVP – Design

Nov 26, 2026 · @Harsh · reconciled with the product blueprint 2026-11-30

> **Status: current for Phase 0, and no longer the only document.** This is the original MVP design.
> It remains the authority on the demo, the rig, the partner constraints and the Phase 0 build. It is
> no longer the authority on product strategy, the namespace convention, the domain model or the
> stack — those moved into the blueprint under `docs/`, which this document now points to.
>
> Sections amended on 2026-11-30 to remove contradictions with the blueprint: **Architecture** (the
> diagram, lost in export, is restored as text), **Topics and payloads** (new convention and
> envelope, per ADR-0003/0004/0007), **Stack** (per ADR-0010/0011), and cross-references added
> throughout. The reasoning in every other section is the original author's and is unchanged.
>
> Start at [`docs/README.md`](../README.md) for the full document map, or
> [`docs/research/gap-analysis.md`](../research/gap-analysis.md) for what this review changed and why.

## Intent

We are building a sellable industrial data platform: connect to plant equipment, model raw signals into a Unified Namespace (UNS), and serve clean, contextualised data to any consumer. The long-term goal is a product in the space of Litmus, HighByte and MaestroHub.

> **Superseded for strategy.** Product vision, positioning, the three defended differentiators,
> target users, use cases and the product boundary are now in
> [`docs/product/`](../product/vision-and-positioning.md). The naming of Litmus, HighByte and
> MaestroHub as reference points is confirmed by the market research — all three are "pureplay
> industrial DataOps" vendors — but the category's baseline is already met by seven or more funded
> competitors, so the blueprint defines a sharper position than "a product in that space". See
> [`docs/product/competitive-landscape.md`](../product/competitive-landscape.md).

The MVP's job is to prove the core of that product in a live demo. It runs on a partner's tabletop mini factory (two-piece block assembly, conveyor, handling arm, rejection cylinders, pneumatics, sorting chutes, storage rack) and on our OPC UA simulator. It must survive running on real equipment, not only on stage.

## Goals, non-goals, anti-goals

**Goals**

- Read live data from both rig PLCs and the simulator over OPC UA.
- Publish it into an ISA-95 UNS on an MQTT broker, modelled as assets and events, not raw tags.
- Show derived values live: part counts by material, good vs rejected parts, cycle time, reject rate, simple OEE.
- Let a new consumer subscribe to the UNS in minutes, without touching the PLCs.
- Keep running through a network drop or a broker restart without losing data.

**Non-goals for the MVP**

- Modbus or any protocol other than OPC UA.
- Multi-site fleet management, multi-tenancy, cloud SaaS hosting.
- High availability and broker clustering.
- Sparkplug B payloads.
- Writing to PLCs or any control action.

**Anti-goals (a failure even if it works)**

- A demo that is really a hand-wired Node-RED integration we cannot sell.
- Models hard-coded to this rig, so the next plant means rewriting code.
- Anything that could change machine behaviour on the partner's equipment.

## Performance targets

Each target is pass/fail and gets a load test. The MVP column is Claude's proposal for the rig; product numbers wait on a real site size (open question).

The full target set, including the derivation chain from the site-size assumption to the concrete
implementation constants, is now in
[`docs/requirements/non-functional-requirements.md`](../requirements/non-functional-requirements.md) §1.

> **Amended:** the five "To set" baselines are now set. OQ-5 closed on 2026-11-30 — the target is a
> **mid-tier plant: 10,000 tags, 1,000 changes/s, 90-day retention, 2–4 gateways**. The rig numbers
> were sized against exactly that assumption, so they carry over unchanged rather than moving. The
> derivation from the target to each implementation constant is in
> [`non-functional-requirements.md`](../requirements/non-functional-requirements.md) §1.1.

| Target | MVP (rig) | Product baseline (mid-tier plant) |
| --- | --- | --- |
| Tag changes per second, one gateway | 1,000 sustained | 1,000 sustained — one gateway carries the whole plant; 2–4 gateways are for segmentation, giving 2–4x headroom |
| PLC change to UNS message, p95 | Under 1 s, excluding the OPC UA sampling interval | Under 1 s, same exclusion |
| Data lost across a 1-hour broker outage | None | None — no error budget (NFR-REL-1) |
| Backlog catch-up after reconnect | 1 hour of backlog in under 5 minutes | Same: ≥ 12,000 msg/s replay |
| Modelling engine throughput, one node | 5,000 messages per second | 5,000 messages per second — 5x the site's sustained rate |
| Duplicates stored in the historian | None | None, on **both** planes (OQ-3 closed) |
| Tags per gateway | ~200 (rig) | 10,000 ceiling; ~2,500–5,000 at target |
| Storage, 90 days compressed | ~5 GB | ~500 GB |

## Constraints and known facts

| Item | What we know | Source |
| --- | --- | --- |
| Main PLC | Siemens S7-1500, CPU 1516-3 PN/DP, firmware V2.1 | PLC display photo |
| PLC network | X1 192.168.0.51, X2 192.168.2.1 | PLC display photo |
| Protocol | Data served over the PLC's built-in OPC UA server | User |
| Second station | Appears to have its own controller; OPC UA support not yet confirmed | Rig photo |
| Rig signals visible | 2 magazines, conveyor, handling arm, reject cylinders, chutes for aluminium / black / white parts, storage rack, compressed air, analog input module | Rig photo |
| Simulator | Software simulator already publishing over OPC UA | User |
| Broker | Mosquitto, chosen by the team | User |
| Team and time | 2–3 engineers, 8–12 weeks (estimate) | Discussion |
| Tag access | Needed tags are visible over OPC UA | User |
| Counters | PLC most likely keeps no part or reject counters | User |
| Air pressure | Pressure sensor present on the rig | User |

Firmware V2.1 limits the OPC UA server to reading and subscribing to tags: no methods or custom server interfaces, which came in later firmware (from memory; verify in TIA Portal). Each tag must have "Accessible from HMI/OPC UA" enabled in the PLC project, and the OPC UA server needs its runtime licence. We do not control the partner's PLC program, so any change there is a request to them.

## Approaches

We chose **B: build our own core, use open-source for the rest**, with Mosquitto as the broker.
This choice is confirmed by the market research, for sharper reasons than were available at the
time — see [ADR-0001](../decisions/adr-0001-contract-governed-uns-on-commodity-infrastructure.md).

| Approach | What it is | Trade-off | Verdict |
| --- | --- | --- | --- |
| A. Open-source assembly | Node-RED gateway, broker, TimescaleDB, Grafana wired together | Demo in about 3–4 weeks, but we own almost nothing and it reads as integration work | Rejected: weak as a product |
| B. Own core + open-source infra | Our OPC UA gateway, modelling service and UI; Mosquitto, TimescaleDB, Grafana underneath | About 8–12 weeks; the demo shows exactly what we would sell, nothing is thrown away | **Chosen** |
| C. Build on a platform | Add modelling and analytics on top of UMH core or Siemens Industrial Edge | Credible fast, but we inherit their roadmap and licence, and become an add-on | Rejected: wrong positioning |

Mosquitto over EMQX: lighter and simpler for one site. It has no clustering, rule engine or dashboard, which the MVP does not need. Every component speaks plain MQTT 5, so moving to EMQX or HiveMQ later is a deployment change, not a code change.

## Architecture

The original diagram here was embedded content and did not survive export. Restored as text so it
diffs and cannot be lost again:

```
  PLC NETWORK                │  PLATFORM NETWORK
                             │
  ┌─────────┐                │   ┌───────────┐      ┌──────────────────┐
  │ PLC 1   │──┐             │   │           │      │ SITE PLATFORM    │
  ├─────────┤  │  OPC UA     │   │  MQTT     │◀────▶│  modelling       │
  │ PLC 2   │──┼─▶┌────────┐ │   │  BROKER   │      │  contracts       │
  ├─────────┤  │  │ EDGE   │ │   │ Mosquitto │      │  control API     │
  │ Simulator│─┘  │GATEWAY │─┼──▶│           │      │  UI              │
  └─────────┘     │ outbox │ │   └───────────┘      └────────┬─────────┘
                  └────────┘ │         ▲                     │
                             │         │                     ▼
   read-only, outbound only ─┤         │            ┌──────────────────┐
                             │         └────────────│ HISTORIAN SINK   │
                             │                      │ → TimescaleDB    │
                             │                      └────────┬─────────┘
                             │                               ▼
                             │                   Grafana · webhooks · apps
```

The gateway is the only part on the PLC network. Consumers read the UNS tree only, never raw tags.
The full component architecture, with every component's purpose, necessity, core-versus-integrate
decision and dependencies, is in
[`docs/architecture/reference-architecture.md`](../architecture/reference-architecture.md).

## Components

**1. Edge gateway (ours)**: reads OPC UA, publishes raw data to MQTT.

- Connects to each OPC UA server (both PLCs, simulator) with Sign & Encrypt and a read-only user account.
- Browses the address space and reports it to the control API, so tags are picked in the UI, not typed.
- Subscribes to monitored items with a queue size per item, so changes between notifications are not dropped.
- Counts parts from signal edges, since the PLC keeps no counters. Uses the fastest sampling the PLC allows with a per-item queue, and prefers signals that stay on while a part passes (presence sensors) over short cylinder pulses. Asking the partner to add counters in the PLC stays the more reliable fix.
- Publishes each change to `raw/v1/` at QoS 1 with value, quality, source timestamp and a per-source sequence number.
- Buffers to local disk when the broker is unreachable and replays in order on reconnect.
- Registers an MQTT last-will message, so a lost gateway shows at once.
- Receives its configuration from the control API (see Configuration management) and keeps the last good one locally. No hand-edited files.
- Read-only by design: no OPC UA write calls exist in the code.

**2. Broker**: Mosquitto, MQTT 5, TLS, persistence on so retained state survives a restart. Services authenticate with client certificates; browser users with short-lived tokens through an auth plugin, limited to read-only topics.

**3. Modelling service (ours)**: turns raw tags into the UNS.

- Holds the asset model in Postgres, authored in the mapping editor. **The model is now specified
  properly**: a type system with attributes carrying units and engineering ranges, single
  inheritance, event and KPI definitions, and typed relationships. The original one-line sketch
  (ISA-95 levels; types such as Station, Conveyor, Magazine, Chute, Rack) could not have defeated
  this document's own anti-goal of per-rig hard-coded models. See
  [`docs/architecture/domain-model.md`](../architecture/domain-model.md), which includes the rig
  modelled with no rig-specific code.
- Maps raw tags to asset attributes, with transforms: scaling, units, enum-to-text, bit-to-state.
- Processes by event time (the source timestamp): late, buffered data lands in its correct window, and that window's KPIs are recomputed.
- Drops a state update older than the retained value already published, so a replay never overwrites newer state.
- Sets the `stale` flag on attributes when their gateway's last-will fires or a source disconnects, and clears it on recovery. Staleness no longer overwrites `quality` — see Topics and payloads.
- Persists KPI window state (shift counts, OEE window), so a restart resumes instead of resetting.
- Publishes state (retained), events (not retained) and KPIs (retained) into the UNS tree.

**4. Storage and consumers**

- Historian sink stores both `raw/v1/` and the `uns/v1/` tree. Raw history lets a corrected model be re-run over past data.
- Writes are idempotent: the key is source + source timestamp + sequence number, so QoS 1 duplicates and replays are stored once.
- Table design: one narrow hypertable (time, topic id, numeric value, text value, quality) plus a topic dictionary; compression and retention policies; continuous aggregates for KPIs.
- Grafana on TimescaleDB for the demo dashboards.
- Webhook and REST read API, both authenticated (API keys for the MVP); webhooks signed and retried with backoff.

**5. Web UI (ours)**

Screen-by-screen information architecture, interaction patterns, density and typography direction,
and the workflows each surface must make fast, are now in
[`docs/design/ux-principles.md`](../design/ux-principles.md). The mapping editor in particular is
identified there as the surface that decides whether contracts feel like help or friction.

- Live UNS tree browser.
- Mapping editor: pick browsed tags, map them to asset attributes, set transforms and event rules, preview live values before publishing.
- Gateway management: add OPC UA servers, select tags, deploy config, see deploy status per gateway.
- Revision history with diffs and one-click rollback, for both models and gateway configs.
- Health view: gateway connected, buffer depth, message rate, stale attributes.

## Configuration management

Postgres is the single source of truth for gateway configs, models and mappings. The UI and the control API are the only ways to change them.

- Every change is a new immutable revision with author, time and diff. People edit drafts; gateways run published revisions.
- Validation runs before publish: schema check, tags exist in the gateway's last browse, no topic collisions, rule syntax.
- Deploy goes to `sys/v1/config/<gateway-id>/desired` (retained). The gateway validates, applies, and reports revision and status on `sys/v1/config/<gateway-id>/reported`.
- A failed apply keeps the previous config running and reports the error. Rollback is a redeploy of an earlier revision.
- A model change that renames or removes topics lists the affected subscribers before publish, and clears retained messages on removed topics.
- Any revision exports and imports as JSON, for backup and for moving between environments, not for authoring.

## Stack

> **Superseded 2026-11-30.** The stack is now **Go for the gateway, modelling engine, historian
> sink and control API, and TypeScript for the UI** — Rust is dropped — because the stated
> throughput and latency targets leave roughly three orders of magnitude of headroom, while two
> toolchains cost a 2–3 engineer team real time from week one. Accepted by the owner;
> [ADR-0010](../decisions/adr-0010-go-and-typescript.md) records it, preserves the original
> reasoning in full as the considered alternative, and states the profiled trigger that would
> justify revisiting it. Deployment units are likewise consolidated from four services to two —
> [ADR-0011](../decisions/adr-0011-two-deployment-units.md). **Everything in the rest of this
> section — the table and the notes after it — is the original, superseded choice, kept for the
> reasoning it carries.** The gateway row, the storage row, the broker row, the UI row and the
> payload row all survive the change unaltered; only the Rust rows were replaced by Go.

Go where protocol maturity matters most, Rust where throughput matters most, TypeScript for the browser. Agents write the code, so we pick the best tool per area rather than one language for the team.

| Area | Choice | Why |
| --- | --- | --- |
| Edge gateway | Go + [gopcua](https://pkg.go.dev/github.com/gopcua/opcua@v0.6.1), paho MQTT 5, bbolt buffer | gopcua runs in production on Siemens S7-1500 and underpins Telegraf and UMH; static binary, no cgo. The PLC's OPC UA server sets the throughput ceiling, not the client language |
| Modelling engine | Rust: tokio, rumqttc (MQTT 5), serde | The hot path: every tag × every rule × every site as the product grows. No GC pauses, predictable latency, and pure computation, so no immature protocol libraries needed |
| Historian sink | Rust, in the modelling workspace; binary COPY into TimescaleDB in batches | Bulk COPY is the fastest Postgres ingest path; shares types with the engine |
| Control API | Rust (axum), inside the modelling service for the MVP | Models, mappings and health over REST; one fewer service to run |
| Broker | Mosquitto (C), MQTT 5, TLS, WebSockets listener | Small and fast for one site; WebSockets lets the UI subscribe directly |
| Storage | TimescaleDB (Postgres) | Ample for one site; Postgres also holds models. Revisit ClickHouse or QuestDB at multi-site scale |
| Web UI | TypeScript, React, Vite; MQTT over WebSockets for live values | Live tree straight from the broker with a read-only account, no relay service in the way |
| Dashboards | Grafana | Demo dashboards without building charts |
| Payloads | JSON on the UNS; raw topics JSON for now | Interoperable and debuggable; switch raw topics to Protobuf only if profiling shows it matters |

Rust OPC UA ([async-opcua](https://docs.rs/crate/async-opcua/0.17.1)) has a full client but is still at version 0.x with a small user base, so the gateway stays in Go unless profiling says otherwise.

Message contracts (raw envelope, UNS envelope, config, health) are defined once in JSON Schema. Go, Rust and TypeScript types are generated from them, and CI fails if any service drifts.

## Topics and payloads

> **Amended.** The original convention had four top-level roots, one of them customer-defined, a
> fixed five-level path that contradicts ISA-95's variable-depth hierarchy, and no version prefix on
> either the convention or the contracts. All four are corrected below. Authority:
> [`docs/architecture/namespace-and-contracts.md`](../architecture/namespace-and-contracts.md);
> rationale: [ADR-0003](../decisions/adr-0003-topic-convention.md) and
> [ADR-0004](../decisions/adr-0004-contracts-as-versioned-interfaces.md).

Three reserved planes: `raw/v1` is what the gateway saw, `uns/v1` is what the modelling service
means, `sys/v1` is how the platform itself is doing. Consumers subscribe only to `uns/v1`.

```
raw/v1/<gateway-id>/<source-id>/<encoded-node-id>   gateway output, one topic per tag

uns/v1/<location-path>/<class>/<contract>/<signal>
   <location-path>  1..8 segments, validated against the site's namespace profile
                    (ISA-95 default: enterprise/site/area/line/cell)
   <class>          state (retained) | event (not retained) | kpi (retained)
   <contract>       <asset_type>_v<major>, e.g. conveyor_v1
   <signal>         attribute, event or KPI name

sys/v1/config/<gateway-id>/desired    retained, written by the control API
sys/v1/config/<gateway-id>/reported   retained, written by the gateway
sys/v1/health/<service-id>            retained, service health and last-will
sys/v1/metrics/<service-id>           not retained, every 10 s, stored by the historian

Example (names are placeholders until the partner's tag list arrives):
uns/v1/demo/lab/assembly/line1/magazine1/state/magazine_v1/level
uns/v1/demo/lab/assembly/line1/conveyor1/state/conveyor_v1/running
uns/v1/demo/lab/assembly/line1/sorter1/event/sorter_v1/part_sorted
uns/v1/demo/lab/assembly/line1/reject1/event/reject_station_v1/part_rejected
uns/v1/demo/lab/assembly/line1/kpi/line_v1/reject_rate
```

Every UNS message is JSON with the same envelope:

```json
{
  "value": 0.042, "unit": "ratio",
  "quality": "good", "stale": false,
  "ts": "2026-11-26T10:15:02.120Z",
  "contract": "line@1.2.0", "model_rev": 47, "seq": 918244,
  "source": ["raw/v1/gw1/plc1/ns%3D3%3Bs%3DDB10.RejectCount"]
}
```

Topic levels are lowercase with underscores. `source` gives lineage back to the raw tags —  an array,
because a computed attribute has several — and `contract` plus `model_rev` identify exactly what
produced the message, so any disputed value can be recomputed.

**Amended from the original:** the global `"model": "v3"` is replaced by a per-contract semantic
version, because one global version churned every topic whenever any type changed
([ADR-0004](../decisions/adr-0004-contracts-as-versioned-interfaces.md)). A per-publisher `seq` is
**required** on the UNS plane: without it a KPI that recomputes on late data collides with its own
earlier value on the historian's dedup key and the correction is silently discarded (OQ-3, closed —
reasoning in [`namespace-and-contracts.md`](../architecture/namespace-and-contracts.md) §3.1).

`quality` is one of `good`, `uncertain`, `bad` or `good_no_data`, matching OPC UA and i3X; staleness
is a separate boolean, because a retained good value from a disconnected source is of unknown
currency rather than bad quality. The original `good | stale | bad` conflicted with both standards
and discarded OPC UA's Uncertain —
[ADR-0007](../decisions/adr-0007-quality-and-staleness.md). Raw messages carry `seq`, a per-source
sequence number used to drop duplicates and to detect gaps. All publishing is QoS 1.

## Demo storyline

The demo is about 10 minutes, with the rig running in auto mode throughout.

1. **Connect.** Add the PLC in the UI, browse its tags, pick the ones we need. Data appears under `raw/v1/` within a minute.
2. **Model.** Map raw tags to Station, Conveyor, Sorter and Reject assets. The UNS tree fills with named, meaningful values.
3. **Watch it run.** Parts flow; counts by material (aluminium, black, white), rejects and cycle time update live in Grafana.
4. **Cause and effect.** Lower the air pressure: rejects rise, and the dashboard shows both on one timeline. The rig has a pressure sensor; confirm its tag and units.
5. **Plug in a consumer.** Point a webhook or a second tool at one UNS branch. It receives data in minutes, with no PLC change.
6. **Resilience.** Pull the network cable between gateway and broker, wait, plug it back. The historian shows no gap.
7. **Second source.** Switch the view to the simulator as another "line" to show the same model working across sources.

## Security and operations

The gateway is the only thing that touches the PLC network, and it only reads.

- **Network:** gateway on the PLC side (likely the X2 port's subnet, to confirm with the partner); everything else on a separate subnet. Connections go outbound from the gateway to the broker; nothing connects into the PLC network.
- **OPC UA:** Basic256Sha256 Sign & Encrypt, a dedicated read-only user, certificates trusted explicitly on both sides, expiry monitored.
- **MQTT:** TLS on 8883. Services use client certificates; browser users get short-lived tokens. Access rules: the gateway writes `raw/v1/<its id>/` and its own `sys/v1/config/.../reported`; the modelling service writes `uns/v1/`; the control API writes `sys/v1/config/.../desired`; everyone else reads only. From Plan 5 these rules are generated from RBAC grants rather than hand-written — [ADR-0008](../decisions/adr-0008-rbac-generates-broker-acls.md).
- **API:** REST and webhook endpoints require API keys for the MVP; webhooks are signed.
- **Time:** NTP on every host. Confirm the PLC's time sync before trusting source timestamps; the gateway flags clock skew between PLC and host.
- **Deployment:** Docker Compose on one industrial PC or laptop for everything except the gateway, which runs as a single binary or container near the PLCs.
- **Health and metrics:** each service publishes `sys/v1/health/<service-id>` for the UI, and `sys/v1/metrics/<service-id>` every 10 s: message rates, buffer depth, latency percentiles, duplicates dropped. The historian stores them and Grafana charts them, so no extra monitoring server runs in the MVP. Each service also exposes a standard /metrics endpoint, so Prometheus can be added later without code changes.
- **Logs:** structured JSON logs from every service, kept locally for the MVP.

## Testing

Agents write the code, so tests are the main quality control. Each item is a CI gate unless marked.

- **Contracts:** every service validates its messages against the shared JSON Schemas.
- **OPC UA test server in CI** with scripted tag changes, including pulses shorter than the sampling interval. Now Python with `asyncua` — a test fixture that ships in no artefact (Plan 1 Task 3, OQ-9).
- **Known-answer tests** for every KPI and event rule, from recorded input sequences.
- **Failure drills:** kill the broker, cut the gateway's network (Toxiproxy), restart the modelling service mid-shift. Pass = no loss, no duplicates, no KPI reset.
- **Load tests** against each performance target.
- **Config tests:** a bad revision is rejected before deploy; a failed apply keeps the old config; rollback restores the previous state.
- **Soak test** (not CI): 72 hours on the rig before the demo. Count accuracy on the rig: 100 parts counted by hand must match the system exactly.

## Milestones

Rough plan for 2–3 engineers, now 12–14 weeks: keeping the mapping editor and managed config adds about two weeks. Each phase ends with something we can show.

These five milestones are **Phase 0** of the product roadmap. What happens after the demo — governing
the namespace, opening it through i3X and MCP, and scaling across sites — is in
[`docs/roadmap.md`](../roadmap.md), with exit criteria per phase.

1. **Weeks 1–2: Foundations.** Shared schemas and code generation, CI with the OPC UA test server, Mosquitto with TLS and persistence, gateway on the simulator publishing to `raw/v1/`, historian sink with duplicate dropping.
2. **Weeks 3–4: Connect the rig.** Tag inventory and counters agreed with the partner, OPC UA security on both PLCs, buffering and failure drills on real data.
3. **Weeks 5–7: Modelling engine.** Event-time processing, stale marking, persisted KPI state, events and KPIs in the UNS tree, load tests against the targets.
4. **Weeks 8–11: Control API and UI.** Config revisions and deploy, mapping editor, tree browser, health view, webhook and REST API.
5. **Weeks 12–14: Harden and rehearse.** 72-hour soak, failure drills, the demo script end to end.

## Decisions, open questions, builder's calls

**Calls made in this design (Claude's proposals, not yet confirmed)**

- OPC UA only; Modbus deferred.
- ~~Go for the gateway, Rust for the modelling engine, historian sink and API, TypeScript for the UI.~~ **Superseded:** Go for all services, TypeScript for the UI ([ADR-0010](../decisions/adr-0010-go-and-typescript.md)).
- Plain JSON payloads on an ISA-95 tree, contracts in JSON Schema with generated types; Sparkplug B deferred. QoS 1 everywhere, with idempotent historian writes.
- Postgres/TimescaleDB holds history plus models and gateway configs with full revision history; JSON export is for backup only.
- Event rules as config, authored in the mapping editor: rising edge (the main source of counts on this rig), falling edge, threshold, counter delta (for PLCs that keep counters).
- Message timestamps from the OPC UA source timestamp, gateway time as fallback; NTP on all hosts.
- Gateway buffer in bbolt (embedded, pure Go), capped by disk size.
- Web UI in React and TypeScript; Grafana for dashboards until our UI needs its own.

**Open questions**

Tracked, with owners and what each one blocks, in
[`docs/product/scope-and-boundaries.md`](../product/scope-and-boundaries.md) §6 (OQ-1 to OQ-8). Three
new ones were raised by the review: whether read-only is permanent (OQ-6) and the test-fixture
language (OQ-9). Two are already closed — the language decision (OQ-4: Go and TypeScript) and
UNS-plane deduplication (OQ-3: required).

- [ ] Partner: would they add part and reject counters in the PLC (a small change)? Also confirm the OPC UA runtime licence on both PLCs.
- [ ] Partner: model and firmware of the second station's controller.
- [ ] Air pressure sensor: present. Confirm its tag, units and normal operating range.
- [ ] Ideal cycle time: measure it on the rig (best sustained cycle at normal speed) and set it as an OEE parameter in the mapping editor. Planned run time for the demo = the session length.
- [ ] Product sizing for the performance targets: tags and lines at a typical target customer site.

Of the calls listed above, those marked "not yet confirmed" are now recorded as decisions with
rationale and rejected alternatives in [`docs/decisions/`](../decisions/README.md). Four were
changed by the review: the topic convention (ADR-0003), contract and model versioning (ADR-0004),
the quality enum (ADR-0007) and the language and service split (ADR-0010, ADR-0011). The rest are
confirmed as they stand.

**Left to the builder**: internal module APIs, repo layout, test strategy, container images, exact
Grafana panels, and naming within the topic conventions above.
