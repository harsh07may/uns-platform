# Document Map

Twenty documents, four layers. Read down the layers: each one is grounded in the one above it, and
every claim traces back to the research.

```
  RESEARCH ─────▶ PRODUCT ─────▶ REQUIREMENTS ─────▶ ARCHITECTURE ─────▶ PLANS
  evidence        what & why     what it must do     how it fits         what to build
  (F-n findings)  for whom       (FR-/NFR- IDs)      (components)        (tasks)
                                                           │
                                                     DECISIONS (ADRs)
                                                     why it is this way
```

---

## Research — the evidence base

| Document | Contents |
| --- | --- |
| [`research/uns-domain-and-ecosystem.md`](research/uns-domain-and-ecosystem.md) | 38 numbered findings (`F-1`…`F-38`) on the UNS domain, the standards (ISA-95, Sparkplug B, OPC UA, ISO 22400, IEC 62443, i3X), the market structure and seven competitors' capabilities — each tagged by source quality. **Every other document cites this one.** |
| [`research/gap-analysis.md`](research/gap-analysis.md) | Audit of the two original planning documents: what was already sound, what was missing, twelve concrete specification defects (`I-1`…`I-12`), three cases of unnecessary complexity, and the differentiation opportunities found. |

## Product — what we are building, and for whom

| Document | Contents |
| --- | --- |
| [`product/vision-and-positioning.md`](product/vision-and-positioning.md) | The problem, the vision, the positioning statement, the three defended differentiators, what we are not, and the risks to the position. |
| [`product/users-and-use-cases.md`](product/users-and-use-cases.md) | Four user types and a channel, the non-users we decline to serve, and nine industrial use cases (`UC-1`…`UC-9`) phased and traced to requirements. |
| [`product/scope-and-boundaries.md`](product/scope-and-boundaries.md) | The product boundary: in scope, permanent non-goals, deferred work, every integration point, and the eight open questions (`OQ-1`…`OQ-8`) with owners. |
| [`product/competitive-landscape.md`](product/competitive-landscape.md) | Market structure, a capability-by-capability comparison against six competitors, a read on each, and what we must not do. |

## Requirements — what it must do

| Document | Contents |
| --- | --- |
| [`requirements/functional-requirements.md`](requirements/functional-requirements.md) | 115 requirements in twelve groups (`FR-CONN`, `FR-ING`, `FR-NS`, `FR-MOD`, `FR-CTX`, `FR-GOV`, `FR-SEC`, `FR-API`, `FR-MGMT`, `FR-OBS`, `FR-UX`, `FR-HIST`), each with a priority, a component and a use case. |
| [`requirements/non-functional-requirements.md`](requirements/non-functional-requirements.md) | 80 requirements in eight groups covering performance, reliability, security, scalability, compatibility, operability, maintainability and usability — including the derivation chain from the site-size assumption to the concrete implementation constants. |

## Architecture — how it fits together

| Document | Contents |
| --- | --- |
| [`architecture/reference-architecture.md`](architecture/reference-architecture.md) | Ten principles, system context, component architecture, and all 30 components with purpose, necessity, core-vs-integrate decision and dependencies. **Start here.** |
| [`architecture/capability-model.md`](architecture/capability-model.md) | The thirteen capability areas, each capability marked CORE, CORE-THIN, INTEGRATE, DEFER or REJECT — including the twelve rejections that define the boundary. |
| [`architecture/domain-model.md`](architecture/domain-model.md) | Vocabulary, the entity model, every entity's fields, the MVP rig modelled with no rig-specific code, storage strategy, and the i3X projection. |
| [`architecture/namespace-and-contracts.md`](architecture/namespace-and-contracts.md) | **The central mechanism.** Topic structure, retention semantics, the message envelope, quality and staleness, contract versioning and compatibility rules, validation and quarantine, subscriber tracking, lineage, the completeness record, and namespace profiles. |
| [`architecture/security-and-governance.md`](architecture/security-and-governance.md) | IEC 62443 zones and conduits, gateway placement, identity, namespace-scoped RBAC and broker ACL generation, transport security, change control, the audit log, agent-specific controls, threats and compliance posture. |
| [`architecture/observability-and-operations.md`](architecture/observability-and-operations.md) | Service observability, **data observability**, six SLOs, alerting, deployment and upgrade, backup, capacity limits, runbooks, and the reliability drills that are release gates. |
| [`architecture/api-and-extensibility.md`](architecture/api-and-extensibility.md) | The four interfaces: MQTT, i3X 1.0 (with the full endpoint mapping), MCP, and our control API. Plus webhooks, CLI and config-as-code, extension points, versioning, and what we do not build. |
| [`architecture/deployment-architecture.md`](architecture/deployment-architecture.md) | Two deployment units, single-site and Kubernetes topologies, multi-site federation, environments, sizing, and the operational constraints the design must respect. |
| [`architecture/integration-and-system-boundaries.md`](architecture/integration-and-system-boundaries.md) | All eighteen boundaries (`B1`…`B18`) with direction, mechanism, contract owner, and the failure behaviour of each. |

## Design

| Document | Contents |
| --- | --- |
| [`design/ux-principles.md`](design/ux-principles.md) | Ten UI principles, thirteen explicit rejections, the layout and type system, nine primary surfaces, the workflows that must be fast, and the boundary with Grafana. |

## Decisions

| Document | Contents |
| --- | --- |
| [`decisions/README.md`](decisions/README.md) | Index of twelve ADRs, all accepted. Each states the decision, its context, the consequences accepted, and the alternatives rejected with reasons. Four reverse a decision in the original design and say so in their status line, so the reversal stays visible. |

## Roadmap and plans

| Document | Contents |
| --- | --- |
| [`roadmap.md`](roadmap.md) | Four phases with content, requirements, testable exit criteria and what the product is at the end of each; the sequencing rationale; and when each implementation plan gets written. |
| [`mvp/mvp-design.md`](mvp/mvp-design.md) | The original MVP design — still the authority on the demo, the rig and the partner constraints. Amended where it contradicted the blueprint, with every amendment marked. |
| [`mvp/plan-1-foundations.md`](mvp/plan-1-foundations.md) | Task-by-task TDD implementation plan for the gateway-to-historian pipeline. Amended for the new conventions; the language decision is flagged and deliberately not yet applied. |

---

## Conventions used across these documents

| Convention | Meaning |
| --- | --- |
| `F-n` | A research finding in `research/uns-domain-and-ecosystem.md`. Cited wherever a claim rests on evidence rather than on our own reasoning. |
| `I-n` | A specification defect found in the audit, in `research/gap-analysis.md` §4. |
| `FR-…` / `NFR-…` | A functional or non-functional requirement. |
| `UC-n` | A use case in `product/users-and-use-cases.md` §2. |
| `OQ-n` | An open question for the owner, in `product/scope-and-boundaries.md` §6. |
| `C1`–`C6`, `D1`–`D9`, `P1`–`P10`, `I1`–`I5` | Components in `architecture/reference-architecture.md` §4. |
| `B1`–`B18` | System boundaries in `architecture/integration-and-system-boundaries.md`. |
| ADR-nnnn | An architectural decision record in `decisions/`. |
| **Status: Accepted** | Signed off; the design proceeds on this basis. A document still marked **Proposed** has not been. |
| *(proposed)* on a number | A target derived from an unconfirmed assumption — see OQ-5. |

**Where our own reasoning is distinguished from established practice:** findings in the research
document carry a source-quality column (`standard`, `primary`, `analyst`, `vendor`). Anything not
traceable to an `F-n` is our own recommendation, and the ADRs state which is which in their
alternatives sections.
