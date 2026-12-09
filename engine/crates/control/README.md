# The read API

What the console shows, served over HTTP. Reads only: the broker ACL grants
this service no write at all, and it opens no write path to Postgres.

```
GET /healthz                      no auth; says only that the process is up
GET /v1/overview                  everything the console renders
GET /v1/history?topic=&from=&to=  one topic's stored history
```

`/v1` needs `Authorization: Bearer <CONTROL_API_TOKEN>`. The service refuses
to start without a token rather than serving a plant's data to whoever finds
the port.

## Three sources, because no one of them has it all

| What | Where from | Why there |
| --- | --- | --- |
| Gateway configuration, desired and reported | Retained MQTT | Postgres holds none: `historian::decode::classify` returns `Ignore` for `config/`. |
| Gateway and per-source health | Retained MQTT | `decode_health` stores only the `status` string and discards `sources`, `clock_skew_ms` and `config_revision`. |
| The tree, units, lineage | Postgres, `model_attributes` | The source of truth for model configuration. |
| Current values | Postgres, newest `samples` row per `uns` topic | |
| Historian lag | Postgres, newest stored health row | Needs a *stored* row by definition. |
| How old all of it is | This service's clock | Neither of the others can say. |

The design doc's inputs table originally put health in Postgres. It was wrong;
the correction is recorded in
`docs/superpowers/specs/2026-12-09-ui-and-three-protocols-design.md`.

## The honesty rule

Values here are **newest stored, not now**. Every reading carries `age_s`, and
`freshness.historian_lag_s` is served beside them, so a console cannot show a
number without showing how much to trust it.

`age_s` is computed here rather than left to the browser on purpose. A viewer
whose clock is a minute out would otherwise see every tag a minute stale, on a
page whose entire job is saying how current the data is.

`historian_lag_s` is negative when nothing is stored at all, which is not the
same as being caught up and must not render as zero.

## The three rules it must never break

From the design doc, and each one a way the console could lie about a plant
while looking perfectly healthy. They live in `tests/rules.rs`, and each was
run against a deliberately broken `assemble` to confirm the test fails:

1. **Every tree value carries its age.** Ten mutations were run against this
   module; the two that matter here are serving a constant age and dropping
   the negative-age clamp. Both caught.
2. **A gateway whose health is past the staleness horizon is never reported
   online.** A retained MQTT message outlives its publisher — that is what
   retention is for — so a gateway unplugged an hour ago still has
   `{"status":"online"}` sitting on the broker. Past the horizon it has *no*
   health rather than stale health; there is no honest way to render
   "online, probably".
3. **Desired and reported disagreeing is surfaced**, including when they
   disagree about which sources exist at all. A revision comparison alone
   misses the case that matters most: a gateway reporting the revision it was
   given while not collecting a source in it. That is what a partial apply
   looks like, and the naive implementation shows a green tick over it.

## Holding the shape to the console's types

`web/src/types/api.ts` is hand-written, because no generator here can express
a discriminated union (`CLAUDE.md` records why). So `tests/shapes.rs` writes
`web/src/data/wire-sample.generated.json` from this service's own `assemble`,
and `web/src/types/wire-check.ts` compares the field names against `Overview`
at compile time, in both directions. A renamed, dropped or added field fails
`npm run build` naming the field.

That gate has been wrong twice and both versions passed their own tests:
`as unknown as Overview` tells the compiler to stop checking, and
`const x: Stray[] = []` checks nothing because an empty array is assignable to
every array type. Mutation testing is what found both. If you change that
file, break the Rust struct on purpose and confirm the console build fails.
