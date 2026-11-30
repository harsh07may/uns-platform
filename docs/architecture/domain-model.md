# Core Domain Concepts and Data Model

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30
**Replaces:** the single-sentence asset model in `docs/mvp/mvp-design.md` §Components 3 (gap I-3.3)

---

## 1. Vocabulary

Terms used with exactly this meaning everywhere in this repository. Where a term is also used by
ISA-95, i3X or a competitor with a different sense, that is noted.

| Term | Meaning |
| --- | --- |
| **Signal** | A raw observation from a source: a value, a quality, a source timestamp and a sequence number, addressed by gateway, source and node. Lives only on the `raw/v1` plane. Has no business meaning. |
| **Asset Type** | The definition of a kind of thing: a Conveyor, a Filler, a Line. Carries attributes, events, KPIs and relationship declarations. May extend one parent type. *i3X calls this an Object Type; HighByte calls it a Model.* |
| **Asset** | A specific physical or logical thing: `conveyor_1` on `line_1`. An instance of exactly one Asset Type, bound to one location path. *i3X calls this an Object; HighByte calls it an Instance.* |
| **Attribute** | A named, typed, unit-bearing property of an Asset Type: `speed`, `running`, `temperature`. |
| **Event Definition** | A named, typed occurrence an Asset Type can emit: `part_rejected`, `cycle_completed`. Has a payload schema and a trigger rule. |
| **KPI Definition** | A named derived measure with a formula, a window and a unit: `oee`, `reject_rate`. Where a standard definition exists, it cites it (ISO 22400). |
| **Relationship** | A typed, directed edge between Assets. Three kinds: hierarchy, composition, association. |
| **Binding** | The mapping from one or more Signals to one Attribute, through a transform chain. The only place raw addresses appear in the control plane. |
| **Contract** | A published, semantically versioned, machine-readable schema derived from one Asset Type version. The governing interface for a set of namespace topics. **The central concept of the product.** |
| **Namespace Profile** | A site's definition of what its location-path levels mean and how deep they go. ISA-95 is the default profile. |
| **Location Path** | The ordered sequence of location levels identifying where an Asset sits: `acme/lab/assembly/line1`. |
| **Revision** | An immutable, authored, diffable version of any control-plane artefact. |
| **Quarantine Record** | A rejected publication retained with its payload, the contract it violated and the reason. |

Two distinctions that are load-bearing and easy to lose:

- **Asset Type vs Contract.** An Asset Type is an editable draft in the model registry. A Contract
  is an immutable published version of it, with a compatibility classification and a subscriber
  list. Editing a type does not change the namespace; publishing a contract does. Most competitor
  products have only the first concept, which is why their models are configuration rather than
  interfaces (see `../product/competitive-landscape.md` §2).
- **Location Path vs Relationship.** The location path is the *address* — one place, one string,
  used for topic construction. Relationships are the *graph* — many edges, used for navigation and
  reasoning. Conflating them is what forces products into fixed-depth trees (gap I-3).

---

## 2. Entity model

```
                                 ┌──────────────────┐
                                 │ NamespaceProfile │  per site: level names, depth bounds
                                 └────────┬─────────┘
                                          │ governs
┌──────────────┐  extends (0..1)  ┌────────▼─────────┐  publishes   ┌──────────────────┐
│  AssetType   │◀─────────────────│    AssetType     │─────────────▶│    Contract      │
│              │                  │  id, name, ver   │   (n)        │ model@semver     │
└──────────────┘                  └────────┬─────────┘              │ compat class     │
                                           │                        │ status, schema   │
         ┌─────────────────┬───────────────┼────────────────┐       └────────┬─────────┘
         ▼                 ▼               ▼                ▼                │ governs
  ┌────────────┐   ┌──────────────┐  ┌────────────┐  ┌──────────────────┐    │
  │ Attribute  │   │ EventDefn    │  │ KpiDefn    │  │ RelationshipDefn │    │
  │ name,type, │   │ name,payload │  │ name,       │  │ name, kind,      │    │
  │ unit,range │   │ trigger rule │  │ formula,    │  │ target type,     │    │
  │ required   │   │              │  │ window,unit │  │ cardinality      │    │
  └─────┬──────┘   └──────────────┘  └────────────┘  └──────────────────┘    │
        │ instantiated by                                                     │
        │                     ┌──────────────────┐                            │
        │                     │      Asset       │  instance of AssetType     │
        │                     │ id, location path│◀───────────────────────────┘
        │                     │ parent, metadata │   validated against
        │                     └───┬──────────┬───┘
        │                         │          │ Relationship (hierarchy |
        ▼                         │          │   composition | association)
  ┌──────────────┐                │          └──────────▶ Asset
  │   Binding    │◀───────────────┘ has (n)
  │ attribute,   │
  │ transform[], │──────────▶ Signal  (raw/v1/<gw>/<source>/<node>)
  │ signal ref[] │              resolved via Source ──▶ Gateway
  └──────────────┘

  Every box above is versioned by Revision (author, time, diff, review state).
  Every edge Binding→Signal and Contract→topic is recorded in the Lineage graph.
```

---

## 3. Entity definitions

### 3.1 AssetType

| Field | Type | Notes |
| --- | --- | --- |
| `id` | slug | Stable, lowercase, `[a-z0-9_]`. Used in topics and contract names. |
| `name` | string | Human label. |
| `description` | string | Shown in the explorer and exported into the contract. |
| `version` | integer | Draft version counter. Distinct from the contract's semantic version. |
| `extends` | AssetType ref? | Single inheritance. Inherited attributes, events and KPIs may be constrained but not removed. |
| `abstract` | boolean | An abstract type cannot be instantiated; used for shared bases such as `equipment`. |
| `isa95_level` | enum? | `enterprise \| site \| area \| work_center \| work_unit` — optional alignment hint, not a constraint (F-9). |
| `attributes` | Attribute[] | See 3.2. |
| `events` | EventDefinition[] | See 3.3. |
| `kpis` | KpiDefinition[] | See 3.4. |
| `relationships` | RelationshipDefinition[] | See 3.5. |

**Single inheritance, not multiple.** Multiple inheritance in an asset type system produces
diamond conflicts over attribute units and ranges that have no good automatic resolution, and the
real-world need (a thing that is both a motor and a network device) is better served by composition.
Decision recorded in ADR-0002.

### 3.2 Attribute

| Field | Type | Notes |
| --- | --- | --- |
| `name` | slug | Unique within the type including inherited. |
| `data_type` | enum | `boolean \| int \| float \| string \| timestamp \| enum`. Deliberately narrower than OPC UA's variant set: arrays and structures are modelled as composed assets, not as attribute values. |
| `unit` | string? | Required for numeric attributes. UCUM code (`m/s`, `kg`, `Cel`, `%`). Chosen over free text because unit conversion and comparison must be mechanical. |
| `enum_values` | string[]? | Required when `data_type = enum`. |
| `range_min`, `range_max` | number? | Engineering range. Used for validation and to tell a consumer what "normal" means — one of the three things a UNS does not solve on its own (F-38). |
| `required` | boolean | A required attribute absent from a publication is a contract violation. |
| `class` | enum | `state \| setpoint \| diagnostic`. Determines topic class and retention. |
| `description` | string | Travels into the contract; this is how a consumer learns what a field means without asking. |

### 3.3 EventDefinition

| Field | Type | Notes |
| --- | --- | --- |
| `name` | slug | |
| `payload` | Attribute[] | The event's own fields, same rules as 3.2. |
| `trigger` | Trigger | `rising_edge \| falling_edge \| threshold \| counter_delta \| expression`, bound per instance. |
| `dedup_window` | duration? | Suppresses chatter from a bouncing signal at the definition level rather than per mapping. |

Trigger kinds are deliberately the four already identified in the existing MVP design plus a bounded
expression. `counter_delta` exists because a PLC that *does* keep counters is the more reliable
source, and asking the customer to add one is the better fix (MVP design, carried forward).

### 3.4 KpiDefinition

| Field | Type | Notes |
| --- | --- | --- |
| `name` | slug | |
| `formula` | expression | Over attributes, events and other KPIs of the same asset or its composed children. |
| `window` | Window | `rolling(duration) \| shift \| calendar(hour\|day) \| continuous`. |
| `unit` | string | UCUM, or `ratio` / `%`. |
| `standard_ref` | string? | e.g. `ISO 22400-2:2014 §availability`. Present on every KPI with a standard definition, so a number is reconcilable with anyone else's (F-15). |
| `parameters` | Parameter[] | Per-instance values such as ideal cycle time or planned run time. Parameters, not constants, because they differ per machine. |

**The MVP KPI set**, each carrying its `standard_ref`: `availability`, `performance`
(ISO 22400 calls it effectiveness), `quality`, `oee`, `reject_rate`, `cycle_time`, `good_count`,
`reject_count`. ISO 22400-2's formulas should be verified against the standard text before coding
(F-15 caveat), and the annex's loss-time-model alternative noted as a future option.

### 3.5 RelationshipDefinition and Relationship

Three kinds, chosen to map exactly onto what i3X 1.0 distinguishes (F-19) so that no translation
layer is needed:

| Kind | Meaning | i3X representation |
| --- | --- | --- |
| `hierarchy` | Location containment. Exactly one parent. Defines the location path. | `parentId` |
| `composition` | Part-of. A line is composed of machines; a machine of a motor and a sensor. A component's lifecycle is bound to its parent. | `isComposition: true` |
| `association` | Any other typed, directed edge: `feeds`, `serves`, `measures`, `assigned_to`. Many-to-many. | optional graph relationship |

Associations are stored from Phase 1 because edges are cheap and the many-to-many cases are real
(a compressor serves three lines; a work order spans four machines). The *query engine* over them
is deliberately not built — see `capability-model.md` §4 and F-24.

### 3.6 Asset

| Field | Type | Notes |
| --- | --- | --- |
| `id` | slug | Unique within the site. |
| `type` | AssetType ref | Exactly one. |
| `location_path` | string[] | Validated against the site's NamespaceProfile. |
| `parent` | Asset ref? | The hierarchy edge. |
| `metadata` | map | Free key/value for serial numbers, manufacturer, commissioning date. Not contracted — deliberately, so that adding a note is not a schema change. |
| `kpi_parameters` | map | Per-instance values for the type's KPI parameters. |
| `status` | enum | `active \| commissioning \| retired`. A retired asset keeps its history and its lineage but publishes nothing. |

### 3.7 Binding

| Field | Type | Notes |
| --- | --- | --- |
| `asset` | Asset ref | |
| `attribute` | Attribute ref | |
| `sources` | SignalRef[] | One or more raw addresses: gateway, source, node. More than one for computed attributes. |
| `transforms` | Transform[] | Ordered chain, applied in sequence. |
| `quality_policy` | enum | How source quality maps to published quality; how a multi-source attribute combines qualities (`worst` by default). |

Transform kinds: `scale(factor, offset)`, `convert_unit(from, to)`, `map_enum(table)`,
`decode_bit(index)`, `clamp(min, max)`, `deadband(absolute|percent)`, `expression(expr)`.
Declarative and ordered so the chain is diffable and reviewable; the expression form is the bounded
escape hatch (`capability-model.md` §5).

### 3.8 Contract

| Field | Type | Notes |
| --- | --- | --- |
| `id` | string | `<asset_type_id>@<semver>`, e.g. `conveyor@1.2.0`. |
| `model_version` | semver | See `namespace-and-contracts.md` §4 for the compatibility rules. |
| `schema` | JSON Schema | Generated from the AssetType; the artefact a consumer validates against and generates types from. |
| `status` | enum | `draft \| published \| deprecated \| retired`. |
| `compatibility` | enum | `patch \| minor \| major` relative to the previous version, computed not asserted. |
| `published_at`, `published_by` | — | |
| `deprecated_at`, `retire_after` | — | Drives the migration window. |
| `subscribers` | Subscriber[] | Observed consumers of this version. The prerequisite for a meaningful migration window (F-37). |

### 3.9 NamespaceProfile

| Field | Type | Notes |
| --- | --- | --- |
| `id` | slug | e.g. `isa95`, `kks`, `acme_custom`. |
| `levels` | Level[] | Ordered: `name`, `required`, `description`. ISA-95 default: enterprise, site, area, line, cell — the first two required, the rest optional. |
| `min_depth`, `max_depth` | integer | Bounds, 1 to 8. |
| `segment_pattern` | regex | Default `^[a-z0-9][a-z0-9_-]*$`. |

A profile is what makes the location path variable-depth but not arbitrary. It is the direct
remedy for gap I-3, and it lets a plant use KKS or a bespoke scheme while still being validated.

---

## 4. Worked example: the MVP rig

Modelled with the concepts above, to show they are sufficient for the MVP and not rig-specific.

```
AssetType equipment            (abstract)
  attributes: running:boolean[state], fault:boolean[diagnostic]
  kpis:       availability [ISO 22400-2]

AssetType conveyor extends equipment
  attributes: speed:float[state] unit=m/s range=0..1.5
  events:     (none)

AssetType magazine extends equipment
  attributes: level:int[state] unit=1 range=0..20
  events:     empty { } trigger=threshold

AssetType sorter extends equipment
  attributes: chute_select:enum[state] enum_values=[aluminium,black,white]
  events:     part_sorted { material:enum, chute:enum } trigger=rising_edge

AssetType reject_station extends equipment
  events:     part_rejected { reason:enum } trigger=rising_edge

AssetType utility
  attributes: pressure:float[state] unit=bar range=4.0..7.0

AssetType line extends equipment
  kpis:       performance, quality, oee, reject_rate, cycle_time  [all ISO 22400-2]
              good_count, reject_count
  parameters: ideal_cycle_time_s, planned_run_time_s
  relationships: composed_of -> equipment (0..n)

Assets (profile = isa95, location = acme/lab/assembly/line1)
  line1        : line
  conveyor1    : conveyor        parent=line1  composition
  magazine1..2 : magazine        parent=line1  composition
  sorter1      : sorter          parent=line1  composition
  reject1      : reject_station  parent=line1  composition
  air1         : utility         parent=lab           association: serves -> line1

Bindings (illustrative)
  conveyor1.running  ← raw/v1/gw1/plc1/ns%3D3%3Bs%3DConveyor.Run      transforms: []
  magazine1.level    ← raw/v1/gw1/plc1/ns%3D3%3Bs%3DMag1.Count        transforms: []
  air1.pressure      ← raw/v1/gw1/plc1/ns%3D3%3Bs%3DAI.Pressure       transforms:
                          [scale(0.00122, 0), convert_unit(V, bar)]
  sorter1.part_sorted ← raw/v1/gw1/plc1/ns%3D3%3Bs%3DSort.Pulse       trigger: rising_edge
                          payload.material ← sorter1.chute_select
```

Nothing above names the rig. Swapping in a different plant means new Assets, Bindings and possibly
new Asset Types — configuration, not code. That is the test the recorded anti-goal demands, and
the previous one-sentence model could not pass it.

---

## 5. Storage

Relational, in Postgres, alongside the control plane. The entity model is highly relational
(inheritance, typed edges, versioned revisions, subscriber indexes) and the query patterns are
joins and recursive descents, not graph traversals of unknown depth.

| Concern | Approach |
| --- | --- |
| Type inheritance | Adjacency with a materialised resolved-attribute view per type version, so publish-time validation is a single read. |
| Relationships | One `relationship` table with `kind`, `from_asset`, `to_asset`, `name`. Recursive CTEs for descent; depth-bounded, matching i3X's `maxDepth` and HTTP 206 semantics (F-19). |
| Revisions | One `revision` table with artefact kind, id, payload JSONB, author, timestamp, parent revision. Diffs computed from payloads, not stored. |
| Contracts | `contract` table with the generated JSON Schema stored as JSONB; immutable once published. |
| Lineage | `lineage_edge` table, `(from_kind, from_id, to_kind, to_id, via_revision)`, queryable in both directions. |
| Time series | Not here. TimescaleDB, schema in `../mvp/plan-1-foundations.md` Task 2. |

**Why not a graph database:** the relationship count is bounded by equipment count, which is
thousands, not millions; the queries are shallow and depth-bounded; and adding a second datastore
to the control plane would violate principle 10 without a requirement to justify it. Revisit if
and when a use case needs unbounded-depth traversal (ADR-0002 §Consequences).

---

## 6. Mapping to i3X

The domain model was designed so that the i3X projection is mechanical rather than a translation
layer. Full endpoint mapping in `api-and-extensibility.md` §3.

| Ours | i3X |
| --- | --- |
| AssetType | Object Type (`GET /objecttypes`), schema from the Contract |
| Asset | Object (`GET /objects`, `POST /objects/list`) |
| Attribute value | value in `POST /objects/value`, with `quality` and `timestamp` |
| hierarchy relationship | `parentId` |
| composition relationship | `isComposition: true` |
| association relationship | optional graph relationship (`POST /objects/related`) |
| NamespaceProfile root | an entry in `GET /namespaces` |
| Contract semantic version | advertised per object type; our registry is the authority |
| KPI | an attribute of the owning Object whose Contract records `standard_ref` |

One deliberate difference: i3X's object types are described as based on OPC UA information models
(F-19). Ours are our own, with an optional OPC UA companion-specification import path deferred to
Phase 3 (`capability-model.md` §4). The i3X projection does not require us to be OPC-UA-native,
only to expose types with schemas — but importing companion models is the cheapest route to good
default types and should be taken when it arrives.
