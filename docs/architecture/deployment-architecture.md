# Deployment Architecture

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30

---

## 1. Deployment units

Two, and the split is load-bearing (ADR-0011).

| Unit | Contents | Runs | Why separate |
| --- | --- | --- | --- |
| **Edge gateway** | C1–C6: protocol adapters, edge derivation, durable outbox, publisher, config agent, health | OT zone, next to the controllers | Different security zone, different failure domain, different upgrade cadence, and it must keep buffering when the platform is down. This separation is required by IEC 62443 application partitioning (SR5.4) as well as by function |
| **Site platform** | D1–D9 and P1–P10 and I1–I5 as one binary with internal module boundaries | Operations zone / DMZ | Everything that shares a database and a lifecycle. Splitting it further would add deployment surface without adding isolation |

Plus three pieces of infrastructure we do not build: the MQTT broker, Postgres with TimescaleDB,
and (optionally) Grafana.

**Why not more services.** Ten control-plane and nine data-plane components inside one binary is a
deliberate choice against the instinct to make each one a service. They share a database, a
transaction boundary and a release cycle; separating them would buy independent scaling nobody needs
at single-site volumes and cost a distributed system's failure modes. Module boundaries are enforced
by package structure and dependency rules, so a later split follows a seam that already exists.
Split when deployment forces it — when one component's resource profile genuinely diverges — not to
match a diagram.

---

## 2. Single-site deployment — the default

The realistic target: one plant, one industrial PC or VM, no Kubernetes, no platform team.

```
┌─ OT ZONE (control network) ──────────────────────────────────────────────┐
│                                                                          │
│   PLC ─┐                                                                 │
│   PLC ─┼── OPC UA ──▶ ┌──────────────────────────┐                       │
│   Sim ─┘              │  EDGE GATEWAY            │                       │
│                       │  container or binary     │                       │
│                       │  volume: outbox + config │                       │
│                       └────────────┬─────────────┘                       │
└────────────────────────────────────┼─────────────────────────────────────-┘
                                     │  MQTT 5 / TLS 1.3, mutual X.509
                                     │  OUTBOUND ONLY, one port
┌─ OPERATIONS ZONE ───────────────────┼────────────────────────────────────┐
│                                     ▼                                    │
│  ┌──────────────┐  ┌──────────────────────────┐  ┌────────────────────┐   │
│  │ MQTT broker  │◀▶│  SITE PLATFORM           │─▶│ Postgres +         │   │
│  │ Mosquitto    │  │  data + control + API+UI │  │ TimescaleDB        │   │
│  │ TLS, ACL,    │  └──────────┬───────────────┘  │ control plane      │   │
│  │ persistence  │             │                  │ + time series      │   │
│  └──────────────┘             │                  └────────────────────┘   │
│                               ▼                                           │
│                        ┌──────────────┐                                   │
│                        │  Grafana     │  optional                         │
│                        └──────────────┘                                   │
└──────────────────────────────────────────────────────────────────────────-┘
                                     │ HTTPS / MQTT-WSS
┌─ ENTERPRISE ZONE ───────────────────┼────────────────────────────────────┐
│   browsers · MES/ERP · analytics · AI agents · egress to Kafka           │
└──────────────────────────────────────────────────────────────────────────┘
```

| Aspect | Specification |
| --- | --- |
| Orchestration | Docker Compose. One file, pinned image tags, named volumes |
| Host sizing (proposed, OQ-5) | 4 vCPU, 16 GB RAM, 500 GB SSD for ~10,000 tags at 1,000 changes/s with 90-day retention |
| Gateway sizing | 1 vCPU, 512 MB RAM, 4 GB disk for the outbox |
| Database | One Postgres instance, two logical schemas: `control` and `history`. Same instance because a single site does not justify two to operate, and the control plane is small |
| Persistence | Broker persistence on, autosave bounded; Postgres on a separate volume from the OS |
| Time | NTP mandatory on every host; the gateway measures and reports PLC-to-host skew |
| Network | Gateway dual-homed, firewall permitting only outbound MQTT from the OT interface |

### 2.1 Gateway distribution

One gateway per network segment, per plant area, or per controller vendor — whichever boundary
limits blast radius and keeps each gateway's tag count within its limit. More than one gateway is
the normal case, not the exception, which is why fleet inventory (P8) is needed from the first real
deployment rather than from Phase 3.

---

## 3. Kubernetes deployment — Phase 2

For customers whose IT already runs Kubernetes. A Helm chart, not a different architecture.

| Component | Kubernetes shape |
| --- | --- |
| Site platform | Deployment, 1 replica in Phase 2; HPA only once the i3X API is the bottleneck |
| Broker | StatefulSet with a persistent volume, or a managed broker |
| Postgres/Timescale | StatefulSet, or the customer's managed Postgres |
| Edge gateway | **Not in Kubernetes.** It belongs in the OT zone on OT hardware. Where a plant genuinely runs k3s at the edge, a DaemonSet is possible, but the default assumption is a container or binary on an industrial PC |
| Config | ConfigMap for bootstrap, Secret for credentials; product configuration still arrives over `sys/v1/config` |

Hard requirement: **Kubernetes must never become the only supported path.** The majority of target
sites do not have it, and a platform that requires it has excluded its own market.

---

## 4. Multi-site federation — Phase 3

The hard part is governance, not bridging (F-32).

```
   SITE A                      SITE B                      SITE C
 ┌──────────┐               ┌──────────┐               ┌──────────┐
 │ gateways │               │ gateways │               │ gateways │
 │ platform │               │ platform │               │ platform │
 │ broker   │               │ broker   │               │ broker   │
 └────┬─────┘               └────┬─────┘               └────┬─────┘
      │  bridge: filtered          │                        │
      │  uns/v1 subtree,           │                        │
      │  outbound only             │                        │
      └──────────────┬─────────────┴────────────┬───────────┘
                     ▼                          ▼
          ┌────────────────────────────────────────────────┐
          │ ENTERPRISE                                     │
          │  broker (aggregated, read-only namespace)      │
          │  central CONTRACT REGISTRY  ──── replicates ──▶│ to each site
          │  cross-site read API (i3X) · fleet overview    │
          └────────────────────────────────────────────────┘
```

### 4.1 Principles

1. **Sites are autonomous.** A site keeps acquiring, modelling, validating and historising with the
   enterprise link down. The enterprise layer is an aggregation, never a dependency. This is the
   single most important federation rule and the one most often violated.
2. **Contracts flow down, data flows up.** The central registry is authoritative for contract
   definitions — which is what makes cross-site comparison meaningful (UC-8). Data moves the other
   way, filtered.
3. **Bridges are outbound and filtered.** Each site bridges a selected `uns/v1` subtree, never the
   raw or system planes, and never `#`.
4. **Enterprise namespace is read-only.** Nothing publishes into it except site bridges. Writable
   aggregation is how two sites start disagreeing about the same topic.
5. **Loop prevention explicitly.** Topic filters plus a site identity segment; bridge configuration
   is generated from the site registry, not hand-written, because a hand-written bridge loop is a
   broker-melting outage.
6. **Per-site identity and isolation.** Each site's bridge is a distinct principal with grants
   limited to its own subtree. A compromised site cannot publish into another's namespace.

### 4.2 Open design questions for Phase 3

Recorded now because they shape Phase 1 and 2 choices:

- Location-path uniqueness across sites: does the enterprise segment of the path guarantee it, or is
  a site identity prefix injected at the bridge? (Prefer the former — it is why `enterprise` and
  `site` are the two required profile levels.)
- Contract version skew between sites during a staged rollout: the registry must express "site A is
  on `conveyor@2.0.0`, site B on `1.3.0`" and the enterprise namespace must carry both.
- Whether the enterprise layer historises or only aggregates current state. Historising duplicates
  storage; not historising makes cross-site historical queries a federated query problem.

---

## 5. Environments

| Environment | Purpose | Shape |
| --- | --- | --- |
| **Development** | Engineering | Compose with the scripted OPC UA test server (carried from the existing plan, Task 3) |
| **Test / CI** | Automated verification | Compose plus Toxiproxy for the failure drills; i3X conformance suite run against a seeded namespace |
| **Staging** | Customer validation of models and contracts before production | Full stack, a real gateway against a simulator or a read-only tap of production sources |
| **Production** | — | §2 or §3 |

Promotion is config-as-code: `uns export` from staging, review the diff in Git, `uns apply` to
production (`api-and-extensibility.md` §7). Models and contracts promote; gateway identities,
certificates and endpoints do not — they are per-environment bootstrap.

---

## 6. Sizing guidance

Proposed, pending OQ-5. Stated as a table because "it depends" is not deployable guidance.

| Site scale | Tags | Changes/s | Gateways | Platform | Storage, 90 d |
| --- | --- | --- | --- | --- | --- |
| Rig / pilot | < 500 | < 50 | 1 | 2 vCPU, 8 GB | 20 GB |
| Small plant | 2,000 | 200 | 1–2 | 4 vCPU, 16 GB | 100 GB |
| Medium plant | 10,000 | 1,000 | 2–4 | 8 vCPU, 32 GB | 500 GB |
| Large plant | 50,000 | 5,000 | 5–10 | 16 vCPU, 64 GB, separate DB host | 2.5 TB |

Above the large-plant row, the architecture needs revisiting rather than scaling: a separate
database host, broker clustering, and the modelling-throughput trigger in ADR-0010 all land around
there.

---

## 7. Operational constraints the design must respect

| Constraint | Consequence |
| --- | --- |
| **No internet required** | No licence phone-home on the data path, no CDN in the UI, no telemetry required for operation. A plant network may be air-gapped |
| **Restricted outbound** | One destination and port from the OT zone. Everything else is a firewall-change request taking weeks |
| **Infrequent, nervous upgrades** | Forward-only migrations, N-1 compatibility, rollback by redeploying an earlier image. A plant may skip releases |
| **No platform team** | Install must be one file and one command. Defaults must be production-safe |
| **Physical access is hard** | A gateway may be in a locked cabinet. Remote diagnosis must be sufficient; this is why gateway health and the diagnostic bundle matter |
| **Hardware is old** | The gateway must run on a modest industrial PC, which is why it is a single static binary with an embedded outbox and no runtime dependencies |
| **Change windows are scarce** | Adding a consumer must require no plant-side change at all — the core UNS promise (UC-3) |
