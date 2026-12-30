package mqttin_test

import (
	"errors"
	"io"
	"net"
	"sync"
	"testing"
	"time"

	"github.com/eclipse/paho.golang/packets"
)

// A foreign MQTT broker, as far as this driver can tell.
//
// Real enough to connect to, subscribe on and be disconnected by: CONNECT ->
// CONNACK, SUBSCRIBE -> SUBACK, server-to-client PUBLISH, PINGREQ -> PINGRESP.
// It exists because the driver's job is to survive what a broker does --
// refusing a subscription, dropping the connection, sending a DISCONNECT --
// and none of that can be tested against an interface the driver does not use.
type fakeBroker struct {
	ln net.Listener

	mu sync.Mutex
	// subAckReason is what SUBSCRIBE is answered with. Anything at or above
	// 0x80 is a refusal.
	subAckReason byte
	// connAckReason is what CONNECT is answered with.
	connAckReason byte
	subscribed    []string
	clientIDs     []string
	usernames     []string
	passwords     []string
	conns         []net.Conn
	connected     int
	packetID      uint16
}

func newFakeBroker(t *testing.T) *fakeBroker {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("listen: %v", err)
	}
	b := &fakeBroker{ln: ln}
	go b.accept()
	t.Cleanup(func() {
		_ = ln.Close()
		b.dropAll()
	})
	return b
}

func (b *fakeBroker) url() string { return "mqtt://" + b.ln.Addr().String() }

func (b *fakeBroker) accept() {
	for {
		c, err := b.ln.Accept()
		if err != nil {
			return
		}
		go b.serve(c)
	}
}

func (b *fakeBroker) serve(c net.Conn) {
	defer func() { _ = c.Close() }()
	for {
		p, err := packets.ReadPacket(c)
		if err != nil {
			if !errors.Is(err, io.EOF) && !errors.Is(err, net.ErrClosed) {
				return
			}
			return
		}
		switch content := p.Content.(type) {
		case *packets.Connect:
			b.mu.Lock()
			b.clientIDs = append(b.clientIDs, content.ClientID)
			b.usernames = append(b.usernames, content.Username)
			b.passwords = append(b.passwords, string(content.Password))
			reason := b.connAckReason
			if reason == 0 {
				// Before the answer: whoever gets it may look at once.
				b.connected++
			}
			b.mu.Unlock()

			ack := packets.NewControlPacket(packets.CONNACK)
			ack.Content.(*packets.Connack).ReasonCode = reason
			if _, err := ack.WriteTo(c); err != nil {
				return
			}
			if reason >= 0x80 {
				return
			}
			b.mu.Lock()
			b.conns = append(b.conns, c)
			b.mu.Unlock()

		case *packets.Subscribe:
			b.mu.Lock()
			for _, s := range content.Subscriptions {
				b.subscribed = append(b.subscribed, s.Topic)
			}
			reason := b.subAckReason
			b.mu.Unlock()

			ack := packets.NewControlPacket(packets.SUBACK)
			sa := ack.Content.(*packets.Suback)
			sa.PacketID = content.PacketID
			sa.Reasons = []byte{reason}
			if _, err := ack.WriteTo(c); err != nil {
				return
			}

		case *packets.Pingreq:
			if _, err := packets.NewControlPacket(packets.PINGRESP).WriteTo(c); err != nil {
				return
			}

		case *packets.Disconnect:
			return

		case *packets.Puback:
			// The client acknowledging one of our QoS 1 publishes.
		}
	}
}

// publish sends one message to every connected client, as a broker delivering
// a subscription would. Filter matching is not modelled: a test subscribes to
// something that matches what it then publishes.
func (b *fakeBroker) publish(t *testing.T, topic string, payload []byte, retain bool) {
	t.Helper()
	b.mu.Lock()
	defer b.mu.Unlock()
	if len(b.conns) == 0 {
		t.Fatal("published with nothing connected; the test raced the driver")
	}
	for _, c := range b.conns {
		b.packetID++
		p := packets.NewControlPacket(packets.PUBLISH)
		pub := p.Content.(*packets.Publish)
		pub.Topic = topic
		pub.Payload = payload
		pub.QoS = 1
		pub.Retain = retain
		pub.PacketID = b.packetID
		if _, err := p.WriteTo(c); err != nil {
			t.Fatalf("publish to client: %v", err)
		}
	}
}

// disconnectAll sends a DISCONNECT, which is a broker shutting a client out
// rather than a cable being pulled.
func (b *fakeBroker) disconnectAll() {
	b.mu.Lock()
	defer b.mu.Unlock()
	for _, c := range b.conns {
		p := packets.NewControlPacket(packets.DISCONNECT)
		p.Content.(*packets.Disconnect).ReasonCode = 0x8B // server shutting down
		_, _ = p.WriteTo(c)
		_ = c.Close()
	}
	b.conns = nil
}

// dropAll closes the sockets without a DISCONNECT, which is the cable.
func (b *fakeBroker) dropAll() {
	b.mu.Lock()
	defer b.mu.Unlock()
	for _, c := range b.conns {
		_ = c.Close()
	}
	b.conns = nil
}

func (b *fakeBroker) refuseSubscriptions() {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.subAckReason = 0x87 // not authorized
}

func (b *fakeBroker) connections() int {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.connected
}

func (b *fakeBroker) subscriptions() []string {
	b.mu.Lock()
	defer b.mu.Unlock()
	return append([]string(nil), b.subscribed...)
}

func (b *fakeBroker) credentials() (ids, users, passwords []string) {
	b.mu.Lock()
	defer b.mu.Unlock()
	return append([]string(nil), b.clientIDs...),
		append([]string(nil), b.usernames...),
		append([]string(nil), b.passwords...)
}

// waitFor polls until cond holds, so a test says what it is waiting for rather
// than how long it guessed that would take.
func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(5 * time.Millisecond)
	}
	t.Fatalf("timed out waiting for %s", what)
}
