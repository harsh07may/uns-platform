# Non-Functional Requirements

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30

**OQ-5 closed 2026-11-30: the target is a mid-tier plant.** The figures below were derived from
exactly that assumption, so confirming it settles them — the previously **(confirmed)** markers are
now **(confirmed)**. §1.1 keeps the derivation chain explicit so that a future change of target
updates the dependent constants traceably, rather than leaving them as unexplained magic numbers
(gap I-12).

---

## 1. Performance

### 1.1 Sizing assumption and what depends on it

```
TARGET (confirmed, OQ-5): a mid-tier plant is
    10,000 tags · 1,000 changes/s sustained · 90-day retention · 2-4 gateways

  ├─▶ NFR-PERF-1   sustained ingest rate per gateway       = 1,000 changes/s
  ├─▶ NFR-PERF-5   modelling throughput per node           = 5,000 msg/s  (5x headroom)
  ├─▶ NFR-REL-3    broker queue for a disconnected sink    = 1 h x 1,000/s x headroom
  │                                                        → max_queued_messages ≈ 5,000,000
  ├─▶ NFR-REL-4    edge outbox capacity                    = 24 h x 1,000/s x ~200 B
  │                                                        → 2 GiB default
  ├─▶ NFR-REL-5    replay rate to drain 1 h in 5 min       = 3,600,000 / 300 ≈ 12,000 msg/s
  └─▶ capacity     storage at 90 days                      ≈ 500 GB compressed
```

**Two distinctions that are easy to misread, so stated plainly:**

- **1,000 changes/s is both the site figure and the per-gateway rating.** A mid-tier plant generates
  about 1,000 changes/s in total, and each gateway is rated for 1,000 changes/s on its own. So one
  gateway can carry the whole plant. The 2–4 gateways in a real deployment exist for **network
  segmentation and blast radius** — one per area or per controller vendor — not for throughput.
  That gives 2–4x aggregate headroom at the target, which is deliberate.
- **10,000 tags is the site figure; NFR-SCALE-1's 10,000 tags is a per-gateway ceiling.** They
  coincide numerically and mean different things. At the target, a gateway carries roughly
  2,500–5,000 tags, i.e. half its limit.

If the target changes, every figure above changes with it. Nothing downstream should hard-code one
of these numbers without referencing this table.

### 1.2 Targets

| ID | Requirement | MVP target | Product baseline | Verification |
| --- | --- | --- | --- | --- |
| NFR-PERF-1 | Sustained ingest rate, one gateway | 1,000 changes/s | 1,000 changes/s **(confirmed)** | Load test, 10 min |
| NFR-PERF-2 | Source timestamp to namespace publish, p95 | < 1 s, excluding the OPC UA sampling interval | < 1 s **(confirmed)** | Load test; SLO |
| NFR-PERF-3 | Source timestamp to namespace publish, p99 | < 3 s | < 3 s **(confirmed)** | Load test |
| NFR-PERF-4 | Outbox append throughput | ≥ 12,000 items/s | ≥ 12,000 items/s | Benchmark, asserted in CI |
| NFR-PERF-5 | Modelling throughput, one node | 5,000 msg/s | 5,000 msg/s **(confirmed)** | Load test |
| NFR-PERF-6 | Historian batch flush, 5,000 rows | < 500 ms | < 500 ms | Integration test |
| NFR-PERF-7 | i3X `POST /objects/value`, 100 objects, p95 | — | < 200 ms | API load test |
| NFR-PERF-8 | i3X `POST /objects/history`, 1 day of one topic, p95 | — | < 2 s | API load test |
| NFR-PERF-9 | Namespace explorer initial render, 10,000 topics | < 2 s | < 2 s | UI performance test |
| NFR-PERF-10 | Contract validation overhead per publication | < 1 ms p99 | < 1 ms p99 | Benchmark |
| NFR-PERF-11 | Contract impact analysis, 10,000-topic namespace | — | < 5 s | Integration test |

NFR-PERF-10 matters more than it looks: validation sits in the publish path, and a contract-first
namespace is only viable if enforcement is close to free. If it is not, the first customer under
load will ask to switch it off.

---

## 2. Reliability

| ID | Requirement | Target | Verification |
| --- | --- | --- | --- |
| NFR-REL-1 | Data accepted at the edge and lost before reaching the historian | **Zero.** No error budget | Failure drills, every release |
| NFR-REL-2 | Duplicates stored in the historian | Zero | Drills; `duplicates_dropped` counter |
| NFR-REL-3 | Survivable sink outage with no loss | 1 hour at full rate | Drill: stop the sink 60 min under load |
| NFR-REL-4 | Survivable broker or network outage with no loss | 24 hours at full rate, default outbox | Drill: 1 h automated, 24 h before a customer deployment |
| NFR-REL-5 | Backlog drain rate after reconnection | 1 hour of backlog in ≤ 5 min (≥ 12,000 msg/s) | Drill |
| NFR-REL-6 | Behaviour when the outbox cap is reached | Oldest discarded, counted, alerted, **and recorded in the completeness record**; gateway keeps running | Drill |
| NFR-REL-7 | Recovery from an abrupt process kill | Sequence contiguous across the kill; zero duplicates | Drill: SIGKILL mid-publish |
| NFR-REL-8 | KPI window state across a platform restart | Resumes, does not reset | Drill: restart mid-shift |
| NFR-REL-9 | Platform restart duration with no data loss | ≤ 60 s | Measured in CI |
| NFR-REL-10 | Edge counting accuracy | 100 hand-counted parts match exactly | Manual acceptance before each customer deployment |
| NFR-REL-11 | Soak stability | 72 h with no leak, drift or degradation | Before each minor release |
| NFR-REL-12 | Clock-skew tolerance | Detected, reported, flagged above threshold; data still ingested | Drill: injected skew |

NFR-REL-1 has no error budget deliberately. It is the product claim, and an error budget on it
would concede that some loss is acceptable. A breach is an incident with a post-mortem, not a
consumed allowance.

---

## 3. Security

| ID | Requirement | Verification |
| --- | --- | --- |
| NFR-SEC-1 | No component contains a code path that writes to a controller | Automated source test, every build |
| NFR-SEC-2 | No component accepts an inbound connection into the control zone | Architecture review; port scan in CI |
| NFR-SEC-3 | All network traffic encrypted: TLS 1.2 minimum, 1.3 preferred; OPC UA Sign & Encrypt | Configuration test; insecure mode requires an explicit flag |
| NFR-SEC-4 | Deny by default on every authorisation decision | Authorisation test suite |
| NFR-SEC-5 | No consumer principal holds publish rights on any plane | Generated ACL assertion |
| NFR-SEC-6 | Secrets absent from revisions, exports, logs and diagnostic bundles | Automated scan in CI |
| NFR-SEC-7 | Audit log append-only and tamper-evident by hash chain | Integrity test |
| NFR-SEC-8 | Dependencies pinned; SBOM published per release; container images signed | Release pipeline |
| NFR-SEC-9 | No known critical or high CVE in a shipped image at release | Scan gate |
| NFR-SEC-10 | Credential rotation without downtime | Procedure test |
| NFR-SEC-11 | Architecture maps to IEC 62443-3-3 FR5 (SR5.1, SR5.2, SR5.4) | Documented in `../architecture/security-and-governance.md` §1 |

---

## 4. Scalability

| ID | Dimension | MVP | Product baseline | Behaviour at the limit |
| --- | --- | --- | --- | --- |
| NFR-SCALE-1 | Tags per gateway | 1,000 | 10,000 **(confirmed)** | Config validation rejects the revision |
| NFR-SCALE-2 | Gateways per site | 2 | 20 **(confirmed)** | Fleet view degrades to paged |
| NFR-SCALE-3 | Namespace topics per site | 2,000 | 100,000 **(confirmed)** | Explorer virtualises; index paged |
| NFR-SCALE-4 | Asset types per site | 20 | 500 | — |
| NFR-SCALE-5 | Assets per site | 100 | 20,000 | — |
| NFR-SCALE-6 | Contract versions per type | 3 | unlimited published, 1 deprecated per major | Retirement required before a third concurrent version |
| NFR-SCALE-7 | Concurrent API consumers | 5 | 200 | Rate limiting per token |
| NFR-SCALE-8 | Sites per enterprise (Phase 3) | — | 50 **(confirmed)** | — |
| NFR-SCALE-9 | Location path depth | 8 | 8 | Rejected by the namespace authority |

Scaling beyond the product baseline is an architecture decision, not a configuration change
(`../architecture/deployment-architecture.md` §6).

---

## 5. Compatibility and interoperability

| ID | Requirement |
| --- | --- |
| NFR-COMPAT-1 | Operate against any MQTT 5 broker supporting TLS with client certificates, ACLs, persistence, retained messages, last-will and persistent sessions. Every broker-facing feature must work on Mosquitto; if it does not, it is not a platform feature |
| NFR-COMPAT-2 | Pass the i3X 1.0 conformance test suite at Full Compliance, re-verified in CI |
| NFR-COMPAT-3 | Namespace payloads consumable by any MQTT client with no SDK and no broker-specific extension |
| NFR-COMPAT-4 | Gateway and platform interoperate across a one-minor-version skew in either direction |
| NFR-COMPAT-5 | Database migrations forward-only and backward-compatible within a minor series |
| NFR-COMPAT-6 | History schema treated as a published contract with a documented migration policy, because dashboards query it directly |
| NFR-COMPAT-7 | Units expressed as UCUM codes, not free text |
| NFR-COMPAT-8 | Timestamps RFC 3339 in UTC throughout; local time is a presentation concern only |
| NFR-COMPAT-9 | KPIs with a standard definition cite it, so values reconcile with other systems |
| NFR-COMPAT-10 | Every control-plane artefact exportable to and importable from YAML without loss |

---

## 6. Operability

| ID | Requirement |
| --- | --- |
| NFR-OPS-1 | Single-site install is one Compose file and one command, with no manual database steps |
| NFR-OPS-2 | Defaults are production-safe: a deployment left at its defaults must be secure and correct |
| NFR-OPS-3 | Full function with no internet access: no licence phone-home on the data path, no CDN in the UI, no telemetry required to operate |
| NFR-OPS-4 | One outbound destination and port required from the OT zone |
| NFR-OPS-5 | Gateway runs on 1 vCPU / 512 MB RAM as a single binary with no runtime dependencies |
| NFR-OPS-6 | Control-plane RPO ≤ 1 h; time-series RPO ≤ 24 h |
| NFR-OPS-7 | Control-plane restore verified as a release gate, not documented only |
| NFR-OPS-8 | Diagnostic bundle in one command, excluding values and secrets |
| NFR-OPS-9 | Every component reports its version on health and metrics; the UI shows platform and gateway versions together |
| NFR-OPS-10 | Any disputed value recomputable exactly from stored raw data using the recorded contract and model revision |
| NFR-OPS-11 | Rollback of platform, configuration, model and contract each by redeploying an earlier artefact |
| NFR-OPS-12 | Ten named runbooks exist before a production deployment (`../architecture/observability-and-operations.md` §4.4) |

---

## 7. Maintainability

These are development constraints, stated as requirements because they are the stated engineering
principles and the review found them breached by an existing decision
(`../research/gap-analysis.md` §5).

| ID | Requirement |
| --- | --- |
| NFR-MAINT-1 | Two deployment units — edge gateway and site platform — until a profiled requirement justifies a third (ADR-0011) |
| NFR-MAINT-2 | Two languages — Go for services, TypeScript for the UI — until a profiled requirement justifies a third (ADR-0010) |
| NFR-MAINT-3 | Message and contract schemas defined once, with types generated and drift failing CI |
| NFR-MAINT-4 | A new service, language, datastore or external dependency requires an ADR naming the requirement it satisfies |
| NFR-MAINT-5 | Module boundaries enforced by package structure and dependency rules, so a later split follows an existing seam |
| NFR-MAINT-6 | Every requirement traceable to a component and a use case, and every component traceable to requirements |
| NFR-MAINT-7 | Failure drills are release gates, executed automatically where possible |
| NFR-MAINT-8 | No feature may depend on a broker, database or identity-provider feature outside the documented minimum set |

---

## 8. Usability

| ID | Requirement |
| --- | --- |
| NFR-UX-1 | Raw data visible within 5 minutes of first connecting a gateway, with no modelling required |
| NFR-UX-2 | A tag promoted from raw observation to contracted attribute in under 10 interactions |
| NFR-UX-3 | A binding's transformed output visible against live data before publication |
| NFR-UX-4 | Every displayed value accompanied by its unit, age and staleness |
| NFR-UX-5 | Contract impact — affected topics and subscribers — visible before publication, never after |
| NFR-UX-6 | Namespace navigable by keyboard; every identifier selectable and copyable |
| NFR-UX-7 | Primary surfaces usable at 1280x800, which is what an industrial PC in a plant actually has |

NFR-UX-1 and NFR-UX-2 are the mitigation for the principal product risk: that contracts are
experienced as friction by the engineer doing the work
(`../product/vision-and-positioning.md` §8). They are requirements, not aspirations, because if
they fail the differentiator fails with them.
