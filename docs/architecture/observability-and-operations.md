# Observability and Operational Requirements

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30
**Extends:** `docs/mvp/mvp-design.md` §Security and operations, which specifies service health and
metrics correctly but has no data observability, no SLOs and no upgrade story (gap I-3.9)

---

## 1. The distinction that matters

Two questions, two different answers, and most industrial platforms only answer the first:

| Question | Answer | Audience |
| --- | --- | --- |
| **Is the software working?** | Service observability: processes up, queues drained, latency within budget, errors low. | Platform operator |
| **Is the data trustworthy?** | **Data observability:** is every source reporting, is any interval incomplete, is anything stale, is anything failing its contract, are the numbers derived from the model we think they are. | Namespace owner, data consumer |

A plant does not care that the historian process has 99.95% uptime if line 3 silently stopped
reporting at 06:00. Data observability is therefore a first-class capability here, and it is the
observable face of the completeness differentiator
(`../product/vision-and-positioning.md` §4.2).

---

## 2. Service observability

### 2.1 Metrics

Prometheus text format on `/metrics` per component. **We run no monitoring server** — customers
have one, and shipping another is scope we rejected (`capability-model.md` §10).

Every component also publishes a metrics snapshot to `sys/v1/metrics/<service-id>` every 10 s, so
the MVP can display and historise metrics without Prometheus being deployed. Both surfaces exist
because the first suits a plant with no IT monitoring and the second suits one with it; this is
carried from the existing design, which got this right.

**Edge gateway**

| Metric | Type | Purpose |
| --- | --- | --- |
| `gw_published_total{source}` | counter | Throughput |
| `gw_publish_latency_ms{quantile}` | summary | Outbox enqueue to PUBACK |
| `gw_outbox_depth`, `gw_outbox_bytes` | gauge | The leading indicator of every delivery problem |
| `gw_outbox_dropped_total` | counter | **Alert on any increase.** Means the cap was reached and data was discarded |
| `gw_source_connected{source}` | gauge | Per-source connection state |
| `gw_source_reconnects_total{source}` | counter | Flapping link detection |
| `gw_clock_skew_ms{source}` | gauge | Source timestamps are untrustworthy above threshold |
| `gw_config_revision` | gauge | Which revision is actually running |
| `gw_samples_dropped_total{reason}` | counter | Decode failures, unsupported variant types |

**Site platform**

| Metric | Type | Purpose |
| --- | --- | --- |
| `ingest_messages_total{plane}` | counter | |
| `transform_latency_ms{quantile}` | summary | Decode to publish-ready |
| `pipeline_lag_ms{quantile}` | summary | **Event time to processing time.** The single most diagnostic platform metric |
| `contract_validations_total{contract,result}` | counter | Feeds the conformance SLO |
| `quarantine_records_total{contract,rule}` | counter | **Alert on any increase** |
| `kpi_recomputations_total{kpi,reason}` | counter | `reason=late_data` reveals link quality |
| `window_state_restored` | gauge | Confirms a restart resumed rather than reset |
| `historian_rows_inserted_total`, `historian_duplicates_dropped_total` | counter | |
| `historian_flush_ms{quantile}` | summary | Guards the replay-rate requirement |
| `egress_deliveries_total{sink,result}`, `egress_retry_total{sink}` | counter | |
| `api_requests_total{endpoint,status}`, `api_latency_ms{quantile}` | counter/summary | |

### 2.2 Health

`sys/v1/health/<service-id>`, retained, and registered as the MQTT last-will so a lost component is
visible within the keepalive interval without any polling. Payload: status, version, uptime,
config revision, per-source state, clock skew. This mechanism is carried unchanged from the existing
design and is the cheapest high-value piece of operational instrumentation in the system.

### 2.3 Logs

Structured JSON to stdout; the customer's collector takes it from there. Levels used with
discipline: `error` means a human must act; `warn` means degraded but handled; `info` means a state
change worth a record; `debug` is off in production. Every log line carries `service`, `gateway_id`
or `site_id`, and — where applicable — `source_id`, `topic`, `contract` and `revision`, so a log
line can be joined to a data problem.

Never logged: tag values at `info` or above (volume, and potentially sensitive process data),
credentials, tokens, or certificate private material.

### 2.4 Tracing

OTLP traces on the **control plane only**: API requests, contract publication, configuration
deployment, review workflows. These are request/response spans where tracing earns its cost.

The data plane is deliberately not traced with spans. It is asynchronous, high-volume and
fan-in/fan-out; per-message spans would cost more than the pipeline itself and produce traces nobody
reads. Correlation there is by `(source_id, seq)` and `(topic, ts)`, which are already in the data
and already indexed — a better instrument for this shape of problem than a span tree. Recorded as a
deliberate omission rather than an oversight.

---

## 3. Data observability

This is the part competitors do not have (`../product/competitive-landscape.md` §2).

### 3.1 Per-source completeness

For every source, every minute, the platform records: samples received, sequence range, gaps
detected, duplicates dropped, quarantined records, and whether the gateway was connected.

Gap detection relies on the per-source sequence rather than on timestamps, which is what makes it
sound: a missing sequence number is unambiguous evidence, whereas a quiet interval may legitimately
mean "nothing changed". Where a source has a declared expected change rate, silence beyond that rate
is also recorded as a suspected gap.

The gateway-connected flag is what distinguishes "the source produced nothing" from "we were not
there to see it" — two situations that are identical in the data and completely different
operationally.

This rollup is what makes the question *"show me every minute of the last quarter where this line's
data was incomplete"* answerable, which is the concrete form of the completeness claim.

### 3.2 Per-topic freshness and staleness

Per namespace topic: last update time, age, declared expected rate, staleness flag and the reason.
Surfaced in the namespace explorer next to the value, because a value without its age is a
half-truth and the consumer persona's stated need is to know how fresh data is.

### 3.3 Contract conformance

Per contract version: validation attempts, failures by rule, quarantine depth, and the list of
publishers producing failures. A rising conformance failure rate is usually the first visible
symptom of an upstream change nobody announced.

### 3.4 Lineage health

Bindings whose source tags have stopped reporting; KPIs whose inputs are stale or incomplete, so a
derived number is flagged rather than quietly wrong; contracts with no publisher; topics with no
subscriber (a cleanup signal, not an error).

### 3.5 SLOs

Six, with the measurement window and the burn alert defined. Targets marked *(proposed)* are
pending OQ-5, since several derive from the site-size assumption.

| SLO | Definition | Target | Window |
| --- | --- | --- | --- |
| **Freshness** | p95 source-timestamp to namespace-publish latency | < 1 s excluding OPC UA sampling interval *(proposed)* | 1 h rolling |
| **Completeness** | minutes with zero detected gaps / total minutes, per source | ≥ 99.9% *(proposed)* | 30 d rolling |
| **Conformance** | publications passing contract validation / attempted | ≥ 99.99% *(proposed)* | 24 h rolling |
| **Durability** | samples accepted at the edge that reach the historian | 100%, no error budget | per incident |
| **Namespace availability** | successful i3X `/info` and broker connect probes | ≥ 99.9% | 30 d rolling |
| **Control-plane availability** | successful control API requests / total | ≥ 99.5% | 30 d rolling |

Durability has no error budget by design: it is the product claim, and an error budget on it would
be an admission that losing some data is acceptable. A durability breach is an incident with a
post-mortem, not a consumed budget.

### 3.6 Alerting

We define and expose SLOs and their burn rate; routing is the customer's Alertmanager or equivalent
(`capability-model.md` §10).

| Severity | Condition | Action |
| --- | --- | --- |
| **Critical** | Durability breach; outbox drops increasing; gateway offline > 5 min; broker unreachable from platform; historian not committing | Page |
| **Warning** | Completeness or freshness SLO burning faster than budget; conformance failures rising; outbox depth above threshold and climbing; certificate expiring within 14 days; clock skew above threshold | Ticket |
| **Info** | Contract deprecated with subscribers remaining; retirement window closing; topic with no subscriber; config deploy failed and rolled back cleanly | Digest |

Anti-requirement: no alert for a condition the system already handles correctly. A broker restart
that the outbox absorbed with no loss is an `info` event, not a page. Alerting on self-healing
events is how operators learn to ignore alerts.

---

## 4. Operational requirements

### 4.1 Deployment and upgrade

| Requirement | Specification |
| --- | --- |
| Install | Single Compose file or Helm chart; no manual database steps; schema created and migrated on start |
| Upgrade path | Forward-only migrations, each one tested against the previous release's schema; N-1 compatibility required so gateway and platform versions may differ by one minor release |
| Gateway/platform skew | The gateway must tolerate an older or newer platform by one minor version. The config schema carries a version and the gateway rejects a revision it cannot parse, keeping its last good one |
| Rollback | Platform: redeploy the previous image; migrations must be backward-compatible within a minor series. Config and models: redeploy an earlier revision, which is already the designed mechanism |
| Restart behaviour | No data loss on any component restart: the outbox covers the gateway, persistent MQTT sessions plus ack-after-commit cover the sink, persisted window state covers the KPI engine |
| Downtime budget | Platform restart ≤ 60 s with no data loss; the edge continues buffering throughout |
| Contract compatibility gate | Available as a CLI check for the customer's CI, so a contract change that would break consumers fails the pipeline before it reaches the platform |

### 4.2 Backup and recovery

| Data | Method | RPO | Notes |
| --- | --- | --- | --- |
| Control plane (models, contracts, mappings, grants, audit) | Postgres logical backup, hourly | 1 h | Small, highly valuable, and the one thing that is irreplaceable |
| Time series | Postgres/Timescale physical backup, daily + WAL | 24 h | Large; recoverable from the raw plane if the model is intact |
| Quarantine store | With the control plane | 1 h | |
| Gateway outbox | Not backed up | — | Transient by design; its contents are in flight |
| Certificates and secrets | The customer's existing secret management | — | We do not hold the only copy |

Recovery drills are a release-gate requirement, not a documentation exercise: restore the control
plane into a clean environment and confirm the namespace reconstructs and gateways reconnect.

### 4.3 Capacity and limits

Documented limits, and the behaviour at each, because an undocumented limit is discovered in
production. Values marked *(proposed)* pending OQ-5.

| Dimension | Limit | Behaviour at the limit |
| --- | --- | --- |
| Tags per gateway | 10,000 *(proposed)* | Config validation rejects the revision |
| Sustained rate per gateway | 1,000 changes/s *(proposed)* | Outbox depth grows; publish latency SLO burns |
| Outbox size | 2 GiB default, configurable | Oldest dropped and counted; `gw_outbox_dropped_total` increases; critical alert |
| Modelling throughput per node | 5,000 msg/s *(proposed)* | Pipeline lag grows; freshness SLO burns |
| Location path depth | 8 segments | Rejected by the namespace authority |
| Contract versions retained | Unlimited published, 1 deprecated per major | Retirement required before a third concurrent version |
| Historian retention | 90 days raw, configurable; compression after 7 days | Retention policy drops oldest chunks |

The existing design derives concrete constants from the proposed figures — `max_queued_messages
5000000` (one hour at 1,000 msg/s with headroom), a 2 GiB outbox, and a ≥ 12,000 msg/s replay
requirement. That derivation chain is now explicit in `../requirements/non-functional-requirements.md`
so that revising the site-size assumption updates the constants traceably rather than leaving them
as unexplained magic numbers (gap I-12).

### 4.4 Runbooks required before production

Not written yet; listed so they are scheduled rather than discovered. Each should be a page, with
the diagnostic query or command inline.

1. Gateway offline — distinguish host, network, broker and certificate causes
2. Outbox filling — identify whether the broker, the network or the sink is the constraint
3. Outbox dropped data — assess the loss window, decide whether to backfill from the source
4. Contract validation failures rising — identify the publisher and the changed field
5. KPI value disputed — walk the lineage backwards to the raw samples
6. Completeness SLO breached — gap attribution and backfill decision
7. Clock skew detected — PLC and host time source correction
8. Certificate expiry imminent — rotation without an outage
9. Broker migration (Mosquitto to EMQX) — session and retained-state transfer
10. Restore from backup — control plane first, then time series

### 4.5 Supportability

| Requirement | Specification |
| --- | --- |
| Diagnostic bundle | One command collects versions, config revisions, health, recent metrics, recent errors and SLO state, with values and secrets excluded |
| Version visibility | Every component reports its version on health and `/metrics`; the UI shows platform and per-gateway versions together, since skew is a common cause |
| Reproducibility | `contract` and `model_rev` on every message mean any disputed value can be recomputed exactly from stored raw data |
| Offline operation | The site platform must function with no internet access: no license phone-home on the data path, no CDN dependency in the UI, no telemetry required for operation |

The last row deserves emphasis: a plant's network may be air-gapped or heavily restricted, and a
data platform that stops working when it cannot reach a vendor endpoint is not deployable in that
environment.

---

## 5. Demonstrating reliability

The product claim is that completeness is provable. That means the drills are a release gate, not a
test suite we hope passes. The existing plan's failure drills are carried forward and extended:

| Drill | Pass criterion | Frequency |
| --- | --- | --- |
| Broker outage, 1 hour under load | Zero loss, zero duplicates, completeness record shows no gap | Every release |
| Network cut between gateway and broker | As above | Every release |
| Historian outage under load | As above | Every release |
| Gateway SIGKILL mid-publish | Sequence contiguous across the kill, zero duplicates | Every release |
| Platform restart mid-shift | KPI windows resume, not reset | Every release |
| Outbox cap exhaustion | Oldest dropped and counted, gateway survives, alert fires, completeness record shows the gap honestly | Every release |
| Clock skew injection | Skew detected and flagged, data still ingested | Every release |
| 72-hour soak | No leak, no drift, no degradation | Before each minor release |
| Hand-count reconciliation | 100 parts counted manually match exactly | Before each customer deployment |

The sixth row is the one that proves honesty rather than capability: when data genuinely is lost
because a cap was reached, the completeness record must say so. A system that under-reports its own
gaps is worse than one with no completeness record at all.
