//go:build e2e

// Tests against the running gateway container: its metrics endpoint, and the
// last will the broker publishes when the gateway dies without warning.
package e2e

import (
	"context"
	"crypto/tls"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os/exec"
	"strings"
	"testing"
	"time"

	"github.com/eclipse/paho.golang/packets"
	"github.com/eclipse/paho.golang/paho"
)

const metricsURL = "http://localhost:9101/metrics"

// TestMetricsEndpoint checks that the gateway reports itself in Prometheus
// text format, which is how its throughput and buffer depth are watched
// without running a Prometheus server.
func TestMetricsEndpoint(t *testing.T) {
	body := get(t, metricsURL)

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

func get(t *testing.T, url string) string {
	t.Helper()
	req, err := http.NewRequest("GET", url, nil)
	if err != nil {
		t.Fatalf("build request: %v", err)
	}
	// The gateway is on localhost; an HTTP proxy in the environment must not
	// be consulted for it.
	client := &http.Client{
		Timeout:   10 * time.Second,
		Transport: &http.Transport{Proxy: nil},
	}
	resp, err := client.Do(req)
	if err != nil {
		t.Fatalf("GET %s (run `make stack-up`): %v", url, err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != 200 {
		t.Fatalf("GET %s: status %d", url, resp.StatusCode)
	}
	b, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("read %s: %v", url, err)
	}
	return string(b)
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

	cmd := exec.Command("docker", "compose", "-f", composeFile, "kill",
		"-s", "SIGKILL", "gateway")
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("SIGKILL the gateway: %v\n%s", err, out)
	}
	t.Cleanup(func() {
		restart := exec.Command("docker", "compose", "-f", composeFile, "up", "-d", "gateway")
		if out, err := restart.CombinedOutput(); err != nil {
			t.Errorf("restart the gateway: %v\n%s", err, out)
		}
	})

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
