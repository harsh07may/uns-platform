// Package mqtt is the gateway's broker connection: TLS with a client
// certificate, MQTT 5, QoS 1, and automatic reconnection.
//
// It exists as its own package because the gateway and its tests need the same
// connection, reconnection included. A test that built its own client out of
// raw paho would not reconnect, and would then be testing something the
// gateway does not do -- which is exactly what happened: the end-to-end
// watcher was a bare paho client, so stopping the broker silenced it for good
// and the drill reported no data flowing when the gateway had resumed. It sits
// outside internal/ so the end-to-end module can use it too.
package mqtt

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"fmt"
	"log/slog"
	"net/url"
	"os"
	"time"

	"github.com/eclipse/paho.golang/autopaho"
	"github.com/eclipse/paho.golang/paho"
)

// Will is the message the broker publishes if this connection disappears
// without a clean disconnect.
type Will struct {
	Topic   string
	Payload []byte
}

type Options struct {
	// URL is the broker, e.g. mqtts://localhost:8883.
	URL string
	// ClientID must be unique per connection: a broker closes the older
	// session when a second one claims the same id.
	ClientID string

	CAFile   string
	CertFile string
	KeyFile  string

	// Will is set only on the connection whose disappearance should be
	// announced, which for a gateway is the one carrying its own client id.
	Will *Will

	// Subscriptions are subscribed on every connection, not just the first.
	// With a clean start the broker keeps no subscription for this client, so
	// re-subscribing on reconnect is what makes a subscription survive an
	// outage.
	Subscriptions []string

	// OnMessage receives every incoming message. Set it before Connect so no
	// message delivered on the first connection is missed.
	OnMessage func(topic string, payload []byte)

	// WaitFor, when positive, blocks Connect until the broker answers.
	//
	// Leave it zero for anything that must run whether the broker is reachable
	// or not. A gateway restarting during an outage has to come up and keep
	// collecting into its buffer from its cached configuration; blocking here
	// would make it exit instead, which is the one thing the buffer exists to
	// prevent.
	WaitFor time.Duration
}

// Client publishes at QoS 1 and reconnects on its own.
type Client struct {
	cm       *autopaho.ConnectionManager
	clientID string
}

// Connect opens a connection and waits for it to come up.
func Connect(ctx context.Context, o Options) (*Client, error) {
	u, err := url.Parse(o.URL)
	if err != nil {
		return nil, fmt.Errorf("broker url %q: %w", o.URL, err)
	}
	tlsCfg, err := TLSConfig(o.CAFile, o.CertFile, o.KeyFile)
	if err != nil {
		return nil, err
	}

	cfg := autopaho.ClientConfig{
		ServerUrls: []*url.URL{u},
		TlsCfg:     tlsCfg,
		KeepAlive:  20,
		// The gateway's own write-ahead buffer is the durable queue, so there
		// is nothing for a broker-side session to hold on its behalf.
		CleanStartOnInitialConnection: true,
		SessionExpiryInterval:         60,
		ConnectTimeout:                10 * time.Second,
		OnConnectionUp: func(cm *autopaho.ConnectionManager, _ *paho.Connack) {
			slog.Info("connected to the broker", "url", o.URL, "client_id", o.ClientID)
			for _, topic := range o.Subscriptions {
				ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
				_, err := cm.Subscribe(ctx, &paho.Subscribe{
					Subscriptions: []paho.SubscribeOptions{{Topic: topic, QoS: 1}},
				})
				cancel()
				if err != nil {
					slog.Error("subscribe failed; it will be retried on the next connection",
						"topic", topic, "error", err)
					continue
				}
				slog.Info("subscribed", "topic", topic)
			}
		},
		OnConnectError: func(err error) {
			slog.Warn("broker connection attempt failed",
				"url", o.URL, "client_id", o.ClientID, "error", err)
		},
		ClientConfig: paho.ClientConfig{ClientID: o.ClientID},
	}
	if o.OnMessage != nil {
		handle := o.OnMessage
		cfg.OnPublishReceived = []func(paho.PublishReceived) (bool, error){
			func(pr paho.PublishReceived) (bool, error) {
				handle(pr.Packet.Topic, pr.Packet.Payload)
				return true, nil
			},
		}
	}
	if o.Will != nil {
		cfg.WillMessage = &paho.WillMessage{
			Topic:   o.Will.Topic,
			QoS:     1,
			Retain:  true,
			Payload: o.Will.Payload,
		}
	}

	cm, err := autopaho.NewConnection(ctx, cfg)
	if err != nil {
		return nil, fmt.Errorf("connect to %s: %w", o.URL, err)
	}

	if o.WaitFor > 0 {
		waitCtx, cancel := context.WithTimeout(ctx, o.WaitFor)
		defer cancel()
		if err := cm.AwaitConnection(waitCtx); err != nil {
			return nil, fmt.Errorf("await broker connection as %s: %w", o.ClientID, err)
		}
	}
	return &Client{cm: cm, clientID: o.ClientID}, nil
}

// Publish sends at QoS 1 and returns once the broker has acknowledged it.
func (c *Client) Publish(ctx context.Context, topic string, payload []byte, retain bool) error {
	resp, err := c.cm.Publish(ctx, &paho.Publish{
		Topic:   topic,
		QoS:     1,
		Retain:  retain,
		Payload: payload,
	})
	if err != nil {
		return err
	}
	// A PUBACK can refuse the message, and a refusal must not be mistaken for
	// delivery: in MQTT 5 any reason code at or above 0x80 is a failure.
	if resp != nil && resp.ReasonCode >= 0x80 {
		return fmt.Errorf("broker refused %s: reason 0x%02x", topic, resp.ReasonCode)
	}
	return nil
}

// OnPublish registers a handler for incoming messages. paho routes them from a
// single goroutine, so handlers see messages in the order the broker delivered
// them.
func (c *Client) OnPublish(handle func(topic string, payload []byte)) {
	c.cm.AddOnPublishReceived(func(pr autopaho.PublishReceived) (bool, error) {
		handle(pr.Packet.Topic, pr.Packet.Payload)
		return true, nil
	})
}

// Subscribe adds a subscription at QoS 1.
func (c *Client) Subscribe(ctx context.Context, topic string) error {
	_, err := c.cm.Subscribe(ctx, &paho.Subscribe{
		Subscriptions: []paho.SubscribeOptions{{Topic: topic, QoS: 1}},
	})
	if err != nil {
		return fmt.Errorf("subscribe to %s: %w", topic, err)
	}
	return nil
}

// Disconnect closes the session cleanly, so the broker does not publish the
// will.
func (c *Client) Disconnect(ctx context.Context) error {
	return c.cm.Disconnect(ctx)
}

// TLSConfig builds a client TLS configuration from a CA and a client key pair.
func TLSConfig(caFile, certFile, keyFile string) (*tls.Config, error) {
	caPEM, err := os.ReadFile(caFile)
	if err != nil {
		return nil, fmt.Errorf("read CA %s: %w", caFile, err)
	}
	pool := x509.NewCertPool()
	if !pool.AppendCertsFromPEM(caPEM) {
		return nil, fmt.Errorf("CA %s contains no certificate", caFile)
	}
	pair, err := tls.LoadX509KeyPair(certFile, keyFile)
	if err != nil {
		return nil, fmt.Errorf("load client key pair %s / %s: %w", certFile, keyFile, err)
	}
	return &tls.Config{
		RootCAs:      pool,
		Certificates: []tls.Certificate{pair},
		MinVersion:   tls.VersionTLS12,
	}, nil
}
