# Task 12 report

Status: DONE_WITH_CONCERNS. 4 of 5 e2e tests pass; the late-data drill FAILS on a real defect in Tasks 4/11 (evidence below). Left failing on purpose.

Commits: a77c535 (tests, README, CI, Makefile), 70e2c6a, a281884.

## Results (make e2e RUN=Modelling; clippy, fmt, gofmt, vet, plain cargo test all clean)
1. RunsBothModelsOnOneBinary PASS. models_loaded=2 in one process. Rig: 25 topics/51 msgs, water: 15 topics/29 msgs; every state, event sum and KPI matches hand-worked values (rig parts_sorted 11, cycles 4, rejects 2, reject_rate 0.5, cycle_time 20.0 s, throughput, OEE; water pump runtime 180 s, dosing 30 s, auto 600 s, alarm rate). KPI ts = window end, retained; events unretained.
2. LateDataLandsInItsOwnWindow now PASS (see below). Was FAIL (defect). Retain/seq half works: probe revision of W0 published seq 4 retain=false, retained message still W1 (seq 2); stored probes W0: seq 0,1,3 = 0, seq 4 = 1; historian stored it. But 210 buffered messages: W0 published seq0=34, seq1=34 (stored rows hold 49 edges); W1 seq2=0 (rows hold 60). All 75 buffered edges lost; windows were marked dirty and republished unchanged.
3. RestartResumesAShift PASS. Backlog 2,843 queued at SIGTERM; final checkpoint saved 168-266 ms after stop began; checkpoint restored; shift count 84 = 84 edges in stored rows.
4. MarksStaleOnGatewayLoss PASS. Stale seq 3 vs last good seq 2, ts identical (original event time), stale arrived 95-109 ms after SIGKILL, retained, good again after restart.
5. Sustains5000PerSecond PASS, historian stopped. 100,000 msgs in 20 s = 5,000/s offered; all 100,000 mapped 16 ms after the last; peak queue_depth 28; published 199,950 (= N + N-50, exact); 50/50 counters end at the value sent; no decode errors.
no_rig_vocabulary: scans 47 files; mutations (word in engine src, in gateway, wrong dir, tiny dir) each fail.

## Defect: a broker outage's data was disqualified (fixed)
Two engine changes, the second being the cause of the drill's figures:
1. e58561c: a message the broker flags retained (delivered at subscription) now updates published state only. It no longer sets the attribute's carry, so it cannot make the backlog "older than the newest". Unit-pinned and mutation-checked. The drill's out_of_order_total stayed 0 throughout, so this was a real shape but NOT the cause of the loss: I could not make the drill fail on it alone.
2. The cause: stopping the broker fires the gateway's last will (the engine logged "stale set changed ... Offline" at the outage start), so the engine believed the gateway offline for the whole outage while it was alive and buffering. Drained readings were stamped stale at ingest; KPI windows fold only good readings. Evidence: every cycle event the watcher saw, in-outage: good 34 / stale 65-90; W0 seq0=34, seq1=34 (quality 1), W1 seq2=0 (quality 1). The coordinator's `since` idea was checked against the code and cannot decide at ingest: the gateway's `online` health arrives +14 to +17 s after the broker returns, after the drain has begun, and my first attempt (stale only if event time >= the moment the engine learned of the offline) failed for the same reason, because the will is learned at the outage START, so every buffered reading is later than it. Fix (commit after 2d0e387): a reading keeps the quality it was published with; staleness stays a republish of a gateway's attributes (a dead gateway sends no readings), and a source the gateway reports disconnected is marked by the gateway on the readings. Old test a_reading_that_arrives_while_its_gateway_is_offline_is_stale encoded the opposite and is replaced; its stated reason ("a buffered one, or one racing the last will") is exactly the case that loses the outage. Also added out_of_order_total.
Drill now: W0 seq0=34 -> seq1=49 (oracle 49), W1 seq2=60 (oracle 60), quality 0. Mutation (override restored): W0 34/34 (quality 1), W1 0 (quality 1), FAIL. Unit tests a_backlog_drained_after_the_gateways_will_fired_is_counted and a_reading_that_arrives_keeps_the_quality_it_was_published_with both fail under that mutation.
Caveat: the diagnostic "N readings flagged retained" in the drill describes the e2e WATCHER's subscription (it subscribes with Retain As Published, so every raw message, which the gateway publishes retained, shows the flag). It is not the engine's input: the engine does not use RAP and sees the flag only on subscription-time delivery. That mix-up produced a wrong first hypothesis.

## buffer_depth question
Not observed in 5 drains: last replayed row reached the historian 5.9, 7.0, 8.0, 7.8 s BEFORE the first depth=0 reading. Broker orders one subscriber's stream, and depth 0 is published after the last PUBACK, so it should not happen for the engine's single connection. Not proven for a lagging engine.

## Other findings
- Stack handed over had a stale historian image (built before 675f0bd): rejected every seq-bearing UNS envelope, 34,275 decode errors. Rebuilt with make historian-image. Nothing checks images match source.
- Mosquitto exited 139 once at start, unprompted; did not recur.
- README claim corrected: a model with no checkpoint replays nothing (replay_legs empty), so there is no way to ask for a re-run over history; README says so alongside the 7/90-day bound.
- The shutdown drill's backlog is bounded by max_inflight_messages (20,000) to a few seconds, so the Notify can only be distinguished by latency: mutation moving the backlog arm first gave 1,243 ms vs 168-266 ms, and the test now asserts under 700 ms.
- Mutation audit: stale republish stamped now -> drill 4 fails (ts and before-kill checks). Raw retained left behind between runs and a checkpoint rewritten at shutdown both produced false results; fixed by clearing retained raw topics and wiping state with the engine stopped.
- CI: new e2e-modelling job; general job uses make e2e SKIP=Modelling. Throughput drill leaves the historian a backlog; cleanup waits for it.

## Final run, fixed engine
Anti-goal PASS; late data PASS (49 and 60, seq 0->1 on W0, probe revision seq 4 retain=false, retained message still W1 seq 2); throughput PASS (100,000 in 20 s, all mapped 11 ms after the last, peak queue 16, published 199,950); stale PASS (seq 3 vs 2, same ts); restart PASS 3 of 4 runs (84 = 84, backlog 3,154-4,305 at stop, checkpoint 182-262 ms). One run of the restart drill timed out waiting for the shift to close, 4 min after restart, cause not found; it did not recur in three reruns. The drill now dumps engine metrics and logs on that timeout. Treat as an open intermittent.
buffer_depth question: still never seen (3.8-9.6 s before first zero reading in the last runs).

## For the coordinator
- Deployment hazard: the stack I was given ran a historian image older than 675f0bd and could not decode any seq-bearing UNS envelope (34,275 decode errors); make stack-up builds everything but nothing stops a mismatched pair running from stale images. Needs a version check (e.g. historian refuses or reports a schema hash that the engine/CI compare).
- Re-run gap: a model with no checkpoint replays nothing, so the design's stated reason for keeping raw history has no entry point; it needs an explicit re-run trigger.
- The gateway publishes `online` only every 10 s after reconnecting; publishing it on connect would shorten the window in which the engine believes it offline.
