package publish

import (
	"context"
	"fmt"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// countingClient records every topic it is asked to publish and how many
// publishes it had in flight at once.
type countingClient struct {
	mu       sync.Mutex
	topics   []string
	inflight int32
	peak     int32
	hold     time.Duration
}

func (c *countingClient) Publish(ctx context.Context, topic string, _ []byte, _ bool) error {
	n := atomic.AddInt32(&c.inflight, 1)
	for {
		peak := atomic.LoadInt32(&c.peak)
		if n <= peak || atomic.CompareAndSwapInt32(&c.peak, peak, n) {
			break
		}
	}
	defer atomic.AddInt32(&c.inflight, -1)

	c.mu.Lock()
	c.topics = append(c.topics, topic)
	c.mu.Unlock()

	if c.hold > 0 {
		select {
		case <-time.After(c.hold):
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	return nil
}

func (c *countingClient) count() int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return len(c.topics)
}

func TestPoolNeedsAtLeastOneClient(t *testing.T) {
	if _, err := NewPool(); err == nil {
		t.Error("a pool with no clients must be refused")
	}
}

// A tag must always take the same connection. If it did not, two samples of
// one tag could be in flight on different connections and overtake each other.
func TestPoolRoutesATopicToOneConnection(t *testing.T) {
	clients := []Client{&countingClient{}, &countingClient{}, &countingClient{}, &countingClient{}}
	p, err := NewPool(clients...)
	if err != nil {
		t.Fatalf("NewPool: %v", err)
	}

	for _, topic := range []string{
		"raw/gw1/plc1/a", "raw/gw1/plc1/b", "raw/gw1/plc1/c",
		"raw/gw1/plc1/ns%3D2%3Bs%3DTemp",
	} {
		first := p.indexFor(topic)
		for i := 0; i < 50; i++ {
			if got := p.indexFor(topic); got != first {
				t.Fatalf("%s routed to %d then %d", topic, first, got)
			}
		}
	}
}

// The point of the pool is to use every connection, so the hash must not pile
// everything onto one.
func TestPoolSpreadsAcrossConnections(t *testing.T) {
	const connections = 8
	clients := make([]Client, connections)
	counters := make([]*countingClient, connections)
	for i := range clients {
		counters[i] = &countingClient{}
		clients[i] = counters[i]
	}
	p, err := NewPool(clients...)
	if err != nil {
		t.Fatalf("NewPool: %v", err)
	}
	if p.Size() != connections {
		t.Errorf("Size() = %d, want %d", p.Size(), connections)
	}

	const topics = 800
	for i := 0; i < topics; i++ {
		topic := fmt.Sprintf("raw/gw1/plc1/tag%04d", i)
		if err := p.Publish(context.Background(), topic, []byte(`{}`), true); err != nil {
			t.Fatalf("Publish: %v", err)
		}
	}

	// An even split is 100 each. Allow a wide band -- this is a hash, not a
	// round robin -- but every connection must carry real traffic.
	for i, c := range counters {
		got := c.count()
		if got < topics/connections/3 {
			t.Errorf("connection %d carried only %d of %d topics", i, got, topics)
		}
	}
}

// Each connection carries one publish at a time. More than that is what makes
// the paho client stop answering, which is the reason the pool exists.
func TestPoolKeepsOnePublishPerConnection(t *testing.T) {
	const connections = 4
	clients := make([]Client, connections)
	counters := make([]*countingClient, connections)
	for i := range clients {
		counters[i] = &countingClient{hold: 20 * time.Millisecond}
		clients[i] = counters[i]
	}
	p, err := NewPool(clients...)
	if err != nil {
		t.Fatalf("NewPool: %v", err)
	}

	var wg sync.WaitGroup
	for i := 0; i < 200; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			topic := fmt.Sprintf("raw/gw1/plc1/tag%03d", i)
			_ = p.Publish(context.Background(), topic, []byte(`{}`), true)
		}(i)
	}
	wg.Wait()

	for i, c := range counters {
		if peak := atomic.LoadInt32(&c.peak); peak > 1 {
			t.Errorf("connection %d saw %d concurrent publishes, want at most 1", i, peak)
		}
	}
}

// A pool of one behaves exactly like the single client it wraps, which is what
// a gateway configured with one connection should get.
func TestPoolOfOnePassesEverythingThrough(t *testing.T) {
	c := &countingClient{}
	p, err := NewPool(c)
	if err != nil {
		t.Fatalf("NewPool: %v", err)
	}
	for i := 0; i < 10; i++ {
		if err := p.Publish(context.Background(),
			fmt.Sprintf("raw/gw1/plc1/tag%d", i), []byte(`{}`), true); err != nil {
			t.Fatalf("Publish: %v", err)
		}
	}
	if got := c.count(); got != 10 {
		t.Errorf("the single client received %d publishes, want 10", got)
	}
}
