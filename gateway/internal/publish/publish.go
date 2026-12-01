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
		c:        c,
		b:        b,
		m:        m,
		inflight: inflight,
		busy:     make(map[string]bool),
		pending:  make(map[uint64]bool),
		slots:    make(chan struct{}, inflight),
		progress: make(chan struct{}, inflight),
		acks:     make(chan uint64, ackBatchMax*2),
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
	// pending holds keys the broker has acknowledged but which have not yet
	// been removed from the buffer. Without this a batched removal would leave
	// a window in which a delivered message still looks queued and would be
	// published a second time.
	pending map[uint64]bool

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
			return err
		}
		if len(messages) == 0 {
			if !sleep(ctx, idleWait) {
				return nil
			}
			continue
		}

		var dispatched int
		for _, msg := range messages {
			if ctx.Err() != nil {
				return nil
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

			dispatched++
			p.wg.Add(1)
			go p.send(ctx, msg)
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

// claim reserves a message for publishing, or reports that it should be
// skipped: its tag already has a message in flight, it has already been
// delivered and is waiting to be removed, or it is no longer in the buffer.
func (p *publisher) claim(msg buffer.Message) bool {
	p.mu.Lock()
	defer p.mu.Unlock()

	if p.busy[msg.Topic] || p.pending[msg.Key] {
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

	p.mu.Lock()
	if err == nil {
		// Marked delivered before the tag is released, so the next listing
		// cannot hand this key out again while its removal is still queued.
		p.pending[msg.Key] = true
	}
	delete(p.busy, msg.Topic)
	p.mu.Unlock()

	if err != nil {
		if ctx.Err() == nil {
			slog.Warn("publish failed, message stays buffered",
				"topic", msg.Topic, "key", msg.Key, "error", err)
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
		p.mu.Lock()
		for _, key := range batch {
			delete(p.pending, key)
		}
		p.mu.Unlock()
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
