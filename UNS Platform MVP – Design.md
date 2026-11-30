# UNS Platform MVP – Design

Nov 26, 2026 · @Harsh

## Intent

We are building a sellable industrial data platform: connect to plant equipment, model raw signals into a Unified Namespace (UNS), and serve clean, contextualised data to any consumer. The long-term goal is a product in the space of Litmus, HighByte and MaestroHub.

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

| Target | MVP (rig), proposed | Product baseline |
| --- | --- | --- |
| Tag changes per second, one gateway | 1,000 sustained | To set |
| PLC change to UNS message, p95 | Under 1 s, excluding the OPC UA sampling interval | To set |
| Data lost across a 1-hour broker outage | None | None |
| Backlog catch-up after reconnect | 1 hour of backlog in under 5 minutes | To set |
| Modelling engine throughput, one node | 5,000 messages per second | To set |
| Duplicates stored in the historian | None | None |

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

| Approach | What it is | Trade-off | Verdict |
| --- | --- | --- | --- |
| A. Open-source assembly | Node-RED gateway, broker, TimescaleDB, Grafana wired together | Demo in about 3–4 weeks, but we own almost nothing and it reads as integration work | Rejected: weak as a product |
| B. Own core + open-source infra | Our OPC UA gateway, modelling service and UI; Mosquitto, TimescaleDB, Grafana underneath | About 8–12 weeks; the demo shows exactly what we would sell, nothing is thrown away | **Chosen** |
| C. Build on a platform | Add modelling and analytics on top of UMH core or Siemens Industrial Edge | Credible fast, but we inherit their roadmap and licence, and become an add-on | Rejected: wrong positioning |

Mosquitto over EMQX: lighter and simpler for one site. It has no clustering, rule engine or dashboard, which the MVP does not need. Every component speaks plain MQTT 5, so moving to EMQX or HiveMQ later is a deployment change, not a code change.

## Architecture

&#91;embedded content: MVP architecture · sources, gateway, broker, modelling, consumers\]

The gateway is the only part on the PLC network. Consumers read the UNS tree only, never raw tags.

## Components

**1. Edge gateway (ours)**: reads OPC UA, publishes raw data to MQTT.

- Connects to each OPC UA server (both PLCs, simulator) with Sign & Encrypt and a read-only user account.
- Browses the address space and reports it to the control API, so tags are picked in the UI, not typed.
- Subscribes to monitored items with a queue size per item, so changes between notifications are not dropped.
- Counts parts from signal edges, since the PLC keeps no counters. Uses the fastest sampling the PLC allows with a per-item queue, and prefers signals that stay on while a part passes (presence sensors) over short cylinder pulses. Asking the partner to add counters in the PLC stays the more reliable fix.
- Publishes each change to `raw/` at QoS 1 with value, quality, source timestamp and a per-source sequence number.
- Buffers to local disk when the broker is unreachable and replays in order on reconnect.
- Registers an MQTT last-will message, so a lost gateway shows at once.
- Receives its configuration from the control API (see Configuration management) and keeps the last good one locally. No hand-edited files.
- Read-only by design: no OPC UA write calls exist in the code.

**2. Broker**: Mosquitto, MQTT 5, TLS, persistence on so retained state survives a restart. Services authenticate with client certificates; browser users with short-lived tokens through an auth plugin, limited to read-only topics.

**3. Modelling service (ours)**: turns raw tags into the UNS.

- Holds the asset model (ISA-95 levels; types such as Station, Conveyor, Magazine, Chute, Rack) in Postgres, authored in the mapping editor.
- Maps raw tags to asset attributes, with transforms: scaling, units, enum-to-text, bit-to-state.
- Processes by event time (the source timestamp): late, buffered data lands in its correct window, and that window's KPIs are recomputed.
- Drops a state update older than the retained value already published, so a replay never overwrites newer state.
- Marks attributes `stale` when their gateway's last-will fires or a source disconnects, and `good` again on recovery.
- Persists KPI window state (shift counts, OEE window), so a restart resumes instead of resetting.
- Publishes state (retained), events (not retained) and KPIs (retained) into the UNS tree.

**4. Storage and consumers**

- Historian sink stores both `raw/` and the UNS tree. Raw history lets a corrected model be re-run over past data.
- Writes are idempotent: the key is source + source timestamp + sequence number, so QoS 1 duplicates and replays are stored once.
- Table design: one narrow hypertable (time, topic id, numeric value, text value, quality) plus a topic dictionary; compression and retention policies; continuous aggregates for KPIs.
- Grafana on TimescaleDB for the demo dashboards.
- Webhook and REST read API, both authenticated (API keys for the MVP); webhooks signed and retried with backoff.

**5. Web UI (ours)**

- Live UNS tree browser.
- Mapping editor: pick browsed tags, map them to asset attributes, set transforms and event rules, preview live values before publishing.
- Gateway management: add OPC UA servers, select tags, deploy config, see deploy status per gateway.
- Revision history with diffs and one-click rollback, for both models and gateway configs.
- Health view: gateway connected, buffer depth, message rate, stale attributes.

## Configuration management

Postgres is the single source of truth for gateway configs, models and mappings. The UI and the control API are the only ways to change them.

- Every change is a new immutable revision with author, time and diff. People edit drafts; gateways run published revisions.
- Validation runs before publish: schema check, tags exist in the gateway's last browse, no topic collisions, rule syntax.
- Deploy goes to `config/<gateway-id>/desired` (retained). The gateway validates, applies, and reports revision and status on `config/<gateway-id>/reported`.
- A failed apply keeps the previous config running and reports the error. Rollback is a redeploy of an earlier revision.
- A model change that renames or removes topics lists the affected subscribers before publish, and clears retained messages on removed topics.
- Any revision exports and imports as JSON, for backup and for moving between environments, not for authoring.

## Stack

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

Two namespaces: `raw/` is what the gateway saw, the UNS tree is what the modelling service means. Consumers subscribe only to the UNS tree.

```
raw/<gateway-id>/<source-id>/<node-id>          gateway output, one topic per tag

<enterprise>/<site>/<area>/<line>/<cell>/state/<attribute>   retained, current value
<enterprise>/<site>/<area>/<line>/<cell>/events/<event>      not retained, one message per event
<enterprise>/<site>/<area>/<line>/kpi/<kpi>                  retained, recomputed on change

config/<gateway-id>/desired       retained, written by the control API
config/<gateway-id>/reported      retained, written by the gateway
_meta/<service-id>/health         retained, service health and last-will
_meta/<service-id>/metrics        not retained, every 10 s, stored by the historian

Example (names are placeholders until the partner's tag list arrives):
demo/lab/assembly/line1/magazine1/state/level
demo/lab/assembly/line1/conveyor/state/running
demo/lab/assembly/line1/sorter/events/part_sorted
demo/lab/assembly/line1/reject/events/part_rejected
demo/lab/assembly/line1/kpi/reject_rate
```

Every UNS message is JSON with the same envelope:

```json
{ "value": 0.042, "unit": "ratio", "quality": "good", "ts": "2026-11-26T10:15:02.120Z", "source": "raw/gw1/plc1/ns=3;s=DB10.RejectCount", "model": "v3" }
```

Topic levels are lowercase with underscores. `source` gives lineage back to the raw tag, and `model` the model version that produced the message.

`quality` is one of `good`, `stale` or `bad`. Raw messages also carry `seq`, a per-source sequence number used to drop duplicates. All publishing is QoS 1.

## Demo storyline

The demo is about 10 minutes, with the rig running in auto mode throughout.

1. **Connect.** Add the PLC in the UI, browse its tags, pick the ones we need. Data appears under `raw/` within a minute.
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
- **MQTT:** TLS on 8883. Services use client certificates; browser users get short-lived tokens. Access rules: the gateway writes `raw/` and its own `config/.../reported`; the modelling service writes the UNS tree; the control API writes `config/.../desired`; everyone else reads only.
- **API:** REST and webhook endpoints require API keys for the MVP; webhooks are signed.
- **Time:** NTP on every host. Confirm the PLC's time sync before trusting source timestamps; the gateway flags clock skew between PLC and host.
- **Deployment:** Docker Compose on one industrial PC or laptop for everything except the gateway, which runs as a single binary or container near the PLCs.
- **Health and metrics:** each service publishes `_meta/<service-id>/health` for the UI, and a matching metrics topic every 10 s: message rates, buffer depth, latency percentiles, duplicates dropped. The historian stores them and Grafana charts them, so no extra monitoring server runs in the MVP. Each service also exposes a standard /metrics endpoint, so Prometheus can be added later without code changes.
- **Logs:** structured JSON logs from every service, kept locally for the MVP.

## Testing

Agents write the code, so tests are the main quality control. Each item is a CI gate unless marked.

- **Contracts:** every service validates its messages against the shared JSON Schemas.
- **OPC UA test server in CI** (async-opcua or open62541 sample server) with scripted tag changes, including pulses shorter than the sampling interval.
- **Known-answer tests** for every KPI and event rule, from recorded input sequences.
- **Failure drills:** kill the broker, cut the gateway's network (Toxiproxy), restart the modelling service mid-shift. Pass = no loss, no duplicates, no KPI reset.
- **Load tests** against each performance target.
- **Config tests:** a bad revision is rejected before deploy; a failed apply keeps the old config; rollback restores the previous state.
- **Soak test** (not CI): 72 hours on the rig before the demo. Count accuracy on the rig: 100 parts counted by hand must match the system exactly.

## Milestones

Rough plan for 2–3 engineers, now 12–14 weeks: keeping the mapping editor and managed config adds about two weeks. Each phase ends with something we can show.

1. **Weeks 1–2: Foundations.** Shared schemas and code generation, CI with the OPC UA test server, Mosquitto with TLS and persistence, gateway on the simulator publishing to `raw/`, historian sink with duplicate dropping.
2. **Weeks 3–4: Connect the rig.** Tag inventory and counters agreed with the partner, OPC UA security on both PLCs, buffering and failure drills on real data.
3. **Weeks 5–7: Modelling engine.** Event-time processing, stale marking, persisted KPI state, events and KPIs in the UNS tree, load tests against the targets.
4. **Weeks 8–11: Control API and UI.** Config revisions and deploy, mapping editor, tree browser, health view, webhook and REST API.
5. **Weeks 12–14: Harden and rehearse.** 72-hour soak, failure drills, the demo script end to end.

## Decisions, open questions, builder's calls

**Calls made in this design (Claude's proposals, not yet confirmed)**

- OPC UA only; Modbus deferred.
- Go for the gateway, Rust for the modelling engine, historian sink and API, TypeScript for the UI (see Stack).
- Plain JSON payloads on an ISA-95 tree, contracts in JSON Schema with generated types; Sparkplug B deferred. QoS 1 everywhere, with idempotent historian writes.
- Postgres/TimescaleDB holds history plus models and gateway configs with full revision history; JSON export is for backup only.
- Event rules as config, authored in the mapping editor: rising edge (the main source of counts on this rig), falling edge, threshold, counter delta (for PLCs that keep counters).
- Message timestamps from the OPC UA source timestamp, gateway time as fallback; NTP on all hosts.
- Gateway buffer in bbolt (embedded, pure Go), capped by disk size.
- Web UI in React and TypeScript; Grafana for dashboards until our UI needs its own.

**Open questions**

- [ ] Partner: would they add part and reject counters in the PLC (a small change)? Also confirm the OPC UA runtime licence on both PLCs.
- [ ] Partner: model and firmware of the second station's controller.
- [ ] Air pressure sensor: present. Confirm its tag, units and normal operating range.
- [ ] Ideal cycle time: measure it on the rig (best sustained cycle at normal speed) and set it as an OEE parameter in the mapping editor. Planned run time for the demo = the session length.
- [ ] Product sizing for the performance targets: tags and lines at a typical target customer site.

**Left to the builder**: internal service APIs, repo layout, test strategy, container images, exact Grafana panels, and naming within the topic conventions above.
