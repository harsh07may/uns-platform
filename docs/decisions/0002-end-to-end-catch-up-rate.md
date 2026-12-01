# 2. The end-to-end catch-up rate is reported, not gated

## Status

Accepted. Supersedes nothing; records a gap the drills deliberately leave open.

## Context

The MVP target is that an hour of backlog is caught up in under five minutes:
1,000 messages a second for an hour is 3.6 million messages, so 12,000
messages a second.

That number can be measured in two places, and they are not the same
measurement.

`TestReplayRate`, in the gateway's publish package, drives the publisher
directly against the broker with a 60,000 message backlog over a thousand
tags. It measures one component, and it is stable enough to gate: five
consecutive runs on the development host gave 12,436, 12,969, 13,874, 15,375
and 15,945 msg/s. It needs a quiet broker, which is why `make test-integration`
stops the compose historian for the duration — with the historian subscribed to
everything and writing every message to Postgres on the same CPU, the same test
reads 11,313 to 12,283 msg/s and the gate becomes a coin toss.

`TestCatchUpRate`, in the end-to-end drills, measures the whole pipeline: the
gateway replaying while still collecting a thousand changes a second, the
broker relaying, and the historian committing every row to TimescaleDB — all in
containers on one machine. Observed rates across runs of identical code: 112,
367, 666, 1,746, 3,458 and 6,485 msg/s. A factor of 58.

The spread is not random. The 112 msg/s run was this drill running last in a
full suite, after four other drills had put half a million rows into `samples`;
the 1,746 msg/s run was the same drill, same code, on a stack brought up
seconds earlier. What the drill measures most strongly is how much history the
database already holds.

## Decision

The end-to-end drill asserts that the backlog drains completely, logs the rate,
and does not gate on it. The 12,000 msg/s target is gated in `TestReplayRate`,
where it is attributable to the code.

The honest statement of where the product stands: **the end-to-end catch-up
target is not met on the development host and is not measured anywhere as a
pass/fail gate.** What dominates it is not the publisher — it is the historian
writing to the same Postgres on the same CPU as everything else.

## Alternatives considered

**Gate the end-to-end rate at 12,000 msg/s.** It would fail most runs on this
hardware for reasons that have nothing to do with the code. A gate that fails
for the machine gets disabled within a week, and then it is worse than no gate.

**Gate it at a lower figure, say 400 msg/s.** Passing such a gate would say
nothing about the target, and its presence would imply the target was covered.

**Drop the drill.** It is the only test that proves a backlog drains end to end
at all, which is the behaviour that matters most; only the rate is unmeasurable
here.

## Consequences

- A real end-to-end throughput regression between roughly 200 and 12,000 msg/s
  shows up only as a slower number in a log line that a human has to read.
  `TestReplayRate` is what would fail on a publisher regression; a regression in
  the historian's ingest rate has no gate at all.
- The figure has to be established on representative hardware before anyone
  relies on it. Plan 5's 72-hour soak is where that belongs, with the historian
  on its own machine, which is how it would actually be deployed.
- Raising mosquitto's `max_inflight_messages` from 500 to 20,000 took the
  historian's ingest from about 700 rows/s to several thousand. Whatever is
  measured next should check that setting first.

## Verified by

- `e2e/drills_test.go` `TestCatchUpRate` — drains completely, logs the rate.
- `gateway/internal/publish/publish_integration_test.go` `TestReplayRate` —
  gates 12,000 msg/s, and its comment carries both sets of figures.
- `Makefile` `test-integration` — stops the historian so the gate measures the
  publisher.
