package publish

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"sync"
	"testing"
	"time"

	"uns/gateway/internal/buffer"
	"uns/gateway/internal/health"
)

// fakeClient records what was published and lets a test control when each
// PUBACK arrives, which is what the acknowledgement rules turn on.
type fakeClient struct {
	mu        sync.Mutex
	published []string // topics, in the order Publish was entered
	// sent holds (topic, payload) in the same order. Payloads matter: while
	// every message carried an identical body, no test here could tell one
	// message of a tag from another, so neither order nor duplication was
	// observable.
	sent     []sentMessage
	inflight int
	maxSeen  int

	// gate, when non-nil, holds every Publish until it is closed.
	gate chan struct{}
	// failUntil makes the first n calls fail, to drive the resume path.
	failUntil int
	calls     int
}

func (f *fakeClient) Publish(ctx context.Context, topic string, payload []byte, retain bool) error {
	f.mu.Lock()
	f.calls++
	shouldFail := f.calls <= f.failUntil
	f.published = append(f.published, topic)
	f.sent = append(f.sent, sentMessage{topic: topic, payload: string(payload)})
	f.inflight++
	if f.inflight > f.maxSeen {
		f.maxSeen = f.inflight
	}
	gate := f.gate
	f.mu.Unlock()

	defer func() {
		f.mu.Lock()
		f.inflight--
		f.mu.Unlock()
	}()

	if gate != nil {
		select {
		case <-gate:
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	if shouldFail {
		return errors.New("broker refused")
	}
	return nil
}

type sentMessage struct {
	topic   string
	payload string
}

func (f *fakeClient) messages() []sentMessage {
	f.mu.Lock()
	defer f.mu.Unlock()
	return append([]sentMessage(nil), f.sent...)
}

func (f *fakeClient) topics() []string {
	f.mu.Lock()
	defer f.mu.Unlock()
	return append([]string(nil), f.published...)
}

func (f *fakeClient) peakInflight() int {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.maxSeen
}

func openBuffer(t *testing.T) *buffer.Buffer {
	t.Helper()
	b, err := buffer.Open(filepath.Join(t.TempDir(), "buffer.db"), 64<<20)
	if err != nil {
		t.Fatalf("open buffer: %v", err)
	}
	t.Cleanup(func() { _ = b.Close() })
	return b
}

// fill appends n messages spread over `topics` distinct topics.
func fill(t *testing.T, b *buffer.Buffer, n, topics int) {
	t.Helper()
	items := make([]buffer.Item, 0, n)
	for i := 0; i < n; i++ {
		topic := fmt.Sprintf("raw/gw1/plc1/tag%02d", i%topics)
		items = append(items, buffer.Item{
			SourceID: "plc1",
			Topic:    topic,
			Enqueued: time.Now().UTC(),
			// The sequence number goes in the payload so a test can tell
			// one message of a tag from another. With a constant body,
			// counting was the only thing a test could do.
			Encode: func(seq uint64) ([]byte, error) {
				return []byte(fmt.Sprintf(`{"value":%d}`, seq)), nil
			},
		})
	}
	if err := b.Append(items); err != nil {
		t.Fatalf("append: %v", err)
	}
}

func runPublisher(t *testing.T, c Client, b *buffer.Buffer, m *health.Metrics, inflight int) context.CancelFunc {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() {
		defer close(done)
		if err := Run(ctx, c, b, m, inflight); err != nil {
			t.Logf("publisher stopped: %v", err)
		}
	}()
	t.Cleanup(func() {
		cancel()
		select {
		case <-done:
		case <-time.After(10 * time.Second):
			t.Error("publisher did not stop within 10 s of cancellation")
		}
	})
	return cancel
}

func waitFor(t *testing.T, timeout time.Duration, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(5 * time.Millisecond)
	}
	t.Fatalf("timed out after %s waiting for %s", timeout, what)
}

// --- tests -----------------------------------------------------------------

func TestPublishesEveryMessageAndDrainsTheBuffer(t *testing.T) {
	b := openBuffer(t)
	fill(t, b, 500, 20)
	c := &fakeClient{}
	m := health.NewMetrics()

	runPublisher(t, c, b, m, 50)

	waitFor(t, 20*time.Second, "the buffer to drain", func() bool {
		return b.Stats().Depth == 0
	})
	if got := len(c.topics()); got != 500 {
		t.Errorf("published %d messages, want 500", got)
	}
	if got := m.Snapshot().Values["published_total"]; got != 500 {
		t.Errorf("published_total = %v, want 500", got)
	}
}

// Messages for one tag must reach the broker in the order they were recorded,
// or a live consumer reading the retained value could settle on an older
// reading than the one it already saw.
func TestPerTopicOrderIsPreserved(t *testing.T) {
	b := openBuffer(t)
	fill(t, b, 2000, 10)
	c := &fakeClient{}

	runPublisher(t, c, b, health.NewMetrics(), 100)
	waitFor(t, 30*time.Second, "the buffer to drain", func() bool {
		return b.Stats().Depth == 0
	})

	// The fill pattern gives tag(i%10) the keys i, i+10, i+20, ..., so within
	// one topic the publish order must match that sequence.
	//
	// Order is asserted on the sequence numbers in the payloads. Counting was
	// all this test used to do, and counting cannot distinguish a reordering
	// from a correct run -- remove the busy map entirely and the old version
	// still passed.
	counts := map[string]int{}
	last := map[string]uint64{}
	for _, m := range c.messages() {
		counts[m.topic]++
		seq := seqOf(t, m.payload)
		if previous, seen := last[m.topic]; seen && seq <= previous {
			t.Fatalf("%s published sequence %d after %d: per-tag order was not kept",
				m.topic, seq, previous)
		}
		last[m.topic] = seq
	}
	for topic, n := range counts {
		if n != 200 {
			t.Errorf("%s published %d times, want 200: a message was published "+
				"more than once", topic, n)
		}
	}
}

// seqOf reads the sequence number fill put in a payload.
func seqOf(t *testing.T, payload string) uint64 {
	t.Helper()
	var body struct {
		Value uint64 `json:"value"`
	}
	if err := json.Unmarshal([]byte(payload), &body); err != nil {
		t.Fatalf("payload %q is not what fill wrote: %v", payload, err)
	}
	return body.Value
}

// The buffer is the only thing standing between a broker outage and lost data,
// so a message must stay in it until the broker has acknowledged the publish.
//
// This drives the rule directly with a client that never answers.
// TestAcksOnlyAfterPuback in the integration build does the same against a
// real broker with the link stalled.
func TestMessageStaysBufferedUntilPuback(t *testing.T) {
	b := openBuffer(t)
	fill(t, b, 100, 5)
	gate := make(chan struct{})
	c := &fakeClient{gate: gate}

	runPublisher(t, c, b, health.NewMetrics(), 10)

	// With every publish held, the publisher may have sent but must not have
	// acked: depth stays at what was appended.
	waitFor(t, 5*time.Second, "the publisher to start sending", func() bool {
		return len(c.topics()) > 0
	})
	time.Sleep(200 * time.Millisecond)
	if got := b.Stats().Depth; got != 100 {
		t.Errorf("depth %d while no PUBACK has arrived, want 100", got)
	}

	close(gate)
	waitFor(t, 20*time.Second, "the buffer to drain once PUBACKs arrive", func() bool {
		return b.Stats().Depth == 0
	})
}

// A publish that fails must leave its message in the buffer and be retried,
// rather than being dropped or blocking everything behind it forever.
func TestFailedPublishIsRetried(t *testing.T) {
	b := openBuffer(t)
	fill(t, b, 20, 4)
	c := &fakeClient{failUntil: 20}

	runPublisher(t, c, b, health.NewMetrics(), 5)

	// The first twenty attempts fail, so nothing drains yet.
	waitFor(t, 10*time.Second, "the first attempts to fail", func() bool {
		return len(c.topics()) >= 20
	})
	if got := b.Stats().Depth; got == 0 {
		t.Fatal("the buffer drained even though every publish failed")
	}

	// Later attempts succeed, and the same messages are retried.
	waitFor(t, 20*time.Second, "the buffer to drain on retry", func() bool {
		return b.Stats().Depth == 0
	})
}

// The inflight limit is what keeps the gateway's memory and the broker's
// receive window bounded while still pipelining.
func TestRespectsInflightLimit(t *testing.T) {
	b := openBuffer(t)
	fill(t, b, 400, 200)
	gate := make(chan struct{})
	c := &fakeClient{gate: gate}
	const limit = 8

	runPublisher(t, c, b, health.NewMetrics(), limit)

	waitFor(t, 5*time.Second, "the inflight window to fill", func() bool {
		return c.peakInflight() >= limit
	})
	time.Sleep(200 * time.Millisecond)
	if got := c.peakInflight(); got > limit {
		t.Errorf("peak inflight %d exceeds the limit %d", got, limit)
	}
	close(gate)
}

// Latency is measured from when the sample was recorded to its PUBACK, so it
// stays meaningful across a restart, when the buffer replays old messages.
func TestLatencyIsMeasuredFromEnqueue(t *testing.T) {
	b := openBuffer(t)

	// A message recorded in the past, as a replay after a restart would be.
	old := time.Now().UTC().Add(-2 * time.Second)
	if err := b.Append([]buffer.Item{{
		SourceID: "plc1",
		Topic:    "raw/gw1/plc1/tag",
		Enqueued: old,
		Encode:   func(uint64) ([]byte, error) { return []byte(`{"value":1}`), nil },
	}}); err != nil {
		t.Fatalf("append: %v", err)
	}

	m := health.NewMetrics()
	runPublisher(t, &fakeClient{}, b, m, 4)
	waitFor(t, 10*time.Second, "the message to drain", func() bool {
		return b.Stats().Depth == 0
	})

	if got := m.Snapshot().Values["publish_latency_p95_ms"]; got < 1500 {
		t.Errorf("p95 latency = %v ms, want at least 1500 given the message was "+
			"recorded two seconds before it was published", got)
	}
}

func TestBufferStatsAreReported(t *testing.T) {
	b := openBuffer(t)
	fill(t, b, 50, 5)
	gate := make(chan struct{})

	m := health.NewMetrics()
	runPublisher(t, &fakeClient{gate: gate}, b, m, 4)

	waitFor(t, 5*time.Second, "buffer depth to be reported", func() bool {
		return m.Snapshot().Values["buffer_depth"] > 0
	})
	close(gate)
}

// The depth the gateway reports is what the modelling engine reads as "still
// draining": while it is non-zero the engine holds back every window of the
// models this gateway feeds. It was refreshed when the dispatcher began a pass
// and when samples were appended, and not when acknowledged messages were
// removed. The dispatcher then waits up to retryWait (250 ms) before its next
// pass, so after each message the reported depth stayed at 1 for a quarter of a
// second although the buffer was empty. The report goes out on a ten-second
// timer, and a tag that changes every second keeps a fixed phase against it: a
// gateway that started with the two aligned reported a non-zero depth in every
// message for as long as it ran, and the engine, believing it, never closed or
// reopened a window again. About one run in four of the late-data drill.
func TestReportedDepthFollowsRemovalWithoutWaitingForTheNextPass(t *testing.T) {
	b := openBuffer(t)
	m := health.NewMetrics()
	runPublisher(t, &fakeClient{}, b, m, 50)

	for round := 0; round < 5; round++ {
		fill(t, b, 1, 1)
		waitFor(t, 5*time.Second, "the message to be published and removed", func() bool {
			return b.Stats().Depth == 0
		})
		// Well under retryWait, so only a refresh on removal can satisfy it.
		deadline := time.Now().Add(120 * time.Millisecond)
		for m.Snapshot().Values["buffer_depth"] != 0 {
			if time.Now().After(deadline) {
				t.Fatalf("round %d: the buffer is empty but buffer_depth is still reported as %v "+
					"120 ms later", round, m.Snapshot().Values["buffer_depth"])
			}
			time.Sleep(2 * time.Millisecond)
		}
	}
}

func TestRunStopsOnContextCancel(t *testing.T) {
	b := openBuffer(t)
	fill(t, b, 10, 2)

	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- Run(ctx, &fakeClient{}, b, health.NewMetrics(), 4) }()

	cancel()
	select {
	case err := <-done:
		if err != nil && !errors.Is(err, context.Canceled) {
			t.Errorf("Run returned %v, want nil or context.Canceled", err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("Run did not return within 10 s of cancellation")
	}
}

// The delivered set is pruned against what a listing actually covered, never
// against what has left the buffer.
//
// This is the invariant behind a 1-in-10 failure of
// TestPerTopicOrderIsPreserved ("tag09 published sequence 50 after 430").
// dispatch walks a listing taken in one earlier bbolt transaction; the acker's
// 20 ms flush lands in the middle of that walk. While the guard was cleared at
// removal time, a key delivered earlier and retired before the walk reached it
// passed claim and was published a second time -- and raw topics are retained,
// so the broker's retained value for that tag went backwards.
func TestDeliveredKeysSurviveRemovalAndArePrunedByListing(t *testing.T) {
	d := newDeliveredSet()
	for _, key := range []uint64{1, 5, 100, 4000} {
		d.record(key)
	}

	// Below the threshold nothing is pruned: correctness never depends on
	// pruning, so the cheap path keeps every key.
	d.pruneOutside(50, 200)
	for _, key := range []uint64{1, 5, 100, 4000} {
		if !d.has(key) {
			t.Fatalf("key %d was forgotten before the set was worth pruning", key)
		}
	}

	// Once it is worth pruning, only keys the listing could still hand out
	// are kept.
	for key := uint64(10_000); key < 10_000+peekBatch+1; key++ {
		d.record(key)
	}
	d.pruneOutside(50, 200)

	if !d.has(100) {
		t.Error("a delivered key inside the listing's range must be kept, or it " +
			"would be claimed and published a second time")
	}
	for _, key := range []uint64{1, 5, 4000, 10_000} {
		if d.has(key) {
			t.Errorf("key %d is outside the listing and should have been pruned", key)
		}
	}
	if d.size() > peekBatch {
		t.Errorf("the set holds %d keys after pruning; it must stay bounded", d.size())
	}
}

// A broker outage must not be reported one line per failed message.
//
// Every publish fails while the broker is away and the dispatcher retries
// continuously across the whole pool, so a line each is unbounded: the
// one-hour outage drill wrote 54 GB into the gateway's container log and
// filled the disk, at which point the gateway could no longer write the
// write-ahead buffer either -- a worse failure than the outage it was
// reporting.
func TestPublishFailuresAreReportedAtMostOncePerInterval(t *testing.T) {
	var f failureLog
	var lines int
	var lastSuppressed int

	report := func() {
		// Count what slog would have emitted by observing the side effect we
		// can see: report only resets its counter when it decides to log.
		before := f.suppressed()
		f.report("raw/gw1/plc1/tag00", 1, errBrokerGone)
		if f.suppressed() <= before {
			lines++
			lastSuppressed = before
		}
	}

	for i := 0; i < 10_000; i++ {
		report()
	}

	if lines != 1 {
		t.Errorf("%d failures logged for 10,000 failed publishes in one interval, want 1", lines)
	}
	if lastSuppressed != 0 {
		t.Errorf("the first report should carry no suppressed count, got %d", lastSuppressed)
	}
	if got := f.suppressed(); got != 9_999 {
		t.Errorf("suppressed count = %d, want 9999: the operator must be told how "+
			"many were swallowed", got)
	}
}

var errBrokerGone = errors.New("broker gone")
