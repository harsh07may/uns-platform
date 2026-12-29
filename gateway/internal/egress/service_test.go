package egress

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/mqtt"
)

// tree is our broker, as far as the service can tell.
type tree struct {
	mu   sync.Mutex
	said []string
	id   int
	fail error
}

func (b *tree) Subscribe(_ context.Context, id int, current bool) error {
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.fail != nil {
		return b.fail
	}
	b.id = id
	b.said = append(b.said, map[bool]string{true: "with current values", false: "without"}[current])
	return nil
}

func (b *tree) Unsubscribe(context.Context) error {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.said = append(b.said, "nothing")
	return b.fail
}

func (b *tree) asked() []string {
	b.mu.Lock()
	defer b.mu.Unlock()
	return slices.Clone(b.said)
}

// plant is a service with a broker to follow and destinations to look into.
type plant struct {
	*Service
	*tree
	t    *testing.T
	dir  string
	mu   sync.Mutex
	dest map[string]*other // by destination key
	stop func()
}

func newPlant(t *testing.T, dir string) *plant {
	p := &plant{tree: &tree{}, t: t, dir: dir, dest: map[string]*other{}}
	p.Service = New(dir, func(d contracts.Destination, _ contracts.RouteFormat) (Destination, error) {
		if d.Key == "broken" {
			return nil, errors.New("the stored password was made with another key")
		}
		return p.at(d.Key), nil
	})
	p.Service.retry = 5 * time.Millisecond
	return p
}

func (p *plant) at(dest string) *other {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.dest[dest] == nil {
		p.dest[dest] = &other{}
	}
	return p.dest[dest]
}

// start follows the broker, which has or has not kept the session.
func (p *plant) start(session bool) {
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { p.Service.Run(ctx, p.tree); close(done) }()
	p.stop = sync.OnceFunc(func() { cancel(); <-done; p.Service.Close() })
	p.t.Cleanup(p.stop)
	p.Connected(session)
}

func (p *plant) subscribed(want ...string) {
	p.t.Helper()
	eventually(p.t, fmt.Sprintf("subscribed %v", want), func() bool { return len(p.asked()) >= len(want) })
	time.Sleep(20 * time.Millisecond)
	if got := p.asked(); !slices.Equal(got, want) {
		p.t.Fatalf("subscribed %v, want %v", got, want)
	}
}

func (p *plant) send(topic string, acked func()) { p.deliver(topic, false, p.current(), acked) }

func (p *plant) current() int {
	p.tree.mu.Lock()
	defer p.tree.mu.Unlock()
	return p.tree.id
}

func (p *plant) deliver(topic string, retained bool, id int, acked func()) {
	if acked == nil {
		acked = func() {}
	}
	p.Take(mqtt.Delivery{Topic: topic, Payload: []byte(envelope), Retained: retained, Subscription: id, Ack: acked})
}

type line struct {
	key, dest, filter string
	off               bool
}

func routes(revision int, lines ...line) *contracts.EgressConfig {
	c := &contracts.EgressConfig{Revision: revision}
	seen := map[string]bool{}
	for _, l := range lines {
		if !seen[l.dest] {
			seen[l.dest] = true
			c.Destinations = append(c.Destinations, contracts.Destination{Key: l.dest, Kind: contracts.DestinationKindWebhook,
				Webhook: &contracts.WebhookDestination{Url: "https://" + l.dest}})
		}
		c.Routes = append(c.Routes, contracts.Route{Key: l.key, Destination: l.dest, Filter: l.filter,
			Format: contracts.RouteFormatFlat, BatchSize: 1, IntervalMs: 0, Enabled: !l.off})
	}
	return c
}

func (p *plant) apply(c *contracts.EgressConfig) {
	p.t.Helper()
	if err := p.Service.Apply(c); err != nil {
		p.t.Fatal(err)
	}
}

func (p *plant) health() contracts.Health {
	p.t.Helper()
	b, err := p.Service.Health()
	if err != nil {
		p.t.Fatal(err)
	}
	if err := contracts.ValidateBytes("health", b); err != nil {
		p.t.Fatalf("%v\n%s", err, b)
	}
	var h contracts.Health
	if err := json.Unmarshal(b, &h); err != nil {
		p.t.Fatal(err)
	}
	return h
}

func TestAMessageIsAcknowledgedOnceItIsOnDisk(t *testing.T) {
	p := newPlant(t, t.TempDir())
	p.at("d1").set(down)
	p.at("d2").set(down)
	p.apply(routes(1, line{"r1", "d1", "plant-1/#", false}, line{"r2", "d2", "plant-1/a", false}))
	p.start(false)
	p.subscribed("with current values")
	waiting := make(chan map[string]contracts.RouteHealth, 1)
	p.send("plant-1/a", func() { waiting <- p.health().Routes })
	select {
	case at := <-waiting:
		if at["r1"].Waiting != 1 || at["r2"].Waiting != 1 {
			t.Errorf("acknowledged with %+v on disk", at)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("never acknowledged")
	}
	// What no route wants is not kept at the broker either.
	unwanted := make(chan bool, 1)
	p.send("plant-1/a/events/b", func() { unwanted <- true })
	select {
	case <-unwanted:
	case <-time.After(5 * time.Second):
		t.Error("a message no route wants is never acknowledged")
	}
}

func TestAFullDiskStopsAcknowledging(t *testing.T) {
	p := newPlant(t, t.TempDir())
	p.apply(routes(1, line{"r1", "d1", "plant-1/#", false}, line{"r2", "d2", "plant-1/#", false}))
	p.start(false)
	p.subscribed("with current values")
	var mu sync.Mutex
	full := true
	p.Service.put = func(r *Route, m []Message) error {
		mu.Lock()
		defer mu.Unlock()
		if full && r.settings.Key == "r2" {
			return errors.New("no space left on device")
		}
		return r.Put(m)
	}
	acked := make(chan bool, 1)
	p.send("plant-1/a", func() { acked <- true })
	arrives(t, p.at("d1"), []string{"plant-1/a"}) // the other route goes on, and gets it once
	select {
	case <-acked:
		t.Fatal("acknowledged with a route that could not store it")
	case <-time.After(50 * time.Millisecond):
	}
	mu.Lock()
	full = false
	mu.Unlock()
	<-acked
	arrives(t, p.at("d2"), []string{"plant-1/a"})
	arrives(t, p.at("d1"), []string{"plant-1/a"})
}

func TestTwoOverlappingRoutesEachGetOne(t *testing.T) {
	p := newPlant(t, t.TempDir())
	p.apply(routes(1, line{"r1", "d1", "plant-1/#", false}, line{"r2", "d2", "plant-1/hall/#", false}))
	p.start(false)
	p.subscribed("with current values")
	p.send("plant-1/hall/a", nil)
	p.send("plant-1/yard/a", nil)
	arrives(t, p.at("d1"), []string{"plant-1/hall/a", "plant-1/yard/a"})
	arrives(t, p.at("d2"), []string{"plant-1/hall/a"})
}

func TestANewRouteGetsCurrentValuesAndTheOthersDoNotAgain(t *testing.T) {
	p := newPlant(t, t.TempDir())
	p.apply(routes(1, line{"r1", "d1", "plant-1/#", false}))
	p.start(true) // the broker kept the session, and the route is new all the same
	p.subscribed("with current values")
	first := p.current()
	p.deliver("plant-1/a", true, first, nil)
	arrives(t, p.at("d1"), []string{"plant-1/a"})

	p.apply(routes(2, line{"r1", "d1", "plant-1/#", false}, line{"r2", "d2", "plant-1/#", false}))
	p.subscribed("with current values", "with current values")
	// The first route's current values are still coming when the second's begin.
	p.deliver("plant-1/b", true, first, nil)
	p.deliver("plant-1/a", true, p.current(), nil)
	p.deliver("plant-1/b", true, p.current(), nil)
	p.send("plant-1/a", nil)
	arrives(t, p.at("d1"), []string{"plant-1/a", "plant-1/b", "plant-1/a"})
	arrives(t, p.at("d2"), []string{"plant-1/a", "plant-1/b", "plant-1/a"})

	// Nothing about where or what changed: nobody starts again.
	c := routes(3, line{"r1", "d1", "plant-1/#", false}, line{"r2", "d2", "plant-1/#", false})
	c.Routes[0].BatchSize = 2
	p.apply(c)
	p.subscribed("with current values", "with current values")
}

func TestWhatMakesARouteStartWithCurrentValuesAgain(t *testing.T) {
	was := line{"r1", "d1", "plant-1/hall/#", false}
	for name, now := range map[string]line{
		"another part of the tree": {"r1", "d1", "plant-1/#", false},
		"another destination":      {"r1", "d2", "plant-1/hall/#", false},
	} {
		t.Run(name, func(t *testing.T) {
			p := newPlant(t, t.TempDir())
			p.apply(routes(1, was))
			p.start(false)
			p.subscribed("with current values")
			p.apply(routes(2, now))
			p.subscribed("with current values", "with current values")
		})
	}
	t.Run("turned off and on", func(t *testing.T) {
		p := newPlant(t, t.TempDir())
		p.apply(routes(1, was))
		p.start(false)
		p.subscribed("with current values")
		off := was
		off.off = true
		p.apply(routes(2, off))
		p.subscribed("with current values", "nothing") // nobody listens, so nothing is kept for us
		p.apply(routes(3, was))
		p.subscribed("with current values", "nothing", "with current values")
	})
	t.Run("an address put right", func(t *testing.T) {
		p := newPlant(t, t.TempDir())
		p.apply(routes(1, was))
		p.start(false)
		p.subscribed("with current values")
		c := routes(2, was)
		c.Destinations[0].Webhook.Url = "https://d1/right"
		p.apply(c)
		p.subscribed("with current values", "with current values")
	})
}

func TestALostSessionGivesEveryRouteTheCurrentValues(t *testing.T) {
	p := newPlant(t, t.TempDir())
	p.apply(routes(1, line{"r1", "d1", "plant-1/#", false}, line{"r2", "d2", "plant-1/#", false}))
	p.start(false)
	p.subscribed("with current values")
	p.send("plant-1/a", nil)
	arrives(t, p.at("d1"), []string{"plant-1/a"})
	p.Connected(true)
	p.subscribed("with current values", "without")
	p.Connected(false)
	p.subscribed("with current values", "without", "with current values")
	p.deliver("plant-1/b", true, p.current(), nil)
	arrives(t, p.at("d1"), []string{"plant-1/a", "plant-1/b"})
	arrives(t, p.at("d2"), []string{"plant-1/a", "plant-1/b"})
}

// A restart in the middle of the current values must not leave a route with
// half of them for good.
func TestCurrentValuesInterruptedByARestartAreAskedForAgain(t *testing.T) {
	dir := t.TempDir()
	c := routes(1, line{"r1", "d1", "plant-1/#", false})
	p := newPlant(t, dir)
	p.apply(c)
	p.start(false)
	p.subscribed("with current values")
	p.deliver("plant-1/a", true, p.current(), nil)
	arrives(t, p.at("d1"), []string{"plant-1/a"})
	p.stop()

	p = newPlant(t, dir)
	p.apply(c)
	p.start(true)
	p.subscribed("with current values")
	p.send("plant-1/a", nil) // the first change since: every current value has come
	arrives(t, p.at("d1"), []string{"plant-1/a"})
	p.stop()

	p = newPlant(t, dir)
	p.apply(c)
	p.start(true)
	p.subscribed("without")
}

// Review Focus 1.
func TestMessagesBeforeTheConfigurationGoToTheRoutesOfTheLastOne(t *testing.T) {
	dir := t.TempDir()
	document := Document(dir, "plant-1")
	b, err := json.Marshal(routes(4, line{"r1", "d1", "plant-1/#", false}))
	if err != nil {
		t.Fatal(err)
	}
	p := newPlant(t, dir)
	if _, report := document.Handle(b, nil, p.Service.Apply); report.Status != contracts.ConfigReportedStatusApplied {
		t.Fatalf("%+v", report)
	}
	p.stop = nil
	p.Service.Close()

	p = newPlant(t, dir)
	last, err := document.Load()
	if err != nil || last == nil {
		t.Fatalf("%v %v", last, err)
	}
	p.apply(last)
	p.start(true)
	p.send("plant-1/a", nil)
	arrives(t, p.at("d1"), []string{"plant-1/a"})
}

// Without a configuration there is nothing to say which messages matter, and
// the broker still has them.
func TestNothingIsAcknowledgedBeforeTheFirstConfiguration(t *testing.T) {
	for _, session := range []bool{true, false} {
		p := newPlant(t, t.TempDir())
		p.start(session)
		var acked atomic.Bool
		p.send("plant-1/a", func() { acked.Store(true) })
		time.Sleep(30 * time.Millisecond)
		if acked.Load() || len(p.asked()) != 0 {
			t.Fatalf("acknowledged %v, asked the broker for %v", acked.Load(), p.asked())
		}
		p.apply(routes(1, line{"r1", "d1", "plant-1/#", false}))
		arrives(t, p.at("d1"), []string{"plant-1/a"})
		eventually(t, "acknowledged", acked.Load)
	}
}

func TestADeletedRoutesQueueGoesAndAnOffOnesStays(t *testing.T) {
	dir := t.TempDir()
	p := newPlant(t, dir)
	p.at("d1").set(down)
	p.apply(routes(1, line{"r1", "d1", "plant-1/#", false}, line{"r2", "d1", "plant-1/#", false}))
	p.start(false)
	p.subscribed("with current values")
	p.send("plant-1/a", nil)
	eventually(t, "both wait", func() bool { h := p.health().Routes; return h["r1"].Waiting == 1 && h["r2"].Waiting == 1 })
	p.apply(routes(2, line{"r1", "d1", "plant-1/#", true}))
	h := p.health()
	if len(h.Routes) != 1 || h.Routes["r1"].Waiting != 1 || *h.ConfigRevision != 2 {
		t.Errorf("health: %+v", h)
	}
	left, _ := filepath.Glob(filepath.Join(dir, "*r2*"))
	if len(left) != 0 {
		t.Errorf("r2 left %v", left)
	}
	p.send("plant-1/b", nil)
	time.Sleep(30 * time.Millisecond)
	if h := p.health().Routes["r1"]; h.Waiting != 1 {
		t.Errorf("an off route took a message: %+v", h)
	}
}

// One password that cannot be opened is one route's trouble.
func TestADestinationThatCannotBeOpenedIsItsOwnRoutesTrouble(t *testing.T) {
	p := newPlant(t, t.TempDir())
	p.apply(routes(1, line{"r1", "broken", "plant-1/#", false}, line{"r2", "d2", "plant-1/#", false}))
	p.start(false)
	p.subscribed("with current values")
	p.send("plant-1/a", nil)
	arrives(t, p.at("d2"), []string{"plant-1/a"})
	eventually(t, "r1 says why", func() bool {
		h := p.health().Routes["r1"]
		return h.Waiting == 1 && h.Error != nil && *h.Error == "the stored password was made with another key"
	})
}

func TestAConfigurationThatCannotRunChangesNothing(t *testing.T) {
	dir := t.TempDir()
	p := newPlant(t, dir)
	p.apply(routes(1, line{"r1", "d1", "plant-1/#", false}))
	p.start(false)
	p.subscribed("with current values")
	// The third route's queue cannot be made.
	if err := os.MkdirAll(filepath.Join(dir, "r3.db", "x"), 0o700); err != nil {
		t.Fatal(err)
	}
	err := p.Service.Apply(routes(2, line{"r2", "d2", "plant-1/#", false}, line{"r3", "d3", "plant-1/#", false}))
	if err == nil {
		t.Fatal("applied")
	}
	if h := p.health(); *h.ConfigRevision != 1 || len(h.Routes) != 1 {
		t.Errorf("health: %+v", h)
	}
	if _, err := os.Stat(filepath.Join(dir, "r2.db")); err == nil {
		t.Error("it left a queue behind")
	}
	p.send("plant-1/a", nil)
	arrives(t, p.at("d1"), []string{"plant-1/a"})
}

func TestARefusedSubscriptionIsTriedAgain(t *testing.T) {
	p := newPlant(t, t.TempDir())
	p.tree.fail = errors.New("not authorized")
	p.apply(routes(1, line{"r1", "d1", "plant-1/#", false}))
	p.start(false)
	time.Sleep(20 * time.Millisecond)
	p.tree.mu.Lock()
	p.tree.fail = nil
	p.tree.mu.Unlock()
	p.subscribed("with current values")
	p.deliver("plant-1/a", true, p.current(), nil)
	arrives(t, p.at("d1"), []string{"plant-1/a"})
}

func TestWhatIsSaidBeforeTheNextReportIsDue(t *testing.T) {
	p := newPlant(t, t.TempDir())
	p.apply(routes(1, line{"r1", "d1", "plant-1/#", false}))
	p.start(false)
	p.subscribed("with current values")
	calm := p.Service.State()
	p.send("plant-1/a", nil)
	arrives(t, p.at("d1"), []string{"plant-1/a"})
	if p.Service.State() != calm {
		t.Error("every message would be announced")
	}
	p.at("d1").set(down)
	p.send("plant-1/b", nil)
	eventually(t, "a failure is announced", func() bool { return p.Service.State() != calm })
	p.at("d1").set(nil)
	eventually(t, "its end too", func() bool { return p.Service.State() == calm })
}
