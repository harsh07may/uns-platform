//go:build e2e

// Tests against the running gateway container: its metrics endpoint, and the
// last will the broker publishes when the gateway dies without warning.
package e2e

import (
	"context"
	"crypto/tls"
	"encoding/json"
	"fmt"
	"strings"
	"testing"
	"time"

	"github.com/eclipse/paho.golang/packets"
	"github.com/eclipse/paho.golang/paho"
)

// TestMetricsEndpoint checks that the gateway reports itself in Prometheus
// text format, which is how its throughput and buffer depth are watched
// without running a Prometheus server.
func TestMetricsEndpoint(t *testing.T) {
	body, ok := httpGet(t, metricsURL)
	if !ok {
		t.Fatalf("GET %s (run `make stack-up`)", metricsURL)
	}

	for _, name := range []string{
		"published_total",
		"publish_latency_p95_ms",
		"buffer_depth",
		"buffer_bytes",
		"buffer_dropped_total",
		"clock_skew_ms_max",
	} {
		if !strings.Contains(body, name) {
			t.Errorf("/metrics does not report %q", name)
		}
	}
}

// TestWillFiresOnKill is the case a gateway cannot report itself: power loss,
// or the process killed outright. Without the will the broker would keep
// serving a stale "online" health message and nothing would notice the gateway
// had gone.
func TestWillFiresOnKill(t *testing.T) {
	const topic = "_meta/gw1/health"

	// Make sure the gateway is up and has said so, or the test could pass on a
	// stale offline message from an earlier run.
	waitForHealth(t, topic, "online", 60*time.Second)

	compose(t, "kill", "-s", "SIGKILL", "gateway")
	t.Cleanup(func() { compose(t, "up", "-d", "gateway") })

	waitForHealth(t, topic, "offline", 60*time.Second)
}

// waitForHealth subscribes to a retained health topic and waits for the status
// it is given. Each attempt uses a fresh session so the retained message is
// delivered again rather than relying on one that arrived earlier.
func waitForHealth(t *testing.T, topic, want string, timeout time.Duration) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	var last string

	for time.Now().Before(deadline) {
		status, ok := readRetainedStatus(t, topic)
		if ok {
			last = status
			if status == want {
				return
			}
		}
		time.Sleep(500 * time.Millisecond)
	}
	t.Fatalf("%s did not reach status %q within %s (last seen %q)",
		topic, want, timeout, last)
}

// readRetainedStatus connects, subscribes and reports the retained status, if
// one arrives promptly.
func readRetainedStatus(t *testing.T, topic string) (string, bool) {
	t.Helper()

	conn, err := tls.Dial("tcp", brokerAddr, tlsConfigFor(t, "tester"))
	if err != nil {
		return "", false
	}
	defer conn.Close()

	got := make(chan string, 1)
	c := paho.NewClient(paho.ClientConfig{
		Conn: packets.NewThreadSafeConn(conn),
		OnPublishReceived: []func(paho.PublishReceived) (bool, error){
			func(pr paho.PublishReceived) (bool, error) {
				var h struct{ Status string }
				if err := json.Unmarshal(pr.Packet.Payload, &h); err == nil {
					select {
					case got <- h.Status:
					default:
					}
				}
				return true, nil
			},
		},
	})

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if _, err := c.Connect(ctx, &paho.Connect{
		ClientID:   fmt.Sprintf("health-reader-%d", time.Now().UnixNano()),
		CleanStart: true,
		KeepAlive:  30,
	}); err != nil {
		return "", false
	}
	defer func() { _ = c.Disconnect(&paho.Disconnect{ReasonCode: 0}) }()

	if _, err := c.Subscribe(ctx, &paho.Subscribe{
		Subscriptions: []paho.SubscribeOptions{{Topic: topic, QoS: 1}},
	}); err != nil {
		return "", false
	}

	select {
	case status := <-got:
		return status, true
	case <-time.After(3 * time.Second):
		return "", false
	}
}
