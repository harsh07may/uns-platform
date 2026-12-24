package mqttin_test

import (
	"context"
	"strings"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/mqttin"
)

// Somebody is watching a connection test. A broker that has said no is an
// answer, and retrying until the time runs out turns "wrong password" into "it
// did not answer", which sends them to look at the address.
func TestABrokerThatRefusesIsReportedAtOnce(t *testing.T) {
	for name, tc := range map[string]struct {
		connAck, subAck byte
		want            string
	}{
		"wrong password": {connAck: 0x86, want: "bad user name or password"},
		"not authorised": {connAck: 0x87, want: "not authorized"},
		"another reason": {connAck: 0x9f, want: "0x9f"},
		"the topic":      {subAck: 0x87, want: `refused to send "plant/#"`},
	} {
		t.Run(name, func(t *testing.T) {
			broker := newFakeBroker(t)
			broker.mu.Lock()
			broker.connAckReason, broker.subAckReason = tc.connAck, tc.subAck
			broker.mu.Unlock()

			ctx, cancel := context.WithTimeout(context.Background(), 6*time.Second)
			defer cancel()
			began := time.Now()
			err := mqttin.Driver{AllowInsecure: true}.Check(ctx, contracts.DiscoveryRequest{
				CorrelationId: "c", GatewayId: "edge", SourceId: "test",
				Protocol: contracts.DiscoveryRequestProtocolMqtt,
				Mqtt:     &contracts.MqttConnection{BrokerUrl: broker.url(), TopicFilter: "plant/#"},
			})
			if err == nil || !strings.Contains(err.Error(), tc.want) {
				t.Fatalf("got %v, want it to say %q", err, tc.want)
			}
			if took := time.Since(began); took > 3*time.Second {
				t.Errorf("it took %s to say so", took)
			}
		})
	}
}
