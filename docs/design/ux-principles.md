# Product and UI/UX Principles

**Status:** Accepted 2026-11-30
**Last updated:** 2026-11-30
**Replaces:** the five-bullet screen list in `docs/mvp/mvp-design.md` §Components 5 (gap I-3.10)

For a product whose differentiation is that engineers can govern a namespace, the governance surface
*is* the product. This document defines how it should feel, how it is structured, and what it must
never become.

---

## 1. What this product is, as an interface

It is an **engineering tool**, in the same family as a terminal, an IDE, a database client or a
protocol analyser. Its users spend hours in it, repeat the same operations many times, and need to
see a great deal of information at once while retaining the ability to find one specific thing.

It is not a dashboard, and it is not a SaaS admin panel. The distinction is not aesthetic. A
dashboard is read occasionally by someone forming an impression; this is operated continuously by
someone doing work. That difference dictates density, keyboard support, state persistence and the
total absence of decoration.

**The reference points to hold in mind:** a well-built database client, a protocol analyser, a
version-control diff view, a good log explorer. **Not:** a marketing site, an analytics dashboard, a
consumer app onboarding flow.

---

## 2. Principles

### 2.1 Information density is a feature
Industrial users are accustomed to and want dense displays. A screen showing 60 rows of real
information beats one showing 12 in generously spaced cards. Tables are the primary layout. Padding
is minimal and consistent. White space separates *groups*, never individual data points.

**Consequence:** default row height is compact. A "comfortable" density toggle may exist; compact is
the default, because the people who need the other setting will find it.

### 2.2 Clear visual hierarchy, achieved with type and weight
Hierarchy comes from typographic scale, weight and alignment — not from colour, borders, shadows or
nesting. Three type sizes and two weights are enough for any screen here. If a screen needs a fourth
size to be legible, its information architecture is wrong.

### 2.3 Colour carries meaning, never decoration
A strict, small palette with reserved semantics:

| Colour | Reserved for | Never for |
| --- | --- | --- |
| Neutral greys | All structure, text, borders, backgrounds | — |
| One accent | Interactive affordances, selection, focus | Emphasis on static content |
| Green | `good` quality, healthy, connected | "Success" decoration |
| Amber | `uncertain`, stale, degraded, warning | Anything merely noteworthy |
| Red | `bad` quality, error, disconnected, data loss | Delete buttons, branding |
| Blue-grey | Informational, deprecated, inactive | — |

Because the quality and staleness vocabulary in `../architecture/namespace-and-contracts.md` §3.1
is semantic, its colours must be reserved. If green also means "this card is nice", then green no
longer means "this value is trustworthy", and the most important signal in the product is gone.

Accessibility is not optional: 4.5:1 contrast for text, and **colour is never the only carrier of
meaning** — quality appears as a glyph and a label as well as a colour, because a third of plant
engineers in a male-dominated field have some colour vision deficiency often enough to matter, and
because an industrial PC's monitor may be a decade old in poor lighting.

### 2.4 Identifiers are monospace and copyable
Topics, node IDs, contract versions, asset IDs, sequence numbers and timestamps appear in a
monospace face, aligned, and are always selectable and copyable in full. These are the strings
engineers paste into terminals, tickets and emails. Truncation must be visually explicit and the
full value must remain copyable.

### 2.5 Every value shows its provenance and its age
A number without its unit, age and quality is a half-truth. Wherever a value appears it carries
unit, timestamp or relative age, quality, and staleness. This is a hard rule, not a design
preference (NFR-UX-4), and it is what distinguishes this product's data display from a dashboard's.

### 2.6 Keyboard first
Navigate the namespace tree, move between panes, open the command palette, filter, and confirm
destructive actions without the mouse. Shortcuts are discoverable and displayed. A user who works
in this product for three hours a day will learn them, and the mouse-only alternative insults their
time.

### 2.7 Predictable, conventional interaction
No novel interaction patterns. A tree behaves like a tree; a table sorts by clicking its header;
filters persist; the back button works; a URL addresses a specific view and can be shared. Novelty
here costs the user time to learn and gains nothing.

### 2.8 Show the consequence before the action
Before publishing a contract: the classification, the affected topics, the affected subscribers.
Before deploying a config: the diff and the validation result. Before retiring a contract: who is
still subscribed. Before saving a binding: the transformed value against live data.

This is the interface expression of the product's governance claim. If a destructive or far-reaching
action can be taken without seeing its consequence, the product has failed at the thing it says it
is for.

### 2.9 Degraded states are designed, not accidental
Loading, empty, partial, stale, error and no-permission states are specified for every surface.
A namespace explorer whose broker connection dropped must say so in place, not show a frozen tree
that looks live. Partial data is labelled partial. This matters more here than in most products
because the user's whole purpose is judging whether data is trustworthy.

### 2.10 The interface never lies about data
If a value is stale, say so, even if it makes the screen look worse. If an interval is incomplete,
show the gap rather than interpolating across it. If a KPI's inputs were incomplete, flag the KPI.
A chart that smooths over a gap is the single most damaging thing this product could render.

---

## 3. Explicitly rejected

Drawn from the brief, and each with the reason it is wrong *here* rather than wrong in general:

| Rejected | Why |
| --- | --- |
| Gradients, glassmorphism, blur effects | Reduce text contrast, slow rendering on weak industrial hardware, carry no information |
| Large rounded cards as a layout primitive | Waste vertical space; a table shows five times the data in the same area |
| Decorative icons beside every label | Add scanning cost without adding meaning. Icons only where they carry semantics (quality, connection state, relationship kind) |
| Dashboard widgets that show a number with no context | A number without its unit, age and provenance is actively misleading (§2.5) |
| Animated transitions between views | Latency the user pays for repeatedly. Instant state change is the correct behaviour for a tool |
| Hero sections, marketing copy, illustrations in the product | This is a tool, not a landing page |
| Sparklines as decoration | A chart must be readable and labelled or it should not exist |
| Progress rings, gauges, speedometers for scalar values | Lower data-ink ratio than a labelled number with a trend |
| Modal dialogs for routine work | Breaks flow and loses context. Modals only for genuinely destructive confirmation |
| Infinite scroll in operational lists | Unpredictable position, impossible to cite. Paginate or virtualise with a visible position |
| Toast notifications as the only record of an outcome | Transient messages for consequential actions are unacceptable. Outcomes have persistent places |
| Colour-only status indication | Accessibility, and old monitors in bad light (§2.3) |
| Light/dark as the main theming effort | Support both properly and move on. It is not a differentiator |

---

## 4. Layout system

### 4.1 The dominant pattern: tree, list, inspector

```
┌─────────┬──────────────────────────────────────┬────────────────────────────┐
│ NAV     │ PRIMARY (tree or table)              │ INSPECTOR                  │
│         │                                      │                            │
│ Namespc │ ▾ acme                               │ conveyor1.speed            │
│ Models  │   ▾ lab                              │ ───────────────────────    │
│ Contrcts│     ▾ assembly                       │ value    0.82 m/s          │
│ Mapping │       ▾ line1                        │ quality  ● good            │
│ Gateways│         ▸ conveyor1       ● 0.82 m/s │ age      1.2 s             │
│ Health  │         ▸ magazine1       ● 14       │ stale    no                │
│ Audit   │         ▸ sorter1         ◐ stale    │                            │
│ Lineage │         ▸ reject1         ● ok       │ contract conveyor@1.2.0    │
│         │       ▸ line2                        │ unit     m/s  range 0–1.5  │
│         │                                      │ topic    uns/v1/acme/lab/… │
│         │                                      │ source   raw/v1/gw1/plc1/… │
│         │                                      │ [ lineage ] [ history ]    │
└─────────┴──────────────────────────────────────┴────────────────────────────┘
  fixed          resizable, scrollable               resizable, pinnable
```

Selection in the primary pane drives the inspector. The inspector never navigates away from the
primary context — it is where detail appears, so the user keeps their place. The widths persist per
user.

### 4.2 Spacing and type scale

| Token | Value | Use |
| --- | --- | --- |
| space-1 | 4 px | Inside a control |
| space-2 | 8 px | Between related controls; table cell padding |
| space-3 | 16 px | Between groups |
| space-4 | 24 px | Between sections |
| space-5 | 40 px | Page margin |

| Token | Size / weight | Use |
| --- | --- | --- |
| text-xs | 11 px regular | Metadata, units, timestamps |
| text-sm | 13 px regular | Body, table cells — **the default** |
| text-sm-strong | 13 px medium | Table headers, labels |
| text-base | 15 px medium | Section headings |
| text-lg | 19 px medium | Page title |
| mono-sm | 12 px monospace | Identifiers, topics, code |

Five spacing steps and six type tokens. Any new token requires justification — an uncontrolled
scale is how an interface loses its hierarchy.

### 4.3 Data display rules

| Element | Rule |
| --- | --- |
| Numbers | Right-aligned, fixed decimal places per attribute, tabular figures so columns align |
| Units | Adjacent to the value, de-emphasised, never inside the number |
| Timestamps | Relative for recency ("4 s ago"), absolute on hover and in exports; ISO 8601 UTC in copy and export |
| Quality | Glyph + colour + label. Never colour alone |
| Topics | Monospace, middle-truncated with the significant tail visible, full value copyable |
| Booleans | Explicit text or a state glyph, never a bare checkbox that might be an input |
| Null and no-data | Distinct from zero and from empty string. `good_no_data` renders as "no data", not as a blank |
| Gaps in history | Rendered as a visible break. **Never interpolated across** (§2.10) |

---

## 5. Primary surfaces

### 5.1 Namespace explorer — the home screen
The most-used surface. Hierarchical tree of the location path, expandable to topics, with live
values inline. Filter by path, contract, quality, staleness or age. Selecting a topic opens the
inspector with value, quality, age, contract, unit, range, raw source and links to lineage and
history.

**Workflow it serves:** "what exists, what does it mean, what is it doing right now, and can I trust
it?" — the daily question of both primary personas.

**Design notes:** virtualised for 100,000 topics (NFR-PERF-9); the tree's expansion state and filter
persist and are URL-addressable so a view can be shared in a ticket; raw plane shown in a separate,
visually distinct mode so nobody confuses an unmodelled tag with a contracted attribute.

### 5.2 Model editor
Asset types with their attributes, events, KPIs and relationships. Inherited elements shown but
visually distinguished from local ones. Validation as the author types, inline, not on save.

**Design notes:** a form, but a dense one — attributes as an editable table, not a stack of cards.
A live preview of the resulting topic paths, so the author sees the namespace consequence of a name
while choosing it.

### 5.3 Mapping editor — the adoption-critical surface
Three panes: the browsed OPC UA address space on the left, the asset's attributes in the middle, the
transform chain and live preview on the right. Drag or keyboard-bind a tag to an attribute; compose
transforms; see the transformed value updating live before publishing.

**Why this surface decides the product's fate:** the principal risk is that contracts feel like
friction to the engineer connecting a machine on a Tuesday
(`../product/vision-and-positioning.md` §8). This is where that is either resolved or not. The
live preview is the mechanism — it makes the contract feel like help ("yes, that is 0.82 m/s, not
820") rather than paperwork. Requirements NFR-UX-1 to NFR-UX-3 exist for this screen.

### 5.4 Contract diff and review — the differentiator surface
Side-by-side diff of two contract versions, with the computed classification prominent and
explained per change. Below it: affected topics grouped by created, unchanged and moved; affected
subscribers with last-seen times; affected bindings and KPIs. Approve or request changes inline.

**Design notes:** this is a code-review interface, and should look like one — people already know
how to read those. The classification badge and the subscriber count are the two things a reviewer
must not be able to miss.

### 5.5 Gateway and fleet health
Table of gateways: connection state, version, config revision, outbox depth and trend, message
rate, source states, clock skew, last seen. Expandable per source. SLO burn alongside.

**Design notes:** outbox depth is the leading indicator of every delivery problem, so it gets a
sparkline — one of the few places a sparkline is informative rather than decorative, because the
*trend* is the signal and the absolute number is not.

### 5.6 Lineage view
Navigable in both directions from any topic, attribute or tag. Backwards to the raw sample;
forwards to everything derived.

**Design notes:** a node-link diagram is the honest representation here, since the structure is a
graph. Keep it restrained: no physics simulation, no animation, a deterministic layered layout so
the same lineage always looks the same, and a collapsible text-tree alternative, because a text
tree is easier to read, search and paste into a ticket.

### 5.7 Quarantine view
Rejected publications with payload, violated rule, contract version, publisher and count. Group by
rule to make a systematic problem obvious. Replay after a fix.

### 5.8 Audit browser
Filterable, exportable table: actor, time, action, artefact, diff. Diff opens in the inspector.

### 5.9 Completeness view
Per source, per interval: a dense heatmap or bar strip of complete, incomplete and gateway-absent
intervals over a selected range, drilling to the specific gap.

**Design notes:** this is the visual form of the completeness guarantee and the screen a sceptical
buyer should be shown. It must be legible at a quarter's range and drillable to a minute. It must
render a gap as a gap.

---

## 6. Workflows the interface must make fast

Judged by interaction count and the need to leave the screen. These are the tests of the design.

| Workflow | Target |
| --- | --- |
| Connect a gateway and see raw data | < 5 min, no modelling (NFR-UX-1) |
| Promote a raw tag to a contracted attribute | < 10 interactions (NFR-UX-2) |
| Find the topic for a given physical machine | < 3 interactions from the home screen |
| Determine why a value looks wrong | Reachable from the value itself, without leaving the screen |
| See what a contract change would break | One action from the diff |
| Add a consumer with read access to one line | < 10 interactions |
| Find who changed a mapping, and what it was before | < 5 interactions |
| Confirm no data was lost during last night's outage | < 3 interactions |

---

## 7. Implementation guidance

| Concern | Direction |
| --- | --- |
| Framework | React with TypeScript. Conventional, well-staffed, and the UI is genuinely stateful |
| Component library | A headless library plus our own tokens and primitives. A pre-styled library brings its own visual language, which would fight every principle above |
| Styling | CSS custom properties for tokens; no inline magic numbers. Tokens from §4.2, with no additions without justification |
| Live data | MQTT over WebSockets directly from the broker with a read-only scoped token, so live values need no relay. Carried from the existing design, which got this right |
| Tables | Virtualised, with column sizing and ordering persisted per user |
| Charts | A minimal, labelled library. Per the data-visualisation rules above: gaps rendered as gaps, no smoothing, no decoration |
| State in the URL | Selection, filters and expansion encoded in the URL so any view is shareable |
| Theme | Light and dark, both first-class, system preference by default |
| Performance budget | Initial render of a 10,000-topic namespace under 2 s on an industrial PC with integrated graphics (NFR-PERF-9) |
| Offline | The UI is served by the platform and must not load anything from a CDN (NFR-OPS-3) |

---

## 8. What we leave to Grafana

Operational dashboards, trend charts for process engineers, TV-wall displays and anything a plant
wants to arrange for itself. We ship dashboard definitions.

The boundary: **we build the interface for governing and understanding the namespace; Grafana
displays what the namespace contains.** The test of whether a proposed screen belongs here is
whether it answers "is this data right, and what does it mean?" — if it answers "how is production
going?", it belongs in Grafana (`../product/scope-and-boundaries.md` §3).
