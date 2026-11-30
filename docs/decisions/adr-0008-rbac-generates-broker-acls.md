# ADR-0008: Namespace-scoped RBAC is the single source of truth; broker ACLs are generated

**Status:** Accepted 2026-11-30
**Date:** 2026-11-30

## Context

The original design specified transport security well — mutual TLS, per-service topic ACLs, network
placement — but had no identity model beyond "browser users get short-lived tokens", no roles, no
permissions, no namespace-scoped authorisation and no audit trail (gap I-3.6). Its broker ACLs were
hand-written in `deploy/mosquitto/acl` while authorisation intent would inevitably also live in the
platform's own model: two sources of truth for one policy, which will drift (gap I-6).

Federation research reinforces this: bridging site brokers is the easy part, and authentication,
authorisation and topology across many partly-trusted sites is where the design work concentrates,
including per-site isolation of who may see and publish what (F-32).

## Decision

**Authorisation is the pair (role, namespace scope), and grants are the single source of truth from
which broker ACLs are generated.**

- Scope is a namespace subtree expressed as a location-path prefix.
- Deny by default; a principal's grants union; **no deny rules**, because negative rules in an ACL
  system are a reliable source of incidents and they do not compile cleanly.
- Identity is delegated for people (OIDC), certificate-based for services and gateways, and
  token-based for applications and agents.
- The ACL generator compiles grants into the target broker's format, with structural invariants:
  a gateway writes only its own `raw/v1/<id>` prefix and its own system topics; **no consumer holds
  write access to any plane**.
- Generated ACLs are diffed against the running broker configuration on a schedule, so manual drift
  is detected rather than discovered.
- Regeneration is an audited control-plane operation.

Full specification in `../architecture/security-and-governance.md` §4.

## Consequences

- **Accepted:** a generator per supported broker (Mosquitto, EMQX, HiveMQ). Each is small; the ACL
  formats are simple.
- **Accepted:** no deny rules means an over-broad grant cannot be narrowed by exception. The
  mitigation is grant review plus audit, and the simplicity is worth more than the expressiveness.
- **Accepted:** direct SQL access to the history schema bypasses this model entirely. Kept
  deliberately as a documented escape hatch and lock-in answer, and stated as a limitation in
  `../architecture/integration-and-system-boundaries.md` §3.
- **Gained:** one policy to reason about, one place to audit, no drift between UI intent and broker
  enforcement.
- **Gained:** federation-shaped from the start. A site becomes a scope prefix, and a tenant becomes
  a top-level scope, with no change to the model (`../architecture/security-and-governance.md` §4.5).
- **Gained:** "add a consumer with read access to one line" becomes a grant, which is what makes
  UC-3 safe rather than merely fast.

## Alternatives

| Alternative | Rejected because |
| --- | --- |
| Hand-written broker ACLs, as originally designed | Two sources of truth for one policy; guaranteed drift (gap I-6). |
| Broker ACLs as the only authorisation model | Cannot express control-plane permissions (who may publish a contract), and the formats differ per broker so the policy would not be portable. |
| Per-topic ACLs instead of subtree scopes | Unmanageable at 100,000 topics, and it would require regeneration on every new topic. |
| Deny rules alongside allows | Precedence reasoning gets hard quickly and compiles poorly to broker ACLs. Narrower grants express the same intent. |
| A built-in user directory as the primary mechanism | Enterprises will not accept a second directory. A local break-glass admin exists for setup and recovery only, and its use is alerted. |
