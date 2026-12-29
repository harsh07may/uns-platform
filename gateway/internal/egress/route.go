package egress

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"strings"
	"sync"
	"time"

	"uns/gateway/internal/buffer"
	"uns/gateway/internal/contracts"
)

const (
	// queueLimit is each route's own share of the disk. When it is full the
	// oldest messages go, and are counted.
	queueLimit int64 = 1 << 30

	// sendLimit is how long one attempt may take.
	sendLimit = 30 * time.Second

	firstWait   = time.Second
	longestWait = 30 * time.Second

	// comparison is how many refused messages are looked at, none accepted,
	// before it is asked about as many others from further back. If it refuses
	// those too, the refusals are taken to be about the destination.
	comparison = 10

	// lookAhead is how far back in the queue those others can come from.
	lookAhead = 5000

	// longestReason is what health.schema.json allows.
	longestReason = 300
)

// Message is one value as it arrived.
type Message struct {
	Topic string
	// Payload is the envelope. It is empty when the topic was cleared.
	Payload []byte
}

// Destination is a system that data is sent to.
type Destination interface {
	// Send returns nil once every message was accepted. A Refused says no to
	// one of them; any other error is the destination's or the network's.
	// Neither may hold a password or a webhook's address.
	Send(ctx context.Context, batch []Message) error
	// Check finds out whether Send could work, and changes nothing.
	Check(ctx context.Context) error
	Close()
}

// Refused says that the destination read the message and said no to it.
type Refused struct{ Err error }

func (r Refused) Error() string { return r.Err.Error() }
func (r Refused) Unwrap() error { return r.Err }

// Later says when to ask a destination again, because it said so.
type Later struct {
	Err   error
	After time.Duration
}

func (l Later) Error() string { return l.Err.Error() }
func (l Later) Unwrap() error { return l.Err }

// longestLater is how long a destination can make a route wait. An alarm that
// is told of tomorrow is no use.
const longestLater = 5 * time.Minute

// Route delivers what one route matches: its queue on disk, and the one worker
// that empties it.
type Route struct {
	settings contracts.Route
	queue    *buffer.Buffer
	to       Destination

	// created is set when the queue was not there before.
	created bool

	wake   chan struct{}
	cancel context.CancelFunc // nil while no worker runs
	done   chan struct{}
	close  sync.Once

	// Shorter in tests.
	firstWait, longestWait time.Duration

	mu           sync.Mutex
	deliveredAt  time.Time
	failingSince time.Time
	reason       string
}

// OpenRoute opens the queue at path, with whatever still waits in it. The
// route owns the destination from here on.
func OpenRoute(path string, settings contracts.Route, to Destination) (*Route, error) {
	queue, err := buffer.Open(path, queueLimit)
	if err != nil {
		return nil, err
	}
	return &Route{
		settings: settings, queue: queue, to: to,
		deliveredAt: queue.Stats().AckedAt,
		wake:        make(chan struct{}, 1),
		firstWait:   firstWait, longestWait: longestWait,
	}, nil
}

// Start begins to deliver, unless the route is off.
func (r *Route) Start() {
	if !r.settings.Enabled {
		return
	}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	r.cancel, r.done = cancel, done
	go func() {
		defer close(done)
		r.work(ctx)
	}()
}

func (r *Route) stop() {
	if r.cancel != nil {
		r.cancel()
		<-r.done
		r.cancel = nil
	}
}

// Use goes on with other settings and another destination. What waits is sent
// there.
func (r *Route) Use(settings contracts.Route, to Destination) {
	r.stop()
	r.to.Close()
	r.settings, r.to = settings, to
	r.mu.Lock()
	r.failingSince, r.reason = time.Time{}, ""
	r.mu.Unlock()
	r.Start()
}

// Close stops the worker. What still waits stays on disk.
func (r *Route) Close() {
	r.close.Do(func() {
		r.stop()
		r.to.Close()
		if err := r.queue.Close(); err != nil {
			slog.Error("closing a route's queue", "route", r.settings.Key, "error", err)
		}
	})
}

// Put returns once the messages are on disk.
func (r *Route) Put(messages []Message) error {
	now := time.Now()
	items := make([]buffer.Item, len(messages))
	for i, m := range messages {
		items[i] = buffer.Item{
			SourceID: r.settings.Key,
			Topic:    m.Topic,
			Enqueued: now,
			Encode:   func(uint64) ([]byte, error) { return m.Payload, nil },
		}
	}
	if err := r.queue.Append(items); err != nil {
		return err
	}
	select {
	case r.wake <- struct{}{}:
	default: // already awake
	}
	return nil
}

func (r *Route) work(ctx context.Context) {
	wait := r.firstWait
	for ctx.Err() == nil {
		batch, due, err := r.next()
		if err == nil && (len(batch) == 0 || due > 0) {
			r.sleep(ctx, due, r.wake)
			continue
		}
		if err == nil {
			err = r.deliver(ctx, batch)
		}
		if ctx.Err() != nil {
			return
		}
		r.outcome(err)
		if err == nil {
			wait = r.firstWait
			continue
		}
		asked := time.Duration(0)
		var later Later
		if errors.As(err, &later) {
			asked = min(later.After, longestLater)
		}
		r.sleep(ctx, max(wait, asked), nil)
		wait = min(2*wait, r.longestWait)
	}
}

// sleep ends early when ctx does or wake says so. With no time it waits for
// those alone.
func (r *Route) sleep(ctx context.Context, d time.Duration, wake <-chan struct{}) {
	var after <-chan time.Time
	if d > 0 {
		t := time.NewTimer(d)
		defer t.Stop()
		after = t.C
	}
	select {
	case <-ctx.Done():
	case <-wake:
	case <-after:
	}
}

// next is what to send, and how long to wait before sending it.
func (r *Route) next() ([]buffer.Message, time.Duration, error) {
	batch, err := r.queue.Peek(0, r.settings.BatchSize)
	if err != nil || len(batch) == 0 || len(batch) >= r.settings.BatchSize {
		return batch, 0, err
	}
	interval := time.Duration(r.settings.IntervalMs) * time.Millisecond
	// A clock set back would make a message wait for as long as it was moved.
	return batch, min(interval-time.Since(batch[0].Enqueued), interval), nil
}

// attempt is what became of one go at the messages at the head of the queue.
type attempt struct {
	accepted bool
	refused  []buffer.Message
	why      error    // of the first refusal
	after    []uint64 // accepted after a refusal, and still in the queue
}

// deliver sends a batch, and takes out of the queue what the destination
// accepted.
//
// A destination that refuses a batch may be right about one message in it, or
// may be refusing everything because its address or its setup is wrong. Only
// one that accepts another message from the same attempt, and then refuses this
// one again, is believed about it: it is set aside, and the rest go on. Until
// then the route waits and says why, however long that takes.
func (r *Route) deliver(ctx context.Context, batch []buffer.Message) error {
	var a attempt
	err := r.try(ctx, batch, &a)

	// With a small batch there may be nothing in it to compare with.
	for seen := len(batch); err == nil && !a.accepted && len(a.refused) > 0 && seen < comparison; {
		more, peekErr := r.queue.Peek(batch[len(batch)-1].Key, min(r.settings.BatchSize, comparison-seen))
		if peekErr != nil {
			return peekErr
		}
		if len(more) == 0 {
			break
		}
		batch, seen = more, seen+len(more)
		err = r.try(ctx, more, &a)
	}

	// Many bad ones in a row say nothing yet about what comes behind them.
	if err == nil && !a.accepted && len(a.refused) >= comparison {
		a.accepted, err = r.acceptsLater(ctx, a.refused[len(a.refused)-1].Key)
	}
	if err != nil {
		return err
	}
	if !a.accepted {
		return a.why
	}
	// Asked once more, because the destination may have been put right in the
	// middle of this attempt. If so, what came after goes again as well: what a
	// destination gets twice does no harm, and an old value that comes last
	// would stay.
	for _, m := range a.refused {
		err := r.send(ctx, []buffer.Message{m})
		var refused Refused
		if err == nil {
			return r.ack([]uint64{m.Key})
		}
		if !errors.As(err, &refused) {
			return err
		}
		slog.Warn("a destination refused a message, which is set aside",
			"route", r.settings.Key, "topic", m.Topic, "error", err)
		if err := r.queue.SetAside([]uint64{m.Key}); err != nil {
			return fmt.Errorf("the queue on disk: %w", err)
		}
	}
	return r.ack(a.after)
}

// acceptsLater tries a few messages from among those that wait behind key, and
// says whether the destination accepted one. They stay in the queue, and go
// again in their turn: an older value may not come after a newer one.
func (r *Route) acceptsLater(ctx context.Context, key uint64) (bool, error) {
	waiting, err := r.queue.Peek(key, lookAhead)
	if err != nil {
		return false, err
	}
	tries := min(comparison, len(waiting))
	for i := 1; i <= tries; i++ {
		err := r.send(ctx, waiting[i*len(waiting)/tries-1:][:1])
		var refused Refused
		if err == nil {
			return true, nil
		}
		if !errors.As(err, &refused) {
			return false, err
		}
	}
	return false, nil
}

func (r *Route) ack(keys []uint64) error {
	if err := r.queue.Ack(keys); err != nil {
		return fmt.Errorf("the queue on disk: %w", err)
	}
	return nil
}

// try sends messages in order, halving a refused batch until the refused
// messages stand alone. The error it returns is never a refusal.
func (r *Route) try(ctx context.Context, batch []buffer.Message, a *attempt) error {
	if !a.accepted && len(a.refused) >= comparison {
		return nil // it refuses everything; do not ask about the rest
	}
	err := r.send(ctx, batch)
	var refused Refused
	switch {
	case err == nil:
		a.accepted = true
		keys := make([]uint64, len(batch))
		for i, m := range batch {
			keys[i] = m.Key
		}
		if len(a.refused) > 0 {
			a.after = append(a.after, keys...)
			return nil
		}
		return r.ack(keys)
	case !errors.As(err, &refused):
		return err
	case len(batch) == 1:
		if a.why == nil {
			a.why = refused.Err
		}
		a.refused = append(a.refused, batch[0])
		return nil
	}
	half := len(batch) / 2
	if err := r.try(ctx, batch[:half], a); err != nil {
		return err
	}
	return r.try(ctx, batch[half:], a)
}

func (r *Route) send(ctx context.Context, batch []buffer.Message) error {
	messages := make([]Message, len(batch))
	for i, m := range batch {
		messages[i] = Message{Topic: m.Topic, Payload: m.Payload}
	}
	ctx, cancel := context.WithTimeout(ctx, sendLimit)
	defer cancel()
	if err := r.to.Send(ctx, messages); err != nil {
		return err
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	r.deliveredAt = time.Now()
	return nil
}

// outcome remembers how the last attempt went, for health.
func (r *Route) outcome(err error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if err == nil {
		if !r.failingSince.IsZero() {
			slog.Info("a route delivers again", "route", r.settings.Key)
		}
		r.failingSince, r.reason = time.Time{}, ""
		return
	}
	reason := Reason(err)
	if r.failingSince.IsZero() {
		r.failingSince = time.Now()
	}
	if reason != r.reason {
		slog.Warn("a route does not deliver", "route", r.settings.Key, "error", reason)
	}
	r.reason = reason
}

// Reason is an error as it is published: one line, and no longer than the
// schemas allow.
func Reason(err error) string {
	reason := strings.Join(strings.Fields(err.Error()), " ")
	if long := []rune(reason); len(long) > longestReason {
		reason = string(long[:longestReason])
	}
	return reason
}

// Health is what is published about the route.
func (r *Route) Health() contracts.RouteHealth {
	stats := r.queue.Stats()
	h := contracts.RouteHealth{Waiting: stats.Depth, SetAside: int(stats.SetAside), Dropped: int(stats.Dropped)}
	if oldest, err := r.queue.Peek(0, 1); err == nil && len(oldest) == 1 {
		h.Oldest = &oldest[0].Enqueued
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if !r.deliveredAt.IsZero() {
		at := r.deliveredAt.UTC()
		h.DeliveredAt = &at
	}
	if !r.failingSince.IsZero() {
		since, reason := r.failingSince.UTC(), r.reason
		h.FailingSince, h.Error = &since, &reason
	}
	return h
}
