package mqttin

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/url"
	"sort"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/eclipse/paho.golang/autopaho"
	"github.com/eclipse/paho.golang/packets"
	"github.com/eclipse/paho.golang/paho"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/discover"
	"uns/gateway/internal/driver"
)

// defaultObserveMs matches the schema's default. It is repeated here because a
// request built in memory -- by a test, or by anything that did not go through
// the schema's defaulting decoder -- would otherwise observe for no time at all
// and report an empty broker.
const defaultObserveMs = 3000

// Browse discovers by observation: it subscribes to the filter for a bounded
// window and reports the topics that actually carried a message.
//
// This is not enumeration, and the difference is the protocol's, not this
// implementation's. MQTT has no service that asks a broker what topics exist:
// a broker knows what it is retaining and what its clients are subscribed to,
// and neither of those is "what topics this plant publishes". So the only
// honest answer is what arrived while we listened, and a topic that was quiet
// during the window is simply not in the list. The UI says that in so many
// words rather than presenting the result as a complete picture.
//
// Retained messages help: a broker sends every retained message matching the
// filter the moment the subscription is made, so a plant that retains its last
// values is discovered almost in full, immediately. One that does not is
// discovered at the rate it publishes.
func (d Driver) Browse(ctx context.Context, req contracts.DiscoveryRequest) ([]driver.Node, error) {
	return d.observe(ctx, req, func(m *contracts.MqttConnection) time.Duration {
		return time.Duration(observeMs(m)) * time.Millisecond
	})
}

// Check connects, subscribes to the filter if there is one yet, and leaves
// again.
func (d Driver) Check(ctx context.Context, req contracts.DiscoveryRequest) error {
	_, err := d.observe(ctx, req, func(*contracts.MqttConnection) time.Duration { return 0 })
	return err
}

func (d Driver) observe(
	ctx context.Context,
	req contracts.DiscoveryRequest,
	window func(*contracts.MqttConnection) time.Duration,
) ([]driver.Node, error) {
	if req.Protocol != contracts.DiscoveryRequestProtocolMqtt || req.Mqtt == nil {
		return nil, fmt.Errorf("source %s is not an mqtt discovery request", req.SourceId)
	}
	m := req.Mqtt

	// The reserved-namespace rule, checked here as well as at parse time, for
	// the same reason the collection path checks it twice: a driver reached
	// any other way would otherwise subscribe to a filter that reaches this
	// platform's own namespaces and offer the gateway's own output as tags.
	if err := contracts.ValidateDiscoveryRequest(req); err != nil {
		return nil, discover.Refuse("%s", err.Error())
	}
	// Refused rather than failed: no retry makes an unencrypted broker one
	// that somebody accepted.
	if err := insecureRefusal(m.BrokerUrl, d.AllowInsecure || m.AllowUnencrypted); err != nil {
		return nil, discover.Refuse("source %s: %s", req.SourceId, err.Error())
	}

	u, err := url.Parse(m.BrokerUrl)
	if err != nil {
		return nil, discover.Refuse("source %s: broker url %q: %s",
			req.SourceId, m.BrokerUrl, err)
	}

	password, err := d.Passwords.Password(m.PasswordSealed, m.PasswordEnv)
	if err != nil {
		return nil, discover.Refuse("source %s: %s", req.SourceId, err)
	}

	seen := &observed{first: make(map[string]int)}

	// A connection of its own, with a client id of its own, so a browse cannot
	// take over the session of a source already collecting from this broker --
	// a broker closes the older session when a second connection claims the
	// same id, and that would stop collection to run a browse.
	connected := make(chan struct{})
	// The broker answered, and the answer was no. Trying again gets the same.
	refused := make(chan error, 1)
	refuse := func(err error) {
		select {
		case refused <- err:
		default:
		}
	}
	var lastError atomic.Pointer[error]
	var once sync.Once
	cfg := autopaho.ClientConfig{
		ServerUrls:                    []*url.URL{u},
		KeepAlive:                     keepAlive,
		CleanStartOnInitialConnection: true,
		SessionExpiryInterval:         0,
		ConnectTimeout:                10 * time.Second,
		ConnectUsername:               deref(m.Username),
		ConnectPassword:               []byte(password),
		TlsCfg:                        tlsConfig(u.Hostname()),
		OnConnectionUp: func(cm *autopaho.ConnectionManager, _ *paho.Connack) {
			if m.TopicFilter == nil {
				once.Do(func() { close(connected) })
				return
			}
			sub, cancel := context.WithTimeout(ctx, 10*time.Second)
			defer cancel()
			if _, err := cm.Subscribe(sub, &paho.Subscribe{
				// QoS 0 for a browse. Nothing is stored from it, so there is
				// nothing an acknowledgement would protect, and asking a
				// foreign broker to track deliveries for a window we are about
				// to close is being a bad guest.
				Subscriptions: []paho.SubscribeOptions{{Topic: *m.TopicFilter, QoS: 0}},
			}); err != nil {
				refuse(fmt.Errorf("the broker refused to send %q: %w", *m.TopicFilter, err))
				return
			}
			// The window starts when the subscription is made, not when the
			// request arrived: a slow TLS handshake would otherwise eat the
			// time someone asked to listen for.
			once.Do(func() { close(connected) })
		},
		OnConnectError: func(err error) {
			lastError.Store(&err)
			var no *autopaho.ConnackError
			if errors.As(err, &no) {
				refuse(fmt.Errorf("the broker refused the connection: %s", connackReason(no)))
			}
		},
		ClientConfig: paho.ClientConfig{
			ClientID: d.browseClientID(req),
			OnPublishReceived: []func(paho.PublishReceived) (bool, error){
				func(pr paho.PublishReceived) (bool, error) {
					seen.add(pr.Packet.Topic, pr.Packet.Payload)
					return true, nil
				},
			},
		},
	}

	cm, err := autopaho.NewConnection(ctx, cfg)
	if err != nil {
		return nil, fmt.Errorf("source %s: connect to %s: %w",
			req.SourceId, m.BrokerUrl, err)
	}
	defer func() {
		stop, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		defer cancel()
		_ = cm.Disconnect(stop)
	}()

	select {
	case <-connected:
	case err := <-refused:
		return nil, fmt.Errorf("source %s: %w", req.SourceId, err)
	case <-ctx.Done():
		// The budget ran out before the broker answered at all. A failure, not
		// a refusal: the broker may simply have been busy.
		if why := lastError.Load(); why != nil {
			return nil, fmt.Errorf("source %s: %w", req.SourceId, *why)
		}
		return nil, fmt.Errorf(
			"source %s: %s did not accept a connection within the time allowed",
			req.SourceId, m.BrokerUrl)
	}

	select {
	case <-time.After(window(m)):
	case <-ctx.Done():
		// Out of budget mid-window. What arrived so far is a true partial
		// answer and is better than nothing, so it is returned rather than
		// discarded.
	}
	return seen.nodes(), nil
}

// connackReason names the two answers a person can do something about, and
// gives the broker's own text or number for the rest.
func connackReason(e *autopaho.ConnackError) string {
	switch e.ReasonCode {
	case packets.ConnackBadUsernameOrPassword:
		return "bad user name or password"
	case packets.ConnackNotAuthorized:
		return "not authorized"
	}
	return strings.TrimSpace(fmt.Sprintf("reason 0x%02x %s", e.ReasonCode, e.Reason))
}

func observeMs(m *contracts.MqttConnection) int {
	if m.ObserveMs <= 0 {
		return defaultObserveMs
	}
	return m.ObserveMs
}

// browseClientID is distinct from the collection client id on purpose. See the
// connection comment in Browse: sharing one would have a browse close a
// running source's session.
func (d Driver) browseClientID(req contracts.DiscoveryRequest) string {
	prefix := d.clientIDPrefix
	if prefix == "" {
		prefix = "uns-gw"
	}
	// Of the question, not only the source: every device that is not saved yet
	// is asked about under one name.
	return prefix + "-browse-" + req.CorrelationId
}

// observed accumulates what arrived during the window.
//
// paho routes messages from its own goroutine while the window is being waited
// out, so this is locked. `first` keeps the first payload seen on a topic
// rather than the last: a person is choosing what to collect, and the first
// message is normally the retained one, which is the value the topic is
// actually carrying rather than whatever happened to land last.
type observed struct {
	mu      sync.Mutex
	first   map[string]int
	topics  []string
	samples []string
	counts  []int
}

func (o *observed) add(topic string, payload []byte) {
	o.mu.Lock()
	defer o.mu.Unlock()
	if i, ok := o.first[topic]; ok {
		o.counts[i]++
		return
	}
	// Stop accumulating distinct topics at the limit rather than growing a map
	// without bound: a filter of `#` on a busy plant is a real thing someone
	// will type, and the count on topics already seen keeps rising so the
	// answer still says how busy it was.
	if len(o.topics) >= discover.MaxNodes {
		return
	}
	o.first[topic] = len(o.topics)
	o.topics = append(o.topics, topic)
	o.samples = append(o.samples, string(payload))
	o.counts = append(o.counts, 1)
}

// nodes renders what was observed, in topic order.
//
// Sorted, not in arrival order: arrival order is whatever the plant's timing
// happened to be that second, and two browses of the same broker would list
// the same topics differently. A person comparing before and after needs a
// stable list.
func (o *observed) nodes() []driver.Node {
	o.mu.Lock()
	defer o.mu.Unlock()

	order := make([]int, len(o.topics))
	for i := range order {
		order[i] = i
	}
	sort.Slice(order, func(a, b int) bool {
		return o.topics[order[a]] < o.topics[order[b]]
	})

	out := make([]driver.Node, 0, len(o.topics))
	for _, i := range order {
		out = append(out, driver.Node{
			Address: o.topics[i],
			// The topic is the name. A foreign broker offers nothing else to
			// call it, and inventing a shorter label would hide which topic a
			// person actually picked.
			Name:     o.topics[i],
			DataType: inferType(o.samples[i]),
			// Flat. MQTT topic levels look like a tree, but a broker cannot
			// say what is below a level, so claiming children would promise a
			// browse that cannot be answered.
			HasChildren: false,
			Readable:    true,
			Sample:      o.samples[i],
			Seen:        o.counts[i],
		})
	}
	return out
}

// inferType guesses a payload's type from the payload, for the dropdown the
// person is about to fill in.
//
// A guess, and the sample sits next to it so they can see what it was guessed
// from. It is deliberately not Decode: Decode checks a payload against a
// declared type, and during discovery there is no declared type yet -- that
// declaration is the thing being helped with.
//
// Only the four types an MQTT source may declare are guessed, because those
// are the only ones the configuration would accept. A payload that is not JSON
// at all gets no guess: raw_string is a real and reasonable choice, but it is
// the person's to make, and a gateway that guessed String for every malformed
// JSON body would turn a broken publisher into a configured string tag.
func inferType(sample string) string {
	t := strings.TrimSpace(sample)
	if t == "" {
		return ""
	}
	// UseNumber, so a number is judged by the literal the publisher wrote
	// rather than by a float64 it was squeezed through first. The difference
	// is not academic here: 9007199254740993 is an Int64 exactly, and reading
	// it as a float64 turns it into 9007199254740992 -- at which point it
	// looks integral and small enough, and a guess made from the float would
	// offer Int64 for a value the float had already corrupted. That is the
	// precision bug the samples table's num_i64 column exists to avoid, and
	// guessing a type is no place to reintroduce it.
	dec := json.NewDecoder(strings.NewReader(t))
	dec.UseNumber()
	var v any
	if err := dec.Decode(&v); err != nil {
		return ""
	}
	// Trailing content means this was not a single JSON value: "18.4 and then
	// some" decodes its first token happily and is not a payload anyone can
	// collect as a Double.
	if dec.More() {
		return ""
	}

	switch n := v.(type) {
	case bool:
		return "Boolean"
	case string:
		return "String"
	case json.Number:
		// An integer literal that fits an int64 is an Int64. Everything else
		// numeric -- a fraction, an exponent, a magnitude past int64 -- is a
		// Double, which is the only one of the two that can carry it.
		if _, err := n.Int64(); err == nil {
			return "Int64"
		}
		return "Double"
	default:
		// An object, an array or null. Collectable with a json_pointer, but
		// which pointer is the person's decision, so no type is guessed.
		return ""
	}
}
