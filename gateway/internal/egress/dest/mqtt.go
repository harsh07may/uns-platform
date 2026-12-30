package dest

import (
	"context"
	"crypto/rand"
	"crypto/tls"
	"errors"
	"fmt"
	"hash/fnv"
	"math"
	"net"
	"net/url"
	"strings"
	"sync"
	"time"

	"github.com/eclipse/paho.golang/packets"
	"github.com/eclipse/paho.golang/paho"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/egress"
)

// lanes is how many messages can be on their way at once. One at a time, a
// broker 50 ms away would take 20 a second.
const lanes = 32

const keepAlive = 30 // seconds

var errLost = errors.New("the connection to the broker was lost")

type otherBroker struct {
	settings *contracts.MqttDestination
	password string
	flat     bool
	at       *url.URL
	tls      *tls.Config

	// One Send or Check at a time; the route has one worker.
	client  *paho.Client
	largest uint32
	retain  bool
}

func openMQTT(s *contracts.MqttDestination, password string, format contracts.RouteFormat) (egress.Destination, error) {
	u, err := url.Parse(s.Broker)
	if err != nil {
		return nil, errors.New("its address cannot be read")
	}
	d := &otherBroker{settings: s, password: password, flat: format == contracts.RouteFormatFlat, at: u}
	if u.Scheme == "mqtts" {
		if d.tls, err = trust(u.Hostname(), s.CaCertificate); err != nil {
			return nil, err
		}
	}
	return d, nil
}

func (d *otherBroker) Close() {
	if d.client != nil {
		_ = d.client.Disconnect(&paho.Disconnect{})
		d.client = nil
	}
}

func (d *otherBroker) Check(ctx context.Context) error {
	d.Close()
	return d.connect(ctx)
}

// connect does nothing when there is a connection. The route decides when to
// try again, so the library's own reconnecting is not used.
func (d *otherBroker) connect(ctx context.Context) error {
	if d.client != nil {
		select {
		case <-d.client.Done():
			d.client = nil
		default:
			return nil
		}
	}
	ctx, cancel := context.WithTimeout(ctx, connectLimitSeconds*time.Second)
	defer cancel()

	var conn net.Conn
	var err error
	if d.tls != nil {
		conn, err = (&tls.Dialer{Config: d.tls}).DialContext(ctx, "tcp", withPort(d.at, "8883"))
	} else {
		conn, err = (&net.Dialer{}).DialContext(ctx, "tcp", withPort(d.at, "1883"))
	}
	if err != nil {
		return err
	}
	client := paho.NewClient(paho.ClientConfig{
		Conn:          packets.NewThreadSafeConn(conn),
		OnClientError: func(error) {}, // Done says it, and the next Send connects again
	})
	hello := &paho.Connect{
		// Nobody else's: a broker ends the older connection of two that use
		// one name.
		ClientID:   "uns-egress-" + rand.Text(),
		KeepAlive:  keepAlive,
		CleanStart: true,
	}
	if name := deref(d.settings.Username); name != "" {
		hello.UsernameFlag, hello.Username = true, name
	}
	if d.password != "" {
		hello.PasswordFlag, hello.Password = true, []byte(d.password)
	}
	answer, err := client.Connect(ctx, hello)
	if err != nil {
		_ = conn.Close()
		if answer != nil && answer.ReasonCode >= 0x80 {
			return fmt.Errorf("the broker refused the connection: %s", connackReason(answer))
		}
		return err
	}
	d.client, d.largest, d.retain = client, math.MaxUint32, true
	if p := answer.Properties; p != nil {
		d.retain = p.RetainAvailable
		if p.MaximumPacketSize != nil {
			d.largest = *p.MaximumPacketSize
		}
	}
	return nil
}

func withPort(u *url.URL, usual string) string {
	port := u.Port()
	if port == "" {
		port = usual
	}
	return net.JoinHostPort(u.Hostname(), port)
}

func connackReason(a *paho.Connack) string {
	switch a.ReasonCode {
	case packets.ConnackBadUsernameOrPassword:
		return "bad user name or password"
	case packets.ConnackNotAuthorized:
		return "not authorized"
	}
	said := ""
	if a.Properties != nil {
		said = a.Properties.ReasonString
	}
	return strings.TrimSpace(fmt.Sprintf("reason 0x%02x %s", a.ReasonCode, said))
}

// Send publishes a batch, many messages at once but each topic's in order.
func (d *otherBroker) Send(ctx context.Context, batch []egress.Message) error {
	var out [lanes][]*paho.Publish
	if err := d.connect(ctx); err != nil {
		return err
	}
	for _, m := range batch {
		p, err := d.publication(m)
		if err != nil {
			return egress.Refused{Err: err}
		}
		h := fnv.New32a()
		_, _ = h.Write([]byte(m.Topic))
		lane := h.Sum32() % lanes
		out[lane] = append(out[lane], p)
	}

	// The library waits out its time limit for an answer that a broken
	// connection will never bring.
	ctx, cancel := context.WithCancelCause(ctx)
	defer cancel(nil)
	go func(lost <-chan struct{}) {
		select {
		case <-lost:
			cancel(errLost)
		case <-ctx.Done():
		}
	}(d.client.Done())

	var wg sync.WaitGroup
	var said [lanes]error
	for i, lane := range out {
		if len(lane) == 0 {
			continue
		}
		wg.Go(func() {
			for _, p := range lane {
				if said[i] = d.publish(ctx, p); said[i] != nil {
					return
				}
			}
		})
	}
	wg.Wait()

	// With trouble of the broker's own as well, no message is to blame yet.
	var refused error
	for _, err := range said {
		var no egress.Refused
		switch {
		case err == nil:
		case errors.As(err, &no):
			refused = err
		default:
			return err
		}
	}
	return refused
}

func (d *otherBroker) publication(m egress.Message) (*paho.Publish, error) {
	topic, payload := m.Topic, m.Payload
	if prefix := deref(d.settings.TopicPrefix); prefix != "" {
		topic = prefix + "/" + topic
	}
	retain := d.retain
	if m.Topic == egress.AlarmTopic {
		// News, and not the state of anything: kept, it would be told again to
		// everybody who connects.
		retain = false
		if _, err := egress.ReadNotice(m); err != nil {
			return nil, err
		}
	} else if len(payload) > 0 { // an empty one clears the topic there too
		if _, err := egress.Read(m); err != nil {
			return nil, err
		}
		if d.flat {
			var err error
			if payload, err = egress.Flat(m); err != nil {
				return nil, err
			}
		}
	}
	// The fixed header takes up to 5 bytes, and the topic's length, the packet's
	// number and the count of properties take 2, 2 and 1.
	if size := uint64(5 + 2 + len(topic) + 2 + 1 + len(payload)); size > uint64(d.largest) {
		return nil, fmt.Errorf("the message takes %d bytes, and the broker accepts %d", size, d.largest)
	}
	return &paho.Publish{Topic: topic, Payload: payload, QoS: 1, Retain: retain}, nil
}

func (d *otherBroker) publish(ctx context.Context, p *paho.Publish) error {
	answer, err := d.client.Publish(ctx, p)
	if answer == nil || answer.ReasonCode < 0x80 {
		if err != nil && errors.Is(context.Cause(ctx), errLost) {
			return errLost
		}
		return err
	}
	switch answer.ReasonCode {
	case packets.PubackTopicNameInvalid, packets.PubackPayloadFormatInvalid:
		return egress.Refused{Err: fmt.Errorf("the broker refused %s: reason 0x%02x", p.Topic, answer.ReasonCode)}
	case packets.PubackNotAuthorized:
		return fmt.Errorf("the broker does not let this user write to %s", p.Topic)
	}
	return fmt.Errorf("the broker did not take %s: reason 0x%02x", p.Topic, answer.ReasonCode)
}
