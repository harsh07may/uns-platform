# Security and Governance Model

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30
**Extends:** `docs/mvp/mvp-design.md` §Security and operations, which covers transport security
correctly but has no identity, authorisation, tenancy or audit model (gap I-3.6)

---

## 1. Framing: zones and conduits

An industrial security review will assess this platform using IEC 62443's vocabulary, not a cloud
security checklist. The structure is zones — groups of assets with common security requirements —
and conduits, the governed communication channels between them, with boundaries derived from a risk
assessment rather than from the org chart (F-16).

```
┌─ ZONE 1: PROCESS / CONTROL (Purdue L0–L2) ──── SL-T 2 ──────────────────────┐
│  PLCs, sensors, drives, local HMI.                                          │
│  Our footprint: the edge gateway only.                                      │
│  Rules: no inbound connection from any higher zone. Gateway reads only.     │
└───────────────────────────────┬─────────────────────────────────────────────┘
                   CONDUIT A    │  OPC UA, Basic256Sha256 Sign & Encrypt,
                                │  gateway → server, read-only account.
                                │  Initiated by the gateway, inside the zone.
┌───────────────────────────────┴─────────────────────────────────────────────┐
│  (the gateway sits at the Zone 1 / Zone 2 boundary — see §2)                │
└───────────────────────────────┬─────────────────────────────────────────────┘
                   CONDUIT B    │  MQTT 5 over TLS 1.3, mutual X.509.
                                │  OUTBOUND ONLY from the gateway. One port.
                                │  Firewall: deny all inbound to Zone 1.
┌───────────────────────────────┴─ ZONE 2: OPERATIONS / DMZ (L3) ── SL-T 2 ───┐
│  MQTT broker, site platform, Postgres, TimescaleDB.                         │
│  No direct path from Zone 3 to Zone 1.                                      │
└───────────────────────────────┬─────────────────────────────────────────────┘
                   CONDUIT C    │  HTTPS (i3X, MCP, control API, UI) and
                                │  MQTT/TLS subscribe. Authenticated,
                                │  authorised, namespace-scoped, audited.
┌───────────────────────────────┴─ ZONE 3: ENTERPRISE (L4/L5) ──── SL-T 1 ────┐
│  Dashboards, MES/ERP, lakehouse, AI agents, people.                         │
└─────────────────────────────────────────────────────────────────────────────┘
```

Mapping to 62443-3-3 FR5 "Restricted Data Flow": **SR5.1** network segmentation is the three zones;
**SR5.2** zone boundary protection is conduits A–C with their stated direction and protocol
restrictions; **SR5.4** application partitioning is the gateway/platform split, which exists partly
for this reason (ADR-0011).

**The architectural property worth stating plainly:** no component of this platform ever accepts an
inbound connection into the control zone, and no component contains a code path that writes to a
controller. Both are enforced and tested, not merely documented (ADR-0012). This converts the
hardest part of the security review — "what can this thing do to my plant?" — into a short
conversation.

---

## 2. Gateway placement

The gateway is the only component touching the control network, which makes its placement the most
consequential deployment decision.

| Option | Assessment |
| --- | --- |
| Inside Zone 1, dual-homed to Zone 2 | **Recommended.** The gateway becomes the conduit. Firewall between its interfaces permits only outbound MQTT. Matches the existing MVP design's X1/X2 subnet observation. |
| In Zone 2, reaching into Zone 1 | Requires an inbound rule to the control network. Avoid. |
| On the PLC network with no segmentation | Acceptable only on an isolated test rig. |

Hardening requirements for the gateway host: no inbound services except the metrics endpoint bound
to the Zone 2 interface; no interactive shell in the container image; read-only root filesystem with
a writable volume only for the outbox and last-good config; non-root user; outbound firewall rule
limited to broker host and port.

---

## 3. Identity

Three classes of principal, deliberately distinct because they have different lifetimes, different
rotation stories and different blast radii.

| Principal | Mechanism | Lifetime | Notes |
| --- | --- | --- | --- |
| **People** | OIDC / OAuth 2.0 against the customer's identity provider | Session, short | We never store passwords and never become a second user directory. Group claims map to roles (§4.3). MFA is the IdP's responsibility. |
| **Services and gateways** | Mutual TLS, X.509 client certificates | Certificate validity, ≤ 1 year | The certificate CN is the identity used for broker ACLs and audit attribution. |
| **Applications and agents** | Scoped bearer tokens issued by the platform | Configurable, default 90 days, renewable | Carry an explicit role and namespace scope. Revocable individually. This is how an i3X or MCP client authenticates. |

Rejected: a built-in user database as the primary mechanism (enterprises will not accept a second
directory; a local break-glass admin exists for initial setup and disaster recovery only, and its
use is audited loudly); shared API keys without scope (the existing plan's "API keys for the MVP" —
acceptable only as a time-boxed MVP shortcut, recorded as such).

---

## 4. Authorisation

### 4.1 The model

Authorisation is the pair **(role, namespace scope)**. A role says what kind of action; a scope says
where. This is the shape the UNS problem actually has — "who may see or publish which subtree" — and
it is the prerequisite for both multi-site federation and safe agent access (F-32).

```
Grant := (principal, role, scope)
  scope := a namespace subtree expressed as a location-path prefix,
           e.g. acme/*  ·  acme/lab/*  ·  acme/lab/assembly/line1/*
```

A principal may hold several grants. Permission is the union. There is no deny rule: deny-by-default
plus unioned allows is simpler to reason about and to compile into broker ACLs, and negative rules
in an ACL system are a reliable source of incidents.

### 4.2 Permissions

| Permission | Meaning |
| --- | --- |
| `namespace:read` | Subscribe to and query the namespace within scope |
| `raw:read` | Read the raw plane within scope. Separate because raw data is uncontextualised and often more sensitive |
| `history:read` | Query historical values within scope |
| `model:read` / `model:write` | View / edit asset types and mappings |
| `contract:publish` | Publish a contract version — the sensitive one |
| `contract:retire` | Retire a contract version, clearing retained topics |
| `gateway:read` / `gateway:write` | View / configure gateways |
| `config:deploy` | Push a configuration revision to a gateway |
| `audit:read` | Read the audit log |
| `admin` | Manage principals, roles and grants |

### 4.3 Default roles

| Role | Permissions | Intended for |
| --- | --- | --- |
| `viewer` | `namespace:read`, `history:read` | Dashboards, analysts, most consumers |
| `consumer` | viewer + `raw:read` | Integrations needing uncontextualised data |
| `modeller` | consumer + `model:read/write` | The namespace owner, day to day |
| `publisher` | modeller + `contract:publish` | Senior engineer or reviewer |
| `operator` | viewer + `gateway:read/write`, `config:deploy` | Platform operator |
| `auditor` | `audit:read`, `namespace:read` | Security and compliance |
| `admin` | all | Platform administrator |

`contract:publish` is separated from `model:write` deliberately: editing a draft is routine,
publishing an interface that other systems depend on is not. That separation is what makes the
review workflow meaningful rather than a formality.

### 4.4 Broker ACL generation

**Grants are the single source of truth; broker ACLs are generated from them.** The existing plan
has hand-written ACLs in `deploy/mosquitto/acl` while authorisation intent would live in the
platform — two sources of truth for one policy, which will drift (gap I-6).

The generator compiles grants into the target broker's ACL format:

```
grant(svc-grafana, viewer, acme/lab/*)
  → read   uns/v1/acme/lab/#
  → deny   raw/v1/#          (no raw:read)
  → deny   sys/v1/#
```

Structural rules applied to every generated ACL set:

| Principal | Writes | Reads |
| --- | --- | --- |
| Gateway `<id>` | `raw/v1/<id>/#`, `sys/v1/health/<id>`, `sys/v1/metrics/<id>`, `sys/v1/config/<id>/reported` | `sys/v1/config/<id>/desired` |
| Namespace publisher (platform) | `uns/v1/#` | `raw/v1/#` |
| Control plane | `sys/v1/config/+/desired` | `sys/v1/config/+/reported`, `sys/v1/health/#` |
| Historian sink | `sys/v1/health/historian`, `sys/v1/metrics/historian` | `raw/v1/#`, `uns/v1/#` |
| Any consumer | nothing | per grant |

**No consumer ever has write access to any plane.** A UNS where consumers can publish is not a
namespace, it is a shared mutable bus.

Regeneration is a control-plane operation with its own audit entry, and the generated ACL is
diffed against the running broker configuration on a schedule so manual drift is detected.

### 4.5 Tenancy

Single-tenant per deployment for Phase 0–3. Namespace-scoped grants are the forward-compatible
foundation: a tenant becomes a top-level scope boundary with no change to the authorisation model.
Full multi-tenancy — separate encryption contexts, per-tenant quotas, noisy-neighbour isolation — is
deferred to Phase 4 and only matters for a hosted offering (`../product/scope-and-boundaries.md` §4).

---

## 5. Transport and cryptography

Carried from the existing design, which is sound, with gaps closed.

| Channel | Requirement |
| --- | --- |
| OPC UA | `Basic256Sha256`, `SignAndEncrypt`, dedicated read-only account, certificates explicitly trusted on both sides. Security `None` permitted only behind an explicit insecure-mode flag, dev and test only. |
| MQTT | TLS 1.3 preferred, 1.2 minimum. Mutual X.509 for services. `require_certificate true`, `allow_anonymous false`, identity taken from the certificate. |
| HTTPS | TLS 1.3 preferred, 1.2 minimum. HSTS. Modern cipher suites only. |
| Browser to broker | MQTT over WebSockets with a short-lived token, read-only scope. The token is not a certificate and must not carry service privileges. |
| At rest | Database and filesystem encryption are the platform operator's responsibility (LUKS, cloud volume encryption). We do not implement application-level encryption of time series; it defeats compression and query performance for a threat better addressed at the volume layer. Stated so the decision is visible rather than absent. |
| Edge outbox at rest | Unencrypted by default; it holds the same data as the control network it sits on. Encrypted-volume guidance in the deployment documentation for regulated sites. |

**Certificate lifecycle.** Issuance via the customer's CA where one exists, or a platform-managed
CA for the gateway fleet; rotation before expiry with overlap; expiry alerting at 30, 14 and 7 days
as an SLO rather than a log line; revocation via CRL or short-lived certificates. The existing
design's "expiry monitored" is necessary but not sufficient — a certificate that expires on a
gateway in a locked cabinet is an outage.

**Secrets.** Never in configuration revisions, which are diffable and exportable. Bootstrap secrets
come from environment variables or a mounted secret file; the existing `password_env` pattern is
correct and is retained. External secret-store integration from Phase 2.

---

## 6. Data governance

Governance of *data* — contracts, validation, versioning, lineage, quality — is specified in
`namespace-and-contracts.md`. This section covers governance of *change*.

### 6.1 Change control

Every control-plane artefact is an immutable revision with author, timestamp, parent revision and a
computed diff. This generalises the mechanism the existing design already applies to gateway
configuration — which was the right instinct applied in one place.

| Artefact | Review required | Rationale |
| --- | --- | --- |
| Asset type draft | no | Editing a draft changes nothing externally |
| Mapping / binding | no | Affects values, not the interface; caught by validation |
| **Contract publication (minor/patch)** | configurable, default no | Compatible by construction |
| **Contract publication (major)** | **yes** | Breaks consumers; the undetectable semantic-change case lives here (`namespace-and-contracts.md` §4.2) |
| **Contract retirement** | **yes** | Clears retained topics; irreversible from a consumer's view |
| Gateway configuration deploy | configurable, default no | Already has validate-then-apply with last-good fallback |
| Grants and roles | **yes** | Privilege change |
| Namespace profile change | **yes** | Changes every topic address under it |

Review is approval by a principal holding the relevant permission, who is not the author, recorded
against the revision. Deliberately lightweight: a plant has two engineers, not a change advisory
board, and governance that cannot be completed in a morning will be bypassed.

### 6.2 Audit log

Append-only, tamper-evident, exportable. Separate from application logs because its retention,
access control and integrity requirements differ.

| Recorded | Fields |
| --- | --- |
| Control-plane change | actor, time, artefact kind and id, revision before/after, diff, review and approver |
| Contract lifecycle | publish, deprecate, retire, with affected subscribers at the time of the action |
| Authentication | success and failure, principal, source address, mechanism |
| Authorisation denial | principal, attempted action, scope |
| Token lifecycle | issue, renew, revoke, with scope |
| Configuration deploy | gateway, revision, result, error |
| Data access by agents | MCP tool invocations with principal, tool, arguments and scope |
| Quarantine override and replay | actor, records affected |
| Break-glass admin use | loudly, with an alert |

Integrity: each entry carries a hash chained to its predecessor, so deletion or alteration is
detectable. Full cryptographic signing and external anchoring are deferred — the hash chain is the
proportionate measure, and claiming more would be security theatre.

Retention: 2 years by default, configurable; never subject to the time-series retention policy.

The last row of the table is the one that answers F-31 directly: when an AI agent reads plant data,
there is a record of exactly what it read, under whose authority and within which scope.

---

## 7. Agent-specific controls

Agent access is a new attack surface and the market's unanswered governance question (F-25, F-31),
so it gets explicit controls rather than inheriting the human ones.

| Control | Requirement |
| --- | --- |
| Read-only | The MCP server exposes no mutating tool. Not a configuration option. |
| Same authorisation model | An agent holds a scoped token with a role. No special path, no elevated access. |
| Default scope | Narrowest, explicitly granted. No "all namespaces" default. |
| Every invocation audited | Tool, arguments, principal, scope, result size. |
| Rate and volume limits | Per token, to bound both cost and exfiltration. |
| No raw plane by default | Agents get contextualised, contracted data. Raw access requires `raw:read` explicitly. |
| Contract as context | The agent reads units, ranges and descriptions from the contract, which is what stops it misreading a value — the "context engineering" gap the analysts name (F-25). |

---

## 8. Threats considered

| Threat | Mitigation | Residual |
| --- | --- | --- |
| Compromised gateway used to attack PLCs | No write path exists in the binary (tested); read-only OPC UA account; gateway cannot open inbound connections | A compromised host could run other software; host hardening is the operator's responsibility |
| Compromised gateway credential | Per-gateway certificate; ACL limits it to its own `raw/v1/<id>` prefix and its own config topics | Can publish false data under its own prefix; detectable by gap and rate anomaly |
| Malicious or buggy consumer | No consumer has write access to any plane; rate limits; scoped tokens | Can exhaust its own quota |
| Unauthorised namespace read | Deny by default; namespace-scoped grants compiled into broker ACLs | Over-broad grant by an administrator; mitigated by audit and grant review |
| Silent contract change breaking consumers | Computed compatibility classification; major changes on new paths; review required; subscriber list shown before publish | Semantic change with identical shape — review is the only control (stated honestly) |
| Data loss presented as completeness | Sequence-based gap detection independent of the publisher's own reporting; completeness SLO | A gateway that never started is absent from the record; mitigated by fleet inventory expecting it |
| Replay or injection on MQTT | Mutual TLS; per-publisher sequence; event-time ordering rejects stale overwrites | — |
| Credential in a config export | Secrets are structurally excluded from revisions | Operator pasting a secret into a free-text metadata field; linted at save |
| Agent exfiltrating plant data | Scoped tokens, volume limits, full audit | An authorised agent within scope is doing what it was permitted to do |
| Supply chain | Pinned dependencies, SBOM per release, reproducible container builds, signed images | — |

---

## 9. Compliance posture

Not certifications — a statement of what the architecture supports, so a buyer's security review can
start from facts.

| Framework | Posture |
| --- | --- |
| IEC 62443-3-3 | Architecture maps to FR5 (SR5.1, SR5.2, SR5.4) as in §1. A full control-by-control claim requires a product security assessment, which is not in scope for the planning phase. |
| NIS2 / Cyber Resilience Act | Relevant to EU customers. Implications: coordinated vulnerability disclosure, SBOM, security update commitments for the supported lifetime. Phase 2 commercial work, noted here so it is not a surprise. |
| GDPR | The platform handles machine data, not personal data, with one exception: operator identity where a plant associates production with a person. Treated as an explicit modelling warning — do not put personnel identifiers in asset metadata — rather than a platform feature. |
| 21 CFR Part 11 / GxP | Pharma customers will ask. The audit log's hash chain, immutable revisions and attributed approvals are the foundation; full validation support (IQ/OQ/PQ documentation) is a vertical investment, not committed. |
