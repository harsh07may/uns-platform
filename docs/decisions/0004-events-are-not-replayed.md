# 4. An engine restart can lose event messages, and the KPI will not show it

## Status

**Fixed on 29 December 2026**, before alarms were built on what the engine
publishes. The rest of this document describes the defect as it was.

A restart now publishes everything that happened while the engine was away, in
order: events, and each value of each tag, which had the same defect in a
milder form (only the newest value came). It is held while `samples` is read
and published afterwards, up to 100,000 of them for each line; beyond that the
oldest go, are counted in `replay_unpublished_total`, and every tag still gets
its newest value.

No flag on the replay was needed. A source is read back from where its own
checkpoint ended, which makes everything read a restart gap; a source the
checkpoint never saw has no such place, and of that one only the newest value
is published, as before. The engine also waits, when it is stopped, until the
broker has confirmed what it published, because the last checkpoint counts that
as said.

What remains: an engine that is killed, not stopped, can lose what it handed
over in the last moments before its checkpoint and the broker never got.

## Context

The modelling engine publishes two kinds of derived message. A KPI is a number
for a window, republished with a higher `seq` whenever the window's data
changes. An event is a statement that something happened at an instant — a
rising edge, a threshold crossing — published once, unretained.

The design says replay rebuilds rather than re-announces
(`docs/superpowers/specs/2026-12-02-modelling-engine-design.md`, "Replay
rebuilds, it does not re-announce"):

> During a replay the engine rebuilds window and rule state and recomputes
> KPIs, but publishes nothing to MQTT until it has caught up. Events are not
> retained, so re-emitting them would fire every consumer's webhook again for
> things that happened days ago; a 90-day corrected re-run would publish 90
> days of traffic.

That reasoning is right for the case it was written about: re-running a
corrected model over three months of history must not replay three months of
webhooks. The defect is that the implementation cannot tell that case from a
twenty-second restart, and applies the rule to both.

## What actually happens

`router.rs` sets `emit = false` for `Mode::Replay`. In `ingest`, the rule still
fires and `kpi::fold` still runs, so the accumulator is correct; only
`publish::event_message` sits behind `if emit`, and there is no `else`. The
emission is dropped.

State does not have this problem. `publish_state`, a few lines below, stashes
into `pending_state` when it cannot publish, and `flush_replayed_state()`
republishes once publishing is enabled. **Events have no equivalent stash.**
That asymmetry is the whole defect.

The live stream would otherwise cover the gap: the engine keeps a persistent
MQTT session with QoS 1 and manual acknowledgement, so a reading published
during the downtime is redelivered on reconnect and would be processed with
`emit = true`. But `service::boot` runs every replay leg to completion *before*
the broker is connected, and the replay query has no upper time bound, so it
consumes everything the historian has written up to the present. The live
redelivery of those same rows is then dropped as a duplicate by
`replayed_until`, and `main.rs` acknowledges the message unconditionally
whatever `handle` did with it. The broker discards it. There is no second
chance.

So, per reading published while the engine was restarting:

| Historian had written it to `samples` before the replay query ran? | KPI | State | `events/<name>` |
|---|---|---|---|
| yes | correct | correct | **lost, permanently and silently** |
| no | correct | correct | published |

This contradicts the design's own stated priority, that recovery does not
depend on the historian and the live stream is the primary source. For a
restart it is not: the `samples` replay pre-empts it, and only events pay.

## Why it went unnoticed

The KPI is recomputed from `samples` on replay, so it is exactly right whether
or not the event was published. A test that checks KPIs against a stored-row
oracle — which is what the drills do, correctly — cannot see this. In the run
that surfaced it, the shift KPI read 83 against an oracle of 83 while one
in-window edge had no event message.

The nearest unit test pins the opposite.
`a_message_the_replay_already_folded_is_not_folded_again_when_it_arrives_live`
asserts the live redelivery publishes nothing at all. Its real concern is
double-counting the KPI, which it prevents correctly, but `out.is_empty()` is a
stronger claim than it needs and it made the loss look intended. A reviewer
looking for event coverage across a restart would find that test and conclude
the case was handled. It has been relaxed to assert no second KPI contribution,
with a comment pointing here.

No test anywhere pinned event publication across a restart. That absence, not
the dropped message, is the finding.

## Evidence

Cold run of the restart drill, 2026-12-08:

- missing edge at `13:18:05.924`
- engine shutdown at `13:18:06.55`, checkpoint saved `13:18:06.541`
- restart restored the checkpoint at `13:18:07.04`

The edge arrived 0.6 s before the stop, among the 4,636 readings the drill
reports as unprocessed at that moment. It was never handled live; on restart it
was replayed from `samples`, folded into the KPI, and its event never published.

One lost event is not the magnitude to expect in general. The count equals how
many rows the historian had written past the engine's checkpoint watermark when
the replay query ran. That drill floods the stack immediately beforehand, so the
historian was far behind and the number was one. **With a current historian it
is the entire downtime's worth of events.** The drill now waits for a historian
within 2 s before it starts, which makes the larger version more likely to
appear.

## Consequences

Accepted for now:

- Event messages are not at-least-once across an engine restart. Any consumer
  that counts events, or acts once per event, can miss some. KPIs, state and
  the stored `samples` rows are unaffected.
- This must be fixed before the engine feeds anything that acts on events —
  a webhook, an alarm, a counter kept outside the engine. It is recorded here
  rather than fixed inside the modelling engine plan because the fix changes
  the replay path's contract, not the tests that found it.

The fix, when it is written, needs the replay bounded so a restart gap is
distinguishable from a corrected re-run: a `to` on the replay, or a per-leg
flag saying which of the two this is. Then events inside a restart gap can be
stashed and flushed the way state already is, while a 90-day re-run stays
silent. Scheduled as a plan item; see the follow-ups in
`docs/superpowers/plans/2026-12-02-modelling-engine.md`.

## Alternatives considered

**Publish events for every replayed row.** Rejected: it is the behaviour the
design's rule exists to prevent, and a corrected 90-day re-run would fire every
consumer's webhook for everything that happened in those 90 days.

**Connect the broker before replaying, so the live redelivery arrives first.**
Rejected as a fix on its own: it changes which of the two paths wins the race
but does not remove the race, and it would let live readings interleave with a
replay that is still rebuilding window state.

**Treat the KPI as sufficient.** Rejected. An event is a product feature in its
own right, not an intermediate value on the way to a KPI.
