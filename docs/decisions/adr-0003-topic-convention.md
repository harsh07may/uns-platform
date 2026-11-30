# ADR-0003: Three reserved planes, a convention version prefix and variable-depth location paths

**Status:** Accepted 2026-11-30 — signed off by the owner; reverses the topic convention in `../mvp/mvp-design.md` §Topics and payloads
**Date:** 2026-11-30

## Context

The original convention was `raw/<gateway>/<source>/<node>` for raw data,
`<enterprise>/<site>/<area>/<line>/<cell>/state|events|kpi/<name>` for the namespace, plus
`config/…` and `_meta/…`. Four problems (gaps I-3, I-4, I-5, I-9):

1. **Fixed five-level depth** contradicts ISA-95, whose hierarchy has variable depth — a Work Center
   may be a process cell, production unit, production line or storage zone (F-9) — and cannot
   express a plant using KKS or another standard.
2. **No convention version**, so the convention itself cannot be evolved without breaking every
   consumer.
3. **A customer-defined root** (`<enterprise>`) means broker ACLs cannot be written by prefix
   without knowing the customer's enterprise name, and no generic subscription addresses "the
   namespace".
4. **Four roots, one customer-defined**, forcing the historian to classify topics by elimination.

UMH's published convention solves 1–3 with a version prefix (`umh.v1`), a variable-depth
location path whose level meanings the user defines, and a version-pinned contract segment
(research §4) — useful corroboration from an independent implementation.

## Decision

Three reserved, version-prefixed planes:

```
raw/v1/<gateway-id>/<source-id>/<encoded-node-id>
uns/v1/<location-path>/<class>/<contract>/<signal-path>
sys/v1/{config/<gw>/{desired,reported} | health/<svc> | metrics/<svc>}
```

- `<location-path>` is 1–8 segments, validated against a per-site **namespace profile**; ISA-95 is
  the default profile, not a constraint.
- `<class>` is `state`, `event` or `kpi`, determining retention.
- `<contract>` is `<asset_type>_v<major>` (ADR-0004).
- Plane names are reserved; a profile may not define a colliding level.

## Consequences

- **Accepted:** one extra segment per topic for the version prefix. Trivially worth it.
- **Accepted:** `config/` and `_meta/` are renamed into `sys/v1/`, which changes topics in the
  existing Plan 1. The cost is zero today: no code exists, every checkbox in that plan is unchecked.
- **Gained:** broker ACLs expressible by prefix for all three planes (ADR-0008).
- **Gained:** deterministic plane classification instead of classification by elimination.
- **Gained:** variable depth, so a process plant, a discrete plant and a KKS site all fit.
- **Gained:** the convention can be versioned — a breaking change publishes to `uns/v2` with both
  planes live during migration.
- **Preserved:** the raw plane stays separate and gateway-addressed, which is what allows a
  corrected model to be re-run over history and gives lineage a stable anchor. Node-ID
  percent-encoding and its tests carry over unchanged.

## Alternatives

| Alternative | Rejected because |
| --- | --- |
| Keep the fixed five-level path | Contradicts ISA-95's actual structure (F-9) and fails at the second customer. |
| No convention version prefix | The convention becomes unchangeable, which for a long-lived industrial product is a worse trap than one extra segment. |
| Unbounded location depth | Makes ACLs, wildcard subscriptions and UI navigation unpredictable. Eight levels exceeds ISA-95's five with room for sub-equipment. |
| Single `uns/` root with the raw plane nested under locations (UMH's `_raw` approach) | Our raw plane is gateway-addressed because the gateway is what observed it; nesting it under a plant hierarchy would require modelling before data is visible, which breaks the frictionless exploration requirement (NFR-UX-1). |
| Sparkplug B topic structure | ADR-0006. |
