// Package publish drains the write-ahead buffer to the broker.
//
// The contract it keeps is narrow and load-bearing: a message leaves the
// buffer only once the broker has acknowledged it, so an outage at any point
// costs nothing, and messages for one tag reach the broker in the order they
// were recorded, so a consumer reading the retained value never settles on an
// older reading than one it has already seen.
package publish

import (
	"context"
	"fmt"
	"log/slog"
	"sync"
	"time"

	"uns/gateway/internal/buffer"
	"uns/gateway/internal/health"
)

// Client is the publishing side of an MQTT client. Publish returns once the
// broker has acknowledged the message, which is what lets the buffer entry be
// removed.
//
// This is an interface rather than autopaho's ConnectionManager so the
// acknowledgement rules can be tested without a broker: whether a message
// survives a missing PUBACK is the behaviour that matters most here, and it is
// hard to provoke against a real one.
type Client interface {
	Publish(ctx context.Context, topic string, payload []byte, retain bool) error
}

const (
	// defaultInflight is how many messages may be unacknowledged at once when
	// the caller does not say. A pool sets this to its connection count.
	defaultInflight = 8

	// peekBatch is how many buffer entries are listed at a time. It is well
	// above the inflight limit because entries whose tag is already in flight
	// are skipped, so the list has to reach past them to find work.
	peekBatch = 2000

	// Acknowledged keys are removed from the buffer in batches. Each removal
	// is an fsync, so removing one message at a time caps throughput at about
	// 1,600 messages a second however many connections are publishing --
	// which is what it did before this was batched.
	ackBatchMax  = 500
	ackBatchWait = 20 * time.Millisecond

	// failureLogEvery is the most often a failed publish is reported. Every
	// publish fails during a broker outage, and the dispatcher retries
	// continuously: one line each filled the disk.
	failureLogEvery = 5 * time.Second

	// idleWait is how long to wait before looking again when the buffer is
	// empty, so an idle gateway does not spin.
	idleWait = 25 * time.Millisecond

	// retryWait backs off when nothing can be dispatched, so a broker that is
	// rejecting messages is not hammered.
	retryWait = 250 * time.Millisecond
)

// Run publishes buffer messages until ctx is done.
//
// Messages are dispatched in key order with up to inflight unacknowledged at
// once. Two messages for the same topic are never in flight together, which is
// what preserves per-tag order while still pipelining across tags: a tag's
// next sample waits for its predecessor's PUBACK, but unrelated tags do not.
//
// A message whose publish fails stays in the buffer and is picked up again on
// the next pass, so nothing is lost and nothing blocks behind it.
func Run(
	ctx context.Context,
	c Client,
	b *buffer.Buffer,
	m *health.Metrics,
	inflight int,
) error {
	if inflight <= 0 {
		inflight = defaultInflight
	}
	p := &publisher{
		c:         c,
		b:         b,
		m:         m,
		inflight:  inflight,
		busy:      make(map[string]bool),
		delivered: newDeliveredSet(),
		slots:     make(chan struct{}, inflight),
		progress:  make(chan struct{}, inflight),
		acks:      make(chan uint64, ackBatchMax*2),
	}
	return p.run(ctx)
}

type publisher struct {
	c        Client
	b        *buffer.Buffer
	m        *health.Metrics
	inflight int

	mu sync.Mutex
	// busy holds the topics with a message in flight, which is what keeps one
	// tag's samples in order.
	busy map[string]bool
	// delivered holds the keys the broker has acknowledged, so that none of
	// them is ever published again.
	delivered *deliveredSet

	failures failureLog

	slots    chan struct{}
	progress chan struct{}
	acks     chan uint64
	wg       sync.WaitGroup
}

func (p *publisher) run(ctx context.Context) error {
	ackerDone := make(chan struct{})
	go func() {
		defer close(ackerDone)
		p.removeAcknowledged()
	}()

	err := p.dispatch(ctx)

	// Let the publishes already in flight finish and be recorded, then close
	// the ack channel so the remover flushes what it holds. Shutdown uses a
	// fresh context: the buffer must reflect what the broker actually took,
	// even though ctx is already done.
	p.wg.Wait()
	close(p.acks)
	<-ackerDone
	return err
}

func (p *publisher) dispatch(ctx context.Context) error {
	for {
		if ctx.Err() != nil {
			return nil
		}
		p.m.SetBuffer(p.b.Stats())

		// Always start from the oldest unacked message. After a disconnect
		// that is exactly where publishing has to resume from, and reading
		// from the front costs nothing because acked messages are deleted.
		messages, err := p.b.Peek(0, peekBatch)
		if err != nil {
			// Returning here stopped publishing for the life of the process:
			// main logged the error, the goroutine exited, and the gateway
			// went on collecting into a buffer nothing drained until it hit
			// its cap and began dropping the oldest -- reporting itself online
			// throughout. One unreadable record is not a reason to stop
			// draining the buffer, so it is reported and retried.
			p.failures.report("", 0, fmt.Errorf("listing the buffer: %w", err))
			if !sleep(ctx, retryWait) {
				return nil
			}
			continue
		}
		if len(messages) == 0 {
			if !sleep(ctx, idleWait) {
				return nil
			}
			continue
		}

		// Forget delivered keys this listing cannot contain. Peek returns the
		// oldest entries in key order, so the window only moves up, and a key
		// already removed from the buffer is never listed again: anything
		// outside this range can no longer be handed out. This is the only
		// place the set shrinks, which is what stops a key being republished
		// while an earlier listing is still being walked.
		p.delivered.pruneOutside(messages[0].Key, messages[len(messages)-1].Key)

		// A tag's message may only go out once its own previous message has
		// been delivered.
		//
		// Without this the walk carried on past a tag whose message it could
		// not take -- because that tag had one in flight -- and then dispatched
		// a LATER message of the same tag once the slot freed, leaving the
		// skipped one for the next listing. A tag's values then reached the
		// broker out of order: measured at 339 inversions in 2,000 messages
		// over ten tags, consistently, on code that passed its own order test
		// because every payload was identical. On a retained topic that leaves
		// the broker serving a value for the tag older than one it has already
		// served, which is the single thing this package promises not to do.
		//
		// Keying the gate on delivery rather than on "no publish in flight"
		// also covers a failed publish: the failed message stays in the buffer
		// and is not in the delivered set, so nothing newer for that tag
		// overtakes it while it is retried.
		previous := make(map[string]uint64, len(messages))

		// The listing is walked repeatedly until a sweep can dispatch nothing
		// more, rather than re-listing after every sweep.
		//
		// One sweep carries at most one message per tag, because a tag's next
		// message waits for its own previous one; with a thousand tags in a
		// two-thousand entry listing that is half of it, so re-listing each
		// time doubled the number of Peeks -- each of which reads and copies
		// two thousand records -- and cost about a third of the replay rate.
		// Re-walking the snapshot is safe now that the delivered set is never
		// cleared at removal: a key already stored is skipped by claim, so a
		// stale entry cannot be published twice.
		var dispatched int
		for {
			sweep := 0
			clear(previous)
			for _, msg := range messages {
				if ctx.Err() != nil {
					return nil
				}
				older, seenBefore := previous[msg.Topic]
				previous[msg.Topic] = msg.Key
				if seenBefore && !p.delivered.has(older) {
					continue
				}
				if !p.claim(msg) {
					continue
				}

				select {
				case p.slots <- struct{}{}:
				case <-ctx.Done():
					p.release(msg.Topic)
					return nil
				}

				sweep++
				p.wg.Add(1)
				go p.send(ctx, msg)
			}
			dispatched += sweep
			if sweep == 0 {
				break
			}
		}

		// Nothing could be dispatched, because every tag in this listing has a
		// message in flight. Wait for one to finish rather than sleeping a
		// fixed interval: with few distinct tags, a blind back-off here caps
		// throughput at one listing per interval.
		//
		// retryWait is the ceiling, not the usual case: it applies when every
		// publish is failing, and then backing off is the right thing.
		if dispatched == 0 {
			select {
			case <-ctx.Done():
				return nil
			case <-p.progress:
			case <-time.After(retryWait):
			}
		}
	}
}

// failureLog reports publish failures at most once per interval, with a count
// of what it swallowed.
//
// One line per failed publish is what the code did, and a broker outage makes
// every publish fail: the dispatcher retries continuously across every
// connection in the pool, so a one-hour outage drill wrote 54 GB into the
// gateway's container log and filled the disk. The gateway then cannot write
// its own buffer either, which is worse than the outage it was reporting, and
// on the industrial PC this is meant to run on it takes the machine with it.
type failureLog struct {
	mu       sync.Mutex
	last     time.Time
	suppress int
}

func (f *failureLog) report(topic string, key uint64, cause error) {
	f.mu.Lock()
	if time.Since(f.last) < failureLogEvery {
		f.suppress++
		f.mu.Unlock()
		return
	}
	suppressed := f.suppress
	f.suppress = 0
	f.last = time.Now()
	f.mu.Unlock()

	slog.Warn("publish failed, message stays buffered",
		"topic", topic, "key", key, "error", cause,
		"further_failures_not_logged", suppressed)
}

// suppressed is how many failures have been swallowed since the last report.
func (f *failureLog) suppressed() int {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.suppress
}

// deliveredSet holds the keys the broker has acknowledged.
//
// It exists so a message is never published twice. Its lifetime rule is the
// subtle part: a key is recorded when its PUBACK arrives and forgotten only
// once a fresh listing proves it can no longer be handed out -- never when it
// is removed from the buffer. See removeAcknowledged for what went wrong with
// the latter.
type deliveredSet struct {
	// An RWMutex because has is the hot path: it is called for every entry of
	// every sweep over a listing, as well as from claim.
	mu   sync.RWMutex
	keys map[uint64]struct{}
}

func newDeliveredSet() *deliveredSet {
	return &deliveredSet{keys: make(map[uint64]struct{})}
}

func (d *deliveredSet) record(key uint64) {
	d.mu.Lock()
	defer d.mu.Unlock()
	d.keys[key] = struct{}{}
}

func (d *deliveredSet) has(key uint64) bool {
	d.mu.RLock()
	defer d.mu.RUnlock()
	_, ok := d.keys[key]
	return ok
}

// pruneOutside forgets every key outside [lo, hi], the range a listing just
// covered.
//
// Correctness never depends on pruning -- it only bounds memory -- so it is
// skipped until the set is bigger than one listing could possibly protect.
func (d *deliveredSet) pruneOutside(lo, hi uint64) {
	d.mu.Lock()
	defer d.mu.Unlock()
	if len(d.keys) <= peekBatch {
		return
	}
	for key := range d.keys {
		if key < lo || key > hi {
			delete(d.keys, key)
		}
	}
}

func (d *deliveredSet) size() int {
	d.mu.RLock()
	defer d.mu.RUnlock()
	return len(d.keys)
}

// claim reserves a message for publishing, or reports that it should be
// skipped: its tag already has a message in flight, it has already been
// delivered and is waiting to be removed, or it is no longer in the buffer.
func (p *publisher) claim(msg buffer.Message) bool {
	p.mu.Lock()
	defer p.mu.Unlock()

	// Both conditions are read inside this one critical section, and send
	// records delivery inside the same one. Checking the delivered set outside
	// the lock looks harmless -- the set only ever grows -- but it is not: the
	// walk read "not delivered", the send then recorded delivery and released
	// the tag, and the walk went on to claim a key that had just been
	// published. One message in five hundred, published twice.
	if p.busy[msg.Topic] || p.delivered.has(msg.Key) {
		return false
	}
	p.busy[msg.Topic] = true
	return true
}

func (p *publisher) release(topic string) {
	p.mu.Lock()
	defer p.mu.Unlock()
	delete(p.busy, topic)
}

// send publishes one message and, on acknowledgement, hands its key to the
// remover.
func (p *publisher) send(ctx context.Context, msg buffer.Message) {
	defer p.wg.Done()
	defer func() {
		<-p.slots
		select {
		case p.progress <- struct{}{}:
		default:
		}
	}()

	// Retained, so a consumer joining later sees the last value of every tag
	// without waiting for it to change again.
	err := p.c.Publish(ctx, msg.Topic, msg.Payload, true)

	// Recorded and the tag released in one critical section, so claim cannot
	// observe a tag that is free while its last key still looks undelivered.
	p.mu.Lock()
	if err == nil {
		p.delivered.record(msg.Key)
	}
	delete(p.busy, msg.Topic)
	p.mu.Unlock()

	if err != nil {
		if ctx.Err() == nil {
			p.failures.report(msg.Topic, msg.Key, err)
		}
		return
	}

	p.m.IncPublished(1)
	p.m.ObserveLatency(time.Since(msg.Enqueued))
	p.acks <- msg.Key
}

// removeAcknowledged deletes delivered messages from the buffer in batches,
// because each delete is an fsync.
func (p *publisher) removeAcknowledged() {
	batch := make([]uint64, 0, ackBatchMax)
	ticker := time.NewTicker(ackBatchWait)
	defer ticker.Stop()

	flush := func() {
		if len(batch) == 0 {
			return
		}
		if err := p.b.Ack(batch); err != nil {
			// The messages were delivered but could not be removed, so they
			// will be published again on the next pass. The historian's dedup
			// key means that stores nothing twice, but it is still worth
			// saying.
			slog.Error("could not remove delivered messages from the buffer; "+
				"they will be published again", "count", len(batch), "error", err)
		}
		// What the gateway reports as its depth has to follow the removal. It
		// was refreshed only when the dispatcher began a pass, which after the
		// last message waits up to retryWait: the buffer was empty and the
		// metrics said 1, for a quarter of a second after every message. A
		// consumer reads a non-zero depth as "still draining a backlog".
		p.m.SetBuffer(p.b.Stats())
		// The delivered set is deliberately NOT cleared here. Clearing a key
		// at this point is what let it be published twice: dispatch walks a
		// listing taken in an earlier transaction, and a key retired while the
		// walk was still heading towards it passed claim again. Seen as
		// "tag09 published sequence 50 after 430" -- an older message
		// republished after a newer one, which on a retained topic drags the
		// broker's retained value for that tag backwards. dispatch prunes the
		// set instead, against a listing that proves the key cannot reappear.
		batch = batch[:0]
	}

	for {
		select {
		case key, ok := <-p.acks:
			if !ok {
				flush()
				return
			}
			batch = append(batch, key)
			if len(batch) >= ackBatchMax {
				flush()
			}
		case <-ticker.C:
			flush()
		}
	}
}

// sleep waits for d, reporting false if ctx ended first.
func sleep(ctx context.Context, d time.Duration) bool {
	select {
	case <-ctx.Done():
		return false
	case <-time.After(d):
		return true
	}
}
