package egress

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"log/slog"
	"maps"
	"os"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"sync"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/health"
	"uns/gateway/mqtt"
)

const (
	// sessionExpiry is how long our broker keeps messages for an egress that
	// is not there. mosquitto.conf allows no more.
	sessionExpiry = 7 * 24 * time.Hour

	// inFlight is how many messages may be here and not on disk yet. The
	// broker sends no more than that, so taking one never has to wait.
	inFlight = 5000

	// group is how many messages are written to disk together at most.
	group = 500
)

// Opener makes the destination that a route sends to.
type Opener func(contracts.Destination, contracts.RouteFormat) (Destination, error)

// Broker is what the service asks of our own broker.
type Broker interface {
	// Subscribe asks for the site under an id that comes back with every
	// message. With current, the current value of every topic comes first.
	Subscribe(ctx context.Context, id int, current bool) error
	Unsubscribe(ctx context.Context) error
}

// Service takes messages in from our broker and gives each route the ones it
// wants.
//
// A message is acknowledged once it is on disk for every route that wants it.
// Until then the broker has it, and sends it again after a lost connection or
// a restart.
type Service struct {
	dir  string
	open Opener
	// put is Route.Put, except in a test of what a full disk does.
	put   func(*Route, []Message) error
	retry time.Duration

	in  chan mqtt.Delivery
	ask chan struct{} // the subscription may have to change

	// configured is closed by the first configuration. Until then nothing says
	// which messages matter, so they and the subscription stay as the broker
	// has them.
	configured chan struct{}

	mu      sync.Mutex
	running *contracts.EgressConfig
	members map[string]*member
	// lost: the broker had no session for us, and no route has been told yet.
	lost bool

	// connected counts connections, so that an answer about an earlier one is
	// not taken to be about this one. subscription is what the broker holds.
	connected    int
	subscription subscription
	lastID       int
}

type subscription int

const (
	unknown subscription = iota
	subscribed
	unsubscribed
)

// member is a route of the running configuration.
type member struct {
	*Route
	route contracts.Route
	dest  contracts.Destination

	// awaits is the subscription whose current values this route is to get. A
	// new route starts with the current value of each of its topics, because a
	// receiver that starts empty is wrong about each until it next changes.
	//
	// It is over with the first change that comes under that subscription: the
	// broker sends the current values before anything else. A file beside the
	// queue remembers it, so that a restart half way asks again.
	awaits int
}

const (
	nothing  = 0
	nextOnes = -1 // of the next subscription
)

// New prepares a service that keeps its queues in dir.
func New(dir string, open Opener) *Service {
	return &Service{
		dir: dir, open: open, put: (*Route).Put, retry: time.Second,
		in: make(chan mqtt.Delivery, inFlight), ask: make(chan struct{}, 1),
		configured: make(chan struct{}),
		members:    map[string]*member{},
		// Ids must not repeat those of the last run, some of whose messages
		// can still be on their way. MQTT's largest is 268,435,455.
		lastID: int(time.Now().UnixMilli()/100) % 268_000_000,
	}
}

func (s *Service) queue(key string) string { return filepath.Join(s.dir, key+".db") }
func (s *Service) mark(key string) string  { return filepath.Join(s.dir, key+".new") }

// Apply makes c the configuration that runs. If it fails, the one before still
// runs. A route that did not change is not disturbed.
func (s *Service) Apply(c *contracts.EgressConfig) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	destinations := make(map[string]contracts.Destination, len(c.Destinations))
	for _, d := range c.Destinations {
		destinations[d.Key] = d
	}

	// First what can fail, which is opening queues.
	added := map[string]*member{}
	for _, r := range c.Routes {
		if s.members[r.Key] != nil {
			continue
		}
		m, err := s.add(r, destinations[r.Destination])
		if err != nil {
			for key, m := range added {
				m.Close()
				if m.created {
					s.forget(key)
				}
			}
			return fmt.Errorf("route %s: %w", r.Key, err)
		}
		added[r.Key] = m
	}

	keep := map[string]bool{}
	for _, r := range c.Routes {
		keep[r.Key] = true
		m, d := s.members[r.Key], destinations[r.Destination]
		if m == nil {
			added[r.Key].Start()
			continue
		}
		if m.route == r && reflect.DeepEqual(m.dest, d) {
			continue
		}
		if r.Enabled && (!m.route.Enabled || m.route.Filter != r.Filter || !reflect.DeepEqual(m.dest, d)) {
			s.startOver(m)
		}
		m.route, m.dest = r, d
		m.Use(r, s.destination(r, d))
	}
	maps.Copy(s.members, added)
	for key, m := range s.members {
		if !keep[key] {
			m.Close()
			s.forget(key)
			delete(s.members, key)
		}
	}
	if s.running == nil {
		if s.lost {
			for _, m := range s.members {
				s.startOver(m)
			}
		}
		close(s.configured)
	}
	s.running = c
	s.askAgain()
	return nil
}

func (s *Service) add(r contracts.Route, d contracts.Destination) (*member, error) {
	created := false
	if _, err := os.Stat(s.queue(r.Key)); errors.Is(err, fs.ErrNotExist) {
		created = true
		// Before the queue: one without the other must mean "not yet begun".
		if err := s.begin(r); err != nil {
			return nil, err
		}
	}
	route, err := OpenRoute(s.queue(r.Key), r, s.destination(r, d))
	if err != nil {
		if created {
			s.forget(r.Key)
		}
		return nil, err
	}
	route.created = created
	m := &member{Route: route, route: r, dest: d}
	if ofAlarms(r) {
		return m, nil
	}
	if _, err := os.Stat(s.mark(r.Key)); err == nil {
		m.awaits = nextOnes
	}
	return m, nil
}

// ofAlarms: a route that takes notices has no current values to begin with.
// What is wrong already was said to those who were to be told then.
func ofAlarms(r contracts.Route) bool { return r.Carries == contracts.RouteCarriesAlarms }

func (s *Service) begin(r contracts.Route) error {
	if ofAlarms(r) {
		return nil
	}
	return os.WriteFile(s.mark(r.Key), nil, 0o600)
}

func (s *Service) forget(key string) {
	for _, file := range []string{s.queue(key), s.mark(key)} {
		if err := os.Remove(file); err != nil && !errors.Is(err, fs.ErrNotExist) {
			slog.Error("removing a route's file", "file", file, "error", err)
		}
	}
}

func (s *Service) startOver(m *member) {
	if ofAlarms(m.route) {
		return
	}
	m.awaits = nextOnes
	if err := os.WriteFile(s.mark(m.route.Key), nil, 0o600); err != nil {
		slog.Error("a restart before the current values have come will not ask for them again",
			"route", m.route.Key, "error", err)
	}
}

// destination makes a route's destination. One that cannot be made is that
// route's trouble, and says so when the route sends.
func (s *Service) destination(r contracts.Route, d contracts.Destination) Destination {
	to, err := s.open(d, r.Format)
	if err != nil {
		return impossible{err}
	}
	return to
}

type impossible struct{ why error }

func (i impossible) Send(context.Context, []Message) error { return i.why }
func (i impossible) Check(context.Context) error           { return i.why }
func (i impossible) Close()                                {}

// Session is how the service follows our broker. Tree is the other half.
func (s *Service) Session() *mqtt.Session {
	return &mqtt.Session{Expiry: sessionExpiry, InFlight: inFlight, Deliver: s.Take, Up: s.Connected}
}

// Tree is a site at our broker.
type Tree struct {
	Client *mqtt.Client
	Site   string
}

// The same for every route: filters that overlap can bring a message twice, and
// a changed route would mean changing subscriptions while data flows.
func (t Tree) filters() []string { return []string{t.Site + "/#", AlarmTopic} }

func (t Tree) Subscribe(ctx context.Context, id int, current bool) error {
	return t.Client.SubscribeAs(ctx, t.filters(), id, current)
}

func (t Tree) Unsubscribe(ctx context.Context) error {
	return t.Client.Unsubscribe(ctx, t.filters()...)
}

// Connected is called on every connection to our broker. When it did not keep
// the session, whatever was published in between is not coming, so every route
// gets the current values.
func (s *Service) Connected(sessionPresent bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.connected++
	s.subscription = unknown
	if !sessionPresent {
		s.lost = s.running == nil
		for _, m := range s.members {
			s.startOver(m)
		}
	}
	s.askAgain()
}

func (s *Service) askAgain() {
	select {
	case s.ask <- struct{}{}:
	default:
	}
}

// Take hands over a message. It is acknowledged later, or never.
func (s *Service) Take(d mqtt.Delivery) { s.in <- d }

// Run takes messages in from the first configuration until ctx ends.
func (s *Service) Run(ctx context.Context, broker Broker) {
	select {
	case <-ctx.Done():
		return
	case <-s.configured:
	}
	var wg sync.WaitGroup
	defer wg.Wait()
	wg.Go(func() { s.follow(ctx, broker) })
	for {
		var deliveries []mqtt.Delivery
		select {
		case <-ctx.Done():
			return
		case d := <-s.in:
			deliveries = append(deliveries, d)
		}
		// Whatever else has come by now. While one group is written the next
		// one gathers, so a busy plant is written in large groups and a quiet
		// one without waiting.
		for more := true; more && len(deliveries) < group; {
			select {
			case d := <-s.in:
				deliveries = append(deliveries, d)
			default:
				more = false
			}
		}
		if !s.keep(ctx, deliveries) {
			return
		}
		for _, d := range deliveries {
			d.Ack()
		}
	}
}

// keep writes a group to the disk of every route that wants some of it. It
// tries until it succeeds: nothing is acknowledged meanwhile, so what comes
// after stays with the broker.
func (s *Service) keep(ctx context.Context, deliveries []mqtt.Delivery) bool {
	done := map[*member]bool{}
	for {
		err := s.write(deliveries, done)
		if err == nil {
			return true
		}
		slog.Error("messages cannot be stored, and stay with the broker", "error", err)
		select {
		case <-ctx.Done():
			return false
		case <-time.After(s.retry):
		}
	}
}

func (s *Service) write(deliveries []mqtt.Delivery, done map[*member]bool) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	var failed error
	for _, m := range s.members {
		if done[m] || !m.route.Enabled {
			continue
		}
		var messages []Message
		changed := 0 // the subscription that the latest change came under
		for _, d := range deliveries {
			if !d.Retained {
				changed = d.Subscription
			} else if d.Subscription != m.awaits {
				continue
			}
			if message := (Message{Topic: d.Topic, Payload: d.Payload}); takes(m.route, m.dest.Kind, message) {
				messages = append(messages, message)
			}
		}
		if len(messages) > 0 {
			if err := s.put(m.Route, messages); err != nil {
				failed = fmt.Errorf("route %s: %w", m.route.Key, err)
				continue
			}
		}
		done[m] = true
		if m.awaits > 0 && changed >= m.awaits {
			m.awaits = nothing
			if err := os.Remove(s.mark(m.route.Key)); err != nil && !errors.Is(err, fs.ErrNotExist) {
				slog.Warn("a restart will send this route its current values again", "route", m.route.Key, "error", err)
			}
		}
	}
	return failed
}

// follow keeps the subscription at our broker what the routes need.
func (s *Service) follow(ctx context.Context, broker Broker) {
	for {
		select {
		case <-ctx.Done():
			return
		case <-s.ask:
		}
		if err := s.subscribe(ctx, broker); err != nil && ctx.Err() == nil {
			slog.Warn("our broker did not change the subscription; asking again", "error", err)
			select {
			case <-ctx.Done():
			case <-time.After(s.retry):
			}
			s.askAgain()
		}
	}
}

func (s *Service) subscribe(ctx context.Context, broker Broker) error {
	s.mu.Lock()
	connection := s.connected
	if connection == 0 {
		s.mu.Unlock()
		return nil // Connected asks again
	}
	wanted := unsubscribed // without a route, the broker need not keep anything for us
	var starting []*member
	for _, m := range s.members {
		if m.route.Enabled {
			wanted = subscribed
			if m.awaits == nextOnes {
				starting = append(starting, m)
			}
		}
	}
	if s.subscription == wanted && len(starting) == 0 {
		s.mu.Unlock()
		return nil
	}
	s.lastID++
	id := s.lastID
	for _, m := range starting {
		m.awaits = id // before asking, because the values can come before the answer
	}
	s.mu.Unlock()

	ctx, cancel := context.WithTimeout(ctx, 20*time.Second)
	defer cancel()
	var err error
	if wanted == subscribed {
		err = broker.Subscribe(ctx, id, len(starting) > 0)
	} else {
		err = broker.Unsubscribe(ctx)
	}

	s.mu.Lock()
	defer s.mu.Unlock()
	if err != nil {
		for _, m := range starting {
			if m.awaits == id {
				m.awaits = nextOnes
			}
		}
		return err
	}
	if s.connected == connection {
		s.subscription = wanted
	}
	return nil
}

// Close stops every route. What waits stays on disk.
func (s *Service) Close() {
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, m := range s.members {
		m.Close()
	}
}

// Routes is how each route is doing.
func (s *Service) Routes() map[string]contracts.RouteHealth {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := make(map[string]contracts.RouteHealth, len(s.members))
	for key, m := range s.members {
		out[key] = m.Health()
	}
	return out
}

func (s *Service) revision() int {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.running == nil {
		return 0
	}
	return s.running.Revision
}

// Health is what is published about the service.
func (s *Service) Health() ([]byte, error) {
	revision := s.revision()
	return json.Marshal(contracts.Health{
		Status:         contracts.HealthStatusOnline,
		Ts:             time.Now().UTC(),
		Version:        health.Version,
		ConfigRevision: &revision,
		Routes:         s.Routes(),
	})
}

// State changes when there is something to say before the next report is due:
// a route that begins to fail, fails for another reason, or recovers.
func (s *Service) State() string {
	routes := s.Routes()
	var b strings.Builder
	fmt.Fprint(&b, s.revision())
	for _, key := range slices.Sorted(maps.Keys(routes)) {
		r := routes[key]
		fmt.Fprint(&b, " ", key, " ", r.SetAside, r.Dropped)
		if r.Error != nil {
			fmt.Fprint(&b, " ", *r.Error)
		}
	}
	return b.String()
}
