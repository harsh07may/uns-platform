package publish

import (
	"context"
	"errors"
	"hash/fnv"
	"sync"
)

// Pool spreads publishing across several MQTT connections.
//
// One connection is not enough to meet the replay target. Publishing on a
// single connection and waiting for each PUBACK is round-trip bound, which
// measures at about 2,200 messages a second against a local broker, well short
// of the 12,000 needed to drain an hour of backlog in five minutes. Issuing
// many concurrent publishes on one connection is not the answer either: beyond
// a handful in flight the paho client stops answering and the connection has to
// be rebuilt.
//
// So each connection carries at most one publish at a time, and throughput
// comes from having several. A topic is always routed to the same connection,
// which is what keeps a tag's messages in order: two samples of one tag are
// never in flight on different connections, where they could overtake each
// other.
type Pool struct {
	clients []Client
	locks   []sync.Mutex
}

// NewPool routes across the given clients. At least one is required.
func NewPool(clients ...Client) (*Pool, error) {
	if len(clients) == 0 {
		return nil, errors.New("publish: a pool needs at least one client")
	}
	for i, c := range clients {
		if c == nil {
			return nil, errors.New("publish: pool client " + string(rune('0'+i)) + " is nil")
		}
	}
	return &Pool{clients: clients, locks: make([]sync.Mutex, len(clients))}, nil
}

// Size is how many connections the pool holds, which is also the most useful
// value for the publisher's inflight limit: more slots than connections would
// only queue behind the per-connection lock.
func (p *Pool) Size() int {
	return len(p.clients)
}

// Publish sends on the connection this topic is routed to, waiting for any
// publish already on that connection to finish first.
func (p *Pool) Publish(ctx context.Context, topic string, payload []byte, retain bool) error {
	i := p.indexFor(topic)
	p.locks[i].Lock()
	defer p.locks[i].Unlock()
	return p.clients[i].Publish(ctx, topic, payload, retain)
}

// indexFor is a stable hash of the topic, so a tag keeps its connection for
// the life of the process.
func (p *Pool) indexFor(topic string) int {
	h := fnv.New32a()
	_, _ = h.Write([]byte(topic))
	return int(h.Sum32() % uint32(len(p.clients)))
}
