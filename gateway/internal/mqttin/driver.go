package mqttin

import (
	"context"
	"crypto/tls"
	"errors"
	"fmt"
	"log/slog"
	"net/url"
	"strings"
	"time"

	"github.com/eclipse/paho.golang/autopaho"
	"github.com/eclipse/paho.golang/paho"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/driver"
	"uns/gateway/internal/seal"
)

const (
	backoffMin = 1 * time.Second
	// The first retry is drawn from this window and it widens by backoffFactor
	// each attempt, up to backoffMax. A foreign broker is someone else's, and
	// a gateway that hammers it every second through a long outage is a bad
	// guest as well as a noisy one.
	backoffInitialMax = 2 * time.Second
	backoffMax        = 30 * time.Second
	backoffFactor     = 2
	keepAlive         = 20
)

// Driver collects from a foreign MQTT broker.
//
// AllowInsecure permits any mqtt:// broker, for the test stack. Such a URL is as
// unencrypted as OPC UA None -- the username and password go over the wire in
// the CONNECT packet -- so otherwise somebody has to have accepted that for the
// broker in question: `allow_unencrypted` in its own settings.
type Driver struct {
	AllowInsecure bool

	// Passwords opens the ones people typed into the console.
	Passwords seal.Key

	// clientIDPrefix lets a test run two gateways against one broker without
	// them closing each other's session. Empty means the default.
	clientIDPrefix string
}

// Protocol answers to the `protocol` discriminator in gateway-config.
func (Driver) Protocol() string { return "mqtt" }

// Run subscribes until ctx is done, reconnecting on its own.
func (d Driver) Run(
	ctx context.Context,
	cfg contracts.Source,
	out chan<- driver.Sample,
	state driver.StateFunc,
) error {
	if cfg.Protocol != contracts.SourceProtocolMqtt || cfg.Mqtt == nil {
		return fmt.Errorf("source %s is not an mqtt source", cfg.SourceId)
	}
	// Checked here as well as at parse time. A driver reached any other way --
	// a test, a future control API that builds a source in memory -- would
	// otherwise subscribe to a filter that reaches this platform's own
	// namespaces, and that failure republishes the gateway's output as device
	// data and feeds it back to itself.
	if err := contracts.ValidateSource(cfg); err != nil {
		return fmt.Errorf("source %s: %w", cfg.SourceId, err)
	}
	m := cfg.Mqtt

	// Before connecting, not inside the retry loop: it can never succeed, so
	// retrying makes a refused configuration look like an unreachable broker.
	if err := insecureRefusal(m.Broker, d.AllowInsecure || m.AllowUnencrypted); err != nil {
		return fmt.Errorf("source %s: %w", cfg.SourceId, err)
	}

	u, err := url.Parse(m.Broker)
	if err != nil {
		return fmt.Errorf("source %s: broker url %q: %w", cfg.SourceId, m.Broker, err)
	}

	password, err := d.Passwords.Password(m.PasswordSealed, m.PasswordEnv)
	if err != nil {
		return fmt.Errorf("source %s: %w", cfg.SourceId, err)
	}

	sourceID := string(cfg.SourceId)
	cm, err := autopaho.NewConnection(ctx, d.clientConfig(ctx, u, cfg, out, state, []byte(password)))
	if err != nil {
		return fmt.Errorf("source %s: connect to %s: %w", sourceID, m.Broker, err)
	}

	<-ctx.Done()

	// The source is down for this gateway the moment it stops subscribing,
	// whatever the broker thinks. Nothing is published: the modelling engine
	// is what marks a disconnected source's tags stale, and republishing the
	// last value here would be the gateway inventing a reading.
	state(sourceID, false, "", time.Now().UTC())

	// A fresh context: ctx is already done, and a disconnect that cannot be
	// sent leaves the broker holding a session until it expires.
	stop, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	_ = cm.Disconnect(stop)
	return nil
}

func (d Driver) clientConfig(
	ctx context.Context,
	u *url.URL,
	cfg contracts.Source,
	out chan<- driver.Sample,
	state driver.StateFunc,
	password []byte,
) autopaho.ClientConfig {
	m := cfg.Mqtt
	sourceID := string(cfg.SourceId)

	c := autopaho.ClientConfig{
		ServerUrls: []*url.URL{u},
		KeepAlive:  keepAlive,
		// Nothing is asked of the foreign broker between connections. This
		// gateway's own write-ahead buffer is what survives an outage, and a
		// session held open on someone else's broker is a resource we have no
		// business reserving.
		CleanStartOnInitialConnection: true,
		SessionExpiryInterval:         0,
		ConnectTimeout:                10 * time.Second,
		ReconnectBackoff: autopaho.NewExponentialBackoff(
			backoffMin, backoffMax, backoffInitialMax, backoffFactor),
		ConnectUsername: deref(m.Username),
		ConnectPassword: password,
		TlsCfg:          tlsConfig(u.Hostname()),

		OnConnectionUp: func(cm *autopaho.ConnectionManager, _ *paho.Connack) {
			// Subscribed on every connection, not just the first: with a
			// clean start the broker keeps no subscription for this client,
			// so re-subscribing is what makes it survive an outage.
			sub, cancel := context.WithTimeout(ctx, 20*time.Second)
			defer cancel()
			if _, err := cm.Subscribe(sub, &paho.Subscribe{
				Subscriptions: []paho.SubscribeOptions{{Topic: m.TopicFilter, QoS: 1}},
			}); err != nil {
				// Connected but collecting nothing. Reporting up here would
				// put a green lamp on a source delivering no values, which is
				// the one state health exists to distinguish.
				state(sourceID, false, reason(u, refusedToSend(m.TopicFilter, err)), time.Now().UTC())
				slog.Error("mqtt subscribe failed; retried on the next connection",
					"source", sourceID, "filter", m.TopicFilter, "error", err)
				return
			}
			state(sourceID, true, "", time.Now().UTC())
			slog.Info("mqtt source subscribed",
				"source", sourceID, "broker", m.Broker, "filter", m.TopicFilter)
		},

		OnConnectError: func(err error) {
			// Reported from here too: a broker that never answers at all would
			// otherwise never say anything, and "source down, no reason" is
			// not something an operator can act on.
			state(sourceID, false, reason(u, err), time.Now().UTC())
			slog.Warn("mqtt connection attempt failed",
				"source", sourceID, "broker", m.Broker, "error", err)
		},

		ClientConfig: paho.ClientConfig{
			ClientID: d.clientID(cfg),
			OnClientError: func(err error) {
				state(sourceID, false, reason(u, err), time.Now().UTC())
				slog.Warn("mqtt source disconnected",
					"source", sourceID, "broker", m.Broker, "error", err)
			},
			OnServerDisconnect: func(dp *paho.Disconnect) {
				state(sourceID, false,
					fmt.Sprintf("the broker ended the connection: reason 0x%02x", dp.ReasonCode),
					time.Now().UTC())
				slog.Warn("foreign broker disconnected us",
					"source", sourceID, "broker", m.Broker, "reason", dp.ReasonCode)
			},
			OnPublishReceived: []func(paho.PublishReceived) (bool, error){
				func(pr paho.PublishReceived) (bool, error) {
					deliver(ctx, Sample(pr.Packet.Topic, pr.Packet.Payload, cfg, time.Now().UTC()), out)
					return true, nil
				},
			},
		},
	}
	return c
}

// reason is what health says about a failed attempt. The library names the
// broker by its whole address, which may carry a password.
func reason(broker *url.URL, err error) string {
	var no *autopaho.ConnackError
	if errors.As(err, &no) {
		return "the broker refused the connection: " + connackReason(no)
	}
	return strings.ReplaceAll(err.Error(), broker.String(), broker.Redacted())
}

func refusedToSend(filter string, err error) error {
	return fmt.Errorf("the broker refused to send %q: %w", filter, err)
}

// Sample turns one received message into the sample the gateway publishes.
//
// A body that disagrees with the source's declared type becomes a null with
// quality bad, carrying the same address and timestamp as a good one would.
// Dropping it instead would make a mis-declared tag look like a tag that
// stopped reporting, and those two need different fixes.
func Sample(topic string, body []byte, cfg contracts.Source, at time.Time) driver.Sample {
	s := driver.Sample{
		SourceID: string(cfg.SourceId),
		// The foreign topic is the address: it is what identifies the point
		// within its source, in that protocol's own spelling, and it is
		// carried to the raw topic so the lineage survives.
		Address: topic,
		Quality: driver.Good,
		// MQTT carries no timestamp of its own. The gateway's receive time is
		// the only honest statement about when this value was seen, and the
		// envelope uses it for both event time and gateway time rather than
		// inventing a device clock.
		SourceTime:  at,
		GatewayTime: at,
	}

	value, typeName, err := Decode(body, cfg.Mqtt)
	s.DataType = typeName
	if err != nil {
		slog.Warn("mqtt message does not match its declared type",
			"source", s.SourceID, "topic", topic, "error", err)
		s.Quality = driver.Bad
		return s
	}
	s.Value = value
	return s
}

// deliver blocks until the sample is taken or the gateway is shutting down.
//
// Blocking is the point: paho routes messages from one goroutine, so a full
// channel stops this subscription rather than dropping what it cannot pass on.
// The broker then holds the QoS 1 messages it has not had acknowledged.
func deliver(ctx context.Context, s driver.Sample, out chan<- driver.Sample) {
	select {
	case out <- s:
	case <-ctx.Done():
	}
}

// clientID is stable per gateway and source, because a broker closes the older
// session when a second connection claims the same id: two sources of one
// gateway on one foreign broker must not fight over it.
func (d Driver) clientID(cfg contracts.Source) string {
	prefix := d.clientIDPrefix
	if prefix == "" {
		prefix = "uns-gw"
	}
	return prefix + "-" + string(cfg.SourceId)
}

// insecureRefusal mirrors the OPC UA driver's: the same question, asked of the
// same switch, so a gateway cannot be unencrypted on one protocol and refused
// on another.
func insecureRefusal(broker string, allowInsecure bool) error {
	if strings.HasPrefix(broker, "mqtt://") && !allowInsecure {
		return fmt.Errorf(
			"broker %q is unencrypted, and nobody has accepted that for it", broker)
	}
	return nil
}

func deref(s *string) string {
	if s == nil {
		return ""
	}
	return *s
}

// tlsConfig is used only for the mqtts:// schemes; autopaho ignores it for
// mqtt://. The system roots verify the broker, and the minimum version is
// stated here rather than left to whatever Go defaults to next.
//
// There is deliberately no way to turn verification off. A foreign broker with
// a certificate this gateway cannot verify is a trust problem to fix where the
// trust lives, not a flag to pass.
func tlsConfig(serverName string) *tls.Config {
	return &tls.Config{ServerName: serverName, MinVersion: tls.VersionTLS12}
}
