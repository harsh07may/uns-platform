# Plan 1 — rulings and deferrals

Every judgement call made while building Plan 1 that a reader could reasonably
have made differently, with what it costs if it is wrong. Decisions large
enough to need argument are ADRs in `docs/decisions/`; this is everything
below that bar but above "obvious".

**This is a reconstruction.** The ledger kept while building was lost with the
container it lived in; nothing uncommitted survives here. It was rebuilt from
the commit messages, which carry the reasoning and the measurements, so the
substance is intact and the exact wording is not. Assume it is near-complete
rather than complete.

## Contracts

| Ruling | Cost if wrong |
| --- | --- |
| `value` is an `anyOf` with an explicit `integer` branch, not the plan's `type: [...]` union. | The generated types are `interface{}` and `serde_json::Value`, and every integer above 2^53 silently becomes a float. This is the defect the whole large-integer thread exists to fix. |
| `format` assertion turned on explicitly. | Draft 2020-12 makes `format` an annotation by default, so a malformed timestamp would validate. |
| Generated types committed, with a CI drift check, rather than generated during the build. | A schema change ships without its types, or two toolchain versions produce different code and nobody notices which is in the image. |
| One Go file for every schema; one Rust module per schema with a generated `lib.rs` that *declares* modules instead of glob re-exporting. | typify emits a private error module per schema, so globs collide and the crate stops compiling. |
| `cargo-typify` pinned to 0.4.3; `go-jsonschema` pinned by the Go 1.24 `tool` directive. | The drift check starts failing for reasons unrelated to any schema change. |

## Stack

| Ruling | Cost if wrong |
| --- | --- |
| The broker healthcheck completes a real TLS handshake, authenticates and publishes, rather than opening a socket. | A bare TCP probe logs an SSL error every two seconds, and the broker log is the thing a drill is read from. |
| Every image tag pinned; toxiproxy by digest. | A drill stops reproducing, and the one that matters is the one that only fails sometimes. |
| `samples` carries `num_i64` beside `num` and `txt` (ADR 0001). | Either large integers lose precision, or every numeric query has to cast text. |
| Dedup on `(topic_id, time, seq)` with `ON CONFLICT DO NOTHING`. | Redelivery after a crash — which is normal, by design — double-counts every average. |
| Dev credentials (`uns:uns`, `tester` with `readwrite #`) kept, and written down as dev-only. | Someone ships them. Recording beats hiding. |
| Images package host-built binaries on `ubuntu:24.04`, matching the host's glibc 2.39. | The build sandbox gives containers no route to crates.io or proxy.golang.org, so an in-container build cannot work at all; `debian:bookworm` carries glibc 2.36 and will not load the binary. |
| The test server advertises `--host testserver`. | A sibling container resolves `testserver` and the endpoint the server offers does not match, so no session is established. |

## Gateway

| Ruling | Cost if wrong |
| --- | --- |
| Identity and plumbing from the environment; *what to collect* only from MQTT. Tags never come from the environment. | Two sources of truth for configuration, and the retained `desired` message stops being authoritative. |
| `security_mode: None` requires `GW_ALLOW_INSECURE`. | An insecure session becomes the easy default. |
| A per-source `seq` persisted in bbolt, not held in memory. | Sequence numbers restart with the process, and a gap becomes indistinguishable from a restart — which is the one thing every drill depends on telling apart. |
| At the buffer cap the oldest messages are dropped and counted, rather than collection blocking. | Back-pressure reaches the PLC subscription and the gateway stops being a passive observer. |
| Acknowledged messages removed in batches (500 / 20 ms), not one at a time. | An fsync per removal dominates the publish path. The guard this needs is exactly where the duplicate-publish defect lived, so the batching is right and its bookkeeping had to be made right. |
| gopcua's `AutoReconnect` disabled; the gateway runs its own backoff, 1 s to 30 s, reset by any session that reached streaming. | Without the reset a long outage leaves the backoff at its maximum, and a momentary drop hours later costs thirty seconds of data. |
| The subscription's publishing interval is fixed at 100 ms and decoupled from `sampling_interval_ms`. | One tag asking for 1,000 ms sampling adds a second of delay to every other tag in the source, *after* sampling — consuming the entire p95 budget with one setting. |
| A rejected tag costs that tag; a source with every tag rejected still fails. | One renamed node id stops the other 999 tags. A PLC program can change under a configuration that was valid when deployed, so this is not only operator error. |
| `TestNoWriteCalls` fails if it scanned fewer than five files. | The test passes by looking in the wrong place, which is the only way a grep-based test fails. |
| Node ids percent-escape `%`, `/`, `+`, `#`, C0 and DEL, reversibly. | A node id breaks the topic structure, or two different ids collide on one topic. |
| A Float tag publishes the widened double (`0.1` → `0.10000000149011612`). | Shortening it to the literal that round-trips through `float32` invents precision the device never reported. Same principle as ADR 0001, opposite-looking result. |
| Eight broker connections, one publish in flight each, topics hashed to connections. | One connection measured 2,200 msg/s against 17,523 for eight. The honest limit is that the broker may still interleave across connections. |
| A delivered key is forgotten only when a fresh listing proves it cannot be handed out again — never when it is removed from the buffer. | A key delivered and retired while a walk is still heading towards it gets published twice. Measured: 20 duplicates in one run of 60. |
| `claim` reads the busy map and the delivered set in one critical section. | Checking them separately is its own race. Measured at one duplicate in five hundred — my own, introduced while fixing the first one. |
| A tag's message waits for that tag's previous message *in the listing* to be delivered; the snapshot is re-walked rather than re-listed. | Without the gate, 339 order inversions per 2,000 messages, and the broker serves a retained value older than one it has already served. Re-listing instead of re-walking costs 20% of throughput. |
| Publish failures reported at most every five seconds with a count of what was swallowed. | One line per failed message wrote 54 GB during the one-hour drill and filled the disk, after which the gateway could not write its buffer either. Measured, not hypothetical. |
| A listing error retries instead of returning from the dispatcher. | The gateway collects into a buffer nothing drains, to its 2 GiB cap, while reporting itself online. |
| `_total` metrics served as counters, one snapshot per scrape. | A counter served as a gauge makes `rate()` wrong for whoever builds the first dashboard; six snapshots per scrape can report six different instants in one response. |
| A revision at or below the one in effect is ignored. | The retained `desired` message is redelivered on every reconnect, and re-applying it restarts every source for nothing. |
| `running` means "the configuration whose sources are up"; `stop` clears it. | A configuration whose sources never came up stays recorded as in effect, the retained deploy carrying that exact revision is then ignored, and the gateway is unrescuable by redeploy *or* rollback. |
| The cached configuration at startup uses `StartCached`, not `Apply`. | `Apply` rolls back what does not come up — but this path is taken *because* the broker is unreachable, so there is nothing to roll back to and nobody waiting for a report. It was abandoning a configuration it knew was good after 20 s. |
| The deploy handler's ready channel is created once, in a constructor. | Lazy creation let `init` and `handle` each allocate one; `handle` then waited 30 s on an orphan and dropped the only configuration message the gateway gets until the next deploy. |
| The shutdown drain waits for the running publisher to return. | Two publishers on one pool keep two delivered sets, so between them they can publish a key twice and invert a tag's order. |

## Historian

| Ruling | Cost if wrong |
| --- | --- |
| A message is acknowledged only after the transaction holding it commits. | A historian that dies mid-batch loses everything in it. This ordering is the design, not an optimisation. |
| Binary COPY into a temp table, then `INSERT … ON CONFLICT DO NOTHING`. | Per-row inserts cannot hold 5,000 rows inside 500 ms; measured at 180 ms. |
| The event loop does nothing but poll. Storing and acknowledging run on their own task, with an **unbounded** channel between them. | rumqttc's ack is a request on a bounded channel only the event loop drains, so acking from inside that loop deadlocks the service under a burst — measured, frozen at 14,999 rows against 154,857 published. `max_inflight_messages` is the real backpressure, so the channel cannot grow without bound. |
| `poll()` is not wrapped in a timeout. | It is not cancel-safe. The batch's wait limit belongs with the batch. |
| Subscribing is spawned, not awaited inside the poll loop. | Same cycle as the deadlock: on reconnect the store task may already have filled the request channel. |
| A message that violates its contract is counted and acknowledged, not retried. | One poison message blocks the queue forever. |
| A deadlocked flush is retried, and topic ids reach the cache only after the commit. | `samples` is a hypertable whose `topic_id` references `topics`, so creating a chunk locks `topics` against an ordinary insert into it, and two writers take that pair of locks in opposite orders. Postgres kills one. Plan 1 has a single writer and never meets it; the modelling engine will. Publishing ids before the commit was worse than the deadlock: a rolled-back transaction left the cache holding ids that no longer existed, so every later flush failed the foreign key, for good, with the service still reporting itself healthy. |
| Reconnect when the client reports itself closed, dropping the topic cache with it. | `tokio_postgres` gives no way back: every later query on a dead client fails forever. The historian retried the same dead client once a second while reporting itself healthy, so an ordinary database restart cost nothing for an hour and then everything. |
| `/healthz` answers 503 while a batch cannot be stored, and the compose healthcheck reads it. | A TCP probe said healthy for twelve minutes while nothing at all was being written. |
| Store tests are `#[ignore]`d. | A plain `cargo test` has to pass without a database; CI's Rust job has no stack, and these seven tests failed it. |
| The reconnect test terminates only its own backend. | `pg_terminate_backend` across all backends takes down the sibling tests and the historian — five of seven failing at once, which is also the signature of a flake recorded twice and never explained. |

## Drills

| Ruling | Cost if wrong |
| --- | --- |
| Loss is a gap in a contiguous sequence above a watermark, not a count against what the test server generated. | A count cannot distinguish "generated before the gateway subscribed" from "lost", so it either fails always or proves nothing. The limitation it carries is in the README. |
| Quiescence watches stored raw rows, not the historian's insert counter. | The counter never settles: health and metrics keep arriving for as long as the stack is up. Measured at ~1 row/s forever, which is why the first version waited out its full budget. |
| The drain budget is four times the outage, floored at twenty minutes. | It is a liveness bound, not the measurement. The same hour of data has taken nine minutes and nearly three hours on this host. |
| The e2e watcher uses the gateway's own reconnecting client. | A bare paho client never reconnects, so stopping the broker silences it for good and the drill reports no data when the gateway has resumed. |
| The gateway connects direct to the broker; only the network-cut drill recreates it behind toxiproxy. | Routing everything through the proxy halved throughput — 6,474 msg/s against 16,105. |
| `make test-integration` stops the historian and runs packages one at a time. | The historian writing to the same Postgres on the same CPU cost `TestReplayRate` a quarter of its throughput and took it below its own target; parallel packages measured each other. |
| Toxiproxy is opt-in. | Otherwise every drill pays for a proxy only one of them needs. |
| Where a RED is inherently flaky, mutation verification stands in for it. | "The test failed before the fix" is not available for a 1-in-10 race. Removing the fix and watching the test fail 10 of 10, or 1 in 60 with 20 duplicates, is. |
| `nextRevision` is strictly increasing within a run, not second-resolution. | Two deploys in one second produce the same revision, which is ignored by design, so the second deploy silently never happens. |
| Every deploy claims its revision, and a claim moves the floor `nextRevision` works from. | Making revisions monotonic exposed what second-resolution had hidden: a test deriving one by arithmetic (`bad := good + 1`) hands the gateway a number the counter never issued, and the next `nextRevision` then returns one the gateway has already moved past. Caught by the suite after I introduced it; cost a full run. The claim also turns a stale revision into an immediate, named failure instead of a 120 s timeout in whichever test runs next. |
| `waitForReport` holds one subscription instead of polling. | Up to 240 TLS handshakes and MQTT sessions per call, every one of them in the broker log a drill is read from. |

## Deferred, with reasons

Carried in the README's *Known gaps*, repeated here so this file stands alone:
the gateway's `/healthz` not reflecting progress; the per-flush temporary
table; `max_queued_bytes` unmeasured at 3.6M queued messages; the Float
widening (ruled, kept); up to one append batch lost in a power cut without the
drills noticing; both containers running as root.

Two more, too small for the README:

- **`classify` lives in `decode.rs`, not the `classify.rs` the plan lists.**
  It is nine lines and its only caller is in `decode.rs`. Left alone.
- **The `_meta` health and metrics topics add ~1 stored row/s forever.** Benign,
  and load-bearing for the drills, which use it as the signal that the pipeline
  is alive. Worth knowing before anyone reads `samples` row counts as tag data.
