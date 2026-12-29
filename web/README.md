# The console

The screen a person uses to see the platform: which gateways are collecting,
what they are collecting, the contextualised tree, and the values arriving.
Item D on `docs/roadmap.md`, and increment I3 of
`docs/superpowers/specs/2026-12-09-ui-and-three-protocols-design.md`.

It reads `GET /v1/overview` and `GET /v1/history` from the control service
(I2); when nothing answers there it renders a bundled fixture and says so, in
a banner on the page: *"Showing example data. Nothing here came from a
plant."* That banner is load-bearing — a console that cannot tell you whether
a number came from a plant is worse than no console. The history panel repeats
it over the chart, because a chart is the easiest thing on the page to mistake
for a record of something that happened.

Since I7 it also writes. People sign in with an email and a password and carry
an `HttpOnly` session cookie the page never sees; what they may do follows
their role, and the **Admin** tab manages people, API tokens and the audit
trail. It configures a gateway on any of the three
protocols (I7.2), browses a device for what it offers rather than requiring
node ids typed from a document (I7.3), and drafts, checks, saves and activates
a line's model (I7.4). What it still cannot draw is a line's event rules or
its KPIs; the editor carries both through untouched rather than deleting what
it cannot show.

## Running it

To use the console, an install or `make stack-up` already serves it on
`http://localhost:8088`. To work on it:

```
npm ci
npm run dev
```

It opens on `http://localhost:5173`. `vite.config.ts` proxies `/v1` to
`http://127.0.0.1:9105`, which is where the read API answers; while nothing is
listening there the fetch fails and the fixture takes over. Nothing else has to
be running.

`npm run build` type-checks (`tsc -b`) and bundles. CI runs it.

`npm test` runs the panel's arithmetic on node's own test runner with
`--experimental-strip-types`, straight from the TypeScript sources — no test
framework is installed and none is wanted for this. The testable parts live in
`src/components/trend-shape.ts` (runs, scales, ticks, label fit, legend
spacing) and `src/data/invent.ts` (the fixture's stand-in history), both free
of React and the DOM. What is left untested is what the screenshots are for.

## Generated code, and the one file that is not

`src/types/*.d.ts` are generated from `schemas/*.schema.json` — the same six
wire schemas the Go and Rust contracts come from — by `scripts/gen-types.mjs`,
which `make gen-ts` and `make gen` run. They are committed, and CI fails on
drift, exactly as for the other two languages.

`src/types/api.ts` is hand-written, and has to be. It holds the read API's own
shapes, which have no schema yet, and `NarrowedSource`, which carries the rule
that a protocol discriminator constrains the settings object beside it. None of
the three generators can express that rule:

- `go-jsonschema` silently drops every `oneOf` branch and emits `interface{}`
  for `allOf`/`if`/`then`, so a document validates and is then stripped of the
  fields its branch carried, with no error anywhere.
- `cargo typify` renders a union as `Variant0 … VariantN`.
- `json-schema-to-typescript` does produce a real union, but cannot tie the
  discriminator to the sibling object.

So the schema uses nested per-variant objects with a sibling discriminator, and
the pairing rule is enforced by hand — in TypeScript by `NarrowedSource`, where
a wrong protocol/settings pairing is a compile error and a `switch` over
protocols is exhaustive. The evidence is in the design doc above and the rule
is a working agreement in `CLAUDE.md`.

## The fixture

`src/data/fixture.generated.ts` is built by `scripts/make-fixtures.mjs` from
`testdata/models/*.json` and `deploy/rig-gateway-config.json`, so the tags on
screen are the real rig's tags under their real paths, not invented ones. It
deliberately marks one tag stale and one bad, so the degraded states are
visible without a plant to break.

It carries **ages in milliseconds, not timestamps**, and `data/useOverview.ts`
stamps them at load. A fixture holding build-time timestamps showed every tag
as however old the bundle was, which made a live-looking console look frozen.

## Where data comes from

Two files know, and no others. `src/data/useOverview.ts` fetches
`/v1/overview`; `src/data/useHistory.ts` fetches `/v1/history` for one tag and
one window. Each falls back to the fixture and reports which it got as
`origin`, and every component that renders invented data says so on the page.
The rest take `Overview` and `Point[]` and do not care.

## Design grammar

Status colour follows IEC 60073: green normal, amber warning, red fault — the
convention the people who will use this already read on panel lamps. A status
is never colour alone: each tone has its own icon, and a word wherever there is
room for one. `src/lib/tone.ts` decides which status gets which; draw it with
`Pill`, or with `Lamp` where the word does not fit. Blue is for things you can
do. Light and dark both ship. The sidebar has the choice, and until somebody
makes one the console follows `prefers-color-scheme`.

Fonts (Inter, Poppins for headings, JetBrains Mono for codes) are bundled from
npm rather than fetched: a plant network often has no way out to a font server.

**The state band does not reuse those three.** `filling` is not a status, it is
an identity, and a fault red standing for "the fourth state this tag happens to
have" tells a controls engineer something untrue at a glance. States get a
separate five-slot categorical palette (`--slot-0`…`--slot-4`), validated in
both themes against this console's own surfaces. Every segment wide enough
carries its state's name, the legend names every state, and *Show table* lists
all of them. A segment too narrow for its whole name carries none — a clipped
`fillin` is not a state.
