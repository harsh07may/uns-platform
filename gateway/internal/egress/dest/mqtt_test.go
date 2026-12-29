package dest

import (
	"context"
	"fmt"
	"net"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/eclipse/paho.golang/packets"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/egress"
	"uns/gateway/internal/seal"
)

// broker is another MQTT broker, which answers as the test tells it to.
type broker struct {
	net.Listener
	mu        sync.Mutex
	got       []string
	users     []string
	connect   byte            // what a connection is answered with
	refuse    map[string]byte // by topic
	largest   uint32
	noRetain  bool
	conns     []net.Conn
	connected int
}

func newBroker(t *testing.T) *broker {
	t.Helper()
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	b := &broker{Listener: l, refuse: map[string]byte{}}
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			go b.serve(c)
		}
	}()
	t.Cleanup(func() { l.Close(); b.drop() })
	return b
}

func (b *broker) serve(c net.Conn) {
	defer c.Close()
	for {
		p, err := packets.ReadPacket(c)
		if err != nil {
			return
		}
		b.mu.Lock()
		switch m := p.Content.(type) {
		case *packets.Connect:
			b.users = append(b.users, m.Username+"/"+string(m.Password))
			ack := packets.NewControlPacket(packets.CONNACK)
			content := ack.Content.(*packets.Connack)
			content.ReasonCode = b.connect
			if b.largest > 0 {
				content.Properties.MaximumPacketSize = &b.largest
			}
			if b.noRetain {
				content.Properties.RetainAvailable = new(byte)
			}
			b.conns, b.connected = append(b.conns, c), b.connected+1
			ack.WriteTo(c)
		case *packets.Publish:
			ack := packets.NewControlPacket(packets.PUBACK)
			content := ack.Content.(*packets.Puback)
			content.PacketID, content.ReasonCode = m.PacketID, b.refuse[m.Topic]
			if content.ReasonCode < 0x80 {
				b.got = append(b.got, fmt.Sprintf("%s %s q%d retain=%v", m.Topic, m.Payload, m.QoS, m.Retain))
			}
			ack.WriteTo(c)
		case *packets.Pingreq:
			packets.NewControlPacket(packets.PINGRESP).WriteTo(c)
		}
		b.mu.Unlock()
	}
}

func (b *broker) drop() {
	b.mu.Lock()
	defer b.mu.Unlock()
	for _, c := range b.conns {
		c.Close()
	}
}

func (b *broker) received() []string {
	b.mu.Lock()
	defer b.mu.Unlock()
	return slices.Clone(b.got)
}

func to(t *testing.T, b *broker, format contracts.RouteFormat, change func(*contracts.MqttDestination)) egress.Destination {
	t.Helper()
	settings := contracts.MqttDestination{Broker: "mqtt://" + b.Addr().String(), AllowUnencrypted: true}
	key, _, _ := sealed(t)
	if change != nil {
		change(&settings)
	}
	d, err := Open(contracts.Destination{Key: "d1", Kind: contracts.DestinationKindMqtt, Mqtt: &settings}, format, key)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(d.Close)
	return d
}

func TestABrokerGetsOurMessageUnchangedAndRetained(t *testing.T) {
	b := newBroker(t)
	_, password, text := sealed(t)
	name, prefix := "uns", "north"
	d := to(t, b, contracts.RouteFormatEnvelope, func(m *contracts.MqttDestination) {
		m.Username, m.PasswordSealed, m.TopicPrefix = &name, &text, &prefix
	})
	m := value("plant-1/a", "9223372036854775807")
	if err := d.Send(context.Background(), []egress.Message{m, {Topic: "plant-1/gone"}}); err != nil {
		t.Fatal(err)
	}
	got := b.received()
	slices.Sort(got)
	want := []string{"north/plant-1/a " + string(m.Payload) + " q1 retain=true", "north/plant-1/gone  q1 retain=true"}
	if !slices.Equal(got, want) {
		t.Errorf("got %q, want %q", got, want)
	}
	if b.users[0] != name+"/"+password {
		t.Errorf("signed in as %s", b.users[0])
	}
	d = to(t, b, contracts.RouteFormatFlat, nil)
	if err := d.Send(context.Background(), []egress.Message{m, {Topic: "plant-1/gone"}}); err != nil {
		t.Fatal(err)
	}
	if got := b.received()[2:]; !slices.Contains(got, `plant-1/a {"path":"plant-1/a","value":9223372036854775807,"ts":"2026-12-29T10:00:00Z","quality":"good"} q1 retain=true`) ||
		!slices.Contains(got, "plant-1/gone  q1 retain=true") {
		t.Errorf("flat: %q", got)
	}
}

// Many at once would be free to overtake each other. For one tag that would
// leave an old value retained over a newer one.
func TestEachTagStaysInOrder(t *testing.T) {
	b := newBroker(t)
	d := to(t, b, contracts.RouteFormatFlat, nil)
	var batch []egress.Message
	for i := range 300 {
		batch = append(batch, value(fmt.Sprintf("tag%d", i%7), fmt.Sprint(i)))
	}
	if err := d.Send(context.Background(), batch); err != nil {
		t.Fatal(err)
	}
	last, count := map[string]int{}, 0
	for _, got := range b.received() {
		topic, body, _ := strings.Cut(got, " ")
		var v int
		fmt.Sscanf(body[strings.Index(body, `"value":`):], `"value":%d`, &v)
		if v < last[topic] {
			t.Fatalf("%s: %d after %d", topic, v, last[topic])
		}
		last[topic], count = v, count+1
	}
	if count != 300 {
		t.Errorf("%d of 300 arrived", count)
	}
}

func TestWhatABrokersAnswerMeans(t *testing.T) {
	b := newBroker(t)
	b.largest = 200
	b.refuse = map[string]byte{"format": 0x99, "name": 0x90, "forbidden": 0x87, "quota": 0x97}
	d := to(t, b, contracts.RouteFormatFlat, nil)
	for topic, refused := range map[string]bool{"format": true, "name": true, "forbidden": false, "quota": false, strings.Repeat("long", 40): true} {
		err := d.Send(context.Background(), []egress.Message{value(topic, "1")})
		if err == nil || isRefused(err) != refused {
			t.Errorf("%s: %v (refused %v, want %v)", topic, err, isRefused(err), refused)
		}
	}
	// One that is refused among others does not hide that the rest is fine.
	if err := d.Send(context.Background(), []egress.Message{value("ok", "1"), value("name", "1")}); !isRefused(err) {
		t.Errorf("a batch with one: %v", err)
	}
	// Both kinds of no in one batch: the message is not to blame.
	if err := d.Send(context.Background(), []egress.Message{value("name", "1"), value("forbidden", "1")}); isRefused(err) || err == nil {
		t.Errorf("a batch with both: %v", err)
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.connected != 1 {
		t.Errorf("it connected %d times", b.connected)
	}
}

func TestABrokerThatDropsTheConnectionIsConnectedToAgain(t *testing.T) {
	b := newBroker(t)
	d := to(t, b, contracts.RouteFormatFlat, nil)
	if err := d.Send(context.Background(), []egress.Message{value("a", "1")}); err != nil {
		t.Fatal(err)
	}
	b.drop()
	started := time.Now()
	defer func() {
		if took := time.Since(started); took > 2*time.Second {
			t.Errorf("it took %v to notice", took)
		}
	}()
	var err error
	for range 3 { // the first can find the old connection not yet known to be gone
		if err = d.Send(context.Background(), []egress.Message{value("a", "2")}); err == nil {
			break
		}
		if isRefused(err) {
			t.Fatalf("a lost connection was blamed on the message: %v", err)
		}
	}
	if err != nil {
		t.Error(err)
	}
}

func TestABrokerThatSaysNoIsQuotedWithoutThePassword(t *testing.T) {
	b := newBroker(t)
	b.connect = packets.ConnackBadUsernameOrPassword
	_, password, text := sealed(t)
	name := "uns"
	d := to(t, b, contracts.RouteFormatFlat, func(m *contracts.MqttDestination) { m.Username, m.PasswordSealed = &name, &text })
	err := d.Check(context.Background())
	if err == nil || !strings.Contains(err.Error(), "bad user name or password") || strings.Contains(err.Error(), password) {
		t.Errorf("got %v", err)
	}
	if err := d.Send(context.Background(), []egress.Message{value("a", "1")}); err == nil || isRefused(err) {
		t.Errorf("sending: %v", err)
	}
}

func TestABrokerWithoutRetainedMessagesGetsThemAnyway(t *testing.T) {
	b := newBroker(t)
	b.noRetain = true
	if err := to(t, b, contracts.RouteFormatFlat, nil).Send(context.Background(), []egress.Message{value("a", "1")}); err != nil {
		t.Fatal(err)
	}
	if got := b.received(); len(got) != 1 || !strings.HasSuffix(got[0], "retain=false") {
		t.Errorf("got %q", got)
	}
}

func TestNothingIsSentUnencryptedUnlessSomebodyAcceptedIt(t *testing.T) {
	for _, d := range []contracts.Destination{
		{Kind: contracts.DestinationKindMqtt, Mqtt: &contracts.MqttDestination{Broker: "mqtt://b"}},
		{Kind: contracts.DestinationKindWebhook, Webhook: &contracts.WebhookDestination{Url: "http://b"}},
	} {
		if _, err := Open(d, contracts.RouteFormatFlat, seal.Key{}); err == nil || !strings.Contains(err.Error(), "not encrypted") {
			t.Errorf("%s: %v", d.Kind, err)
		}
	}
}

func TestAPasswordThatCannotBeOpenedSaysSo(t *testing.T) {
	_, _, text := sealed(t)
	name := "uns"
	_, err := Open(contracts.Destination{Kind: contracts.DestinationKindMqtt,
		Mqtt: &contracts.MqttDestination{Broker: "mqtts://b", Username: &name, PasswordSealed: &text}}, contracts.RouteFormatFlat, seal.Key{})
	if err == nil || !strings.Contains(err.Error(), "key") {
		t.Errorf("got %v", err)
	}
}
