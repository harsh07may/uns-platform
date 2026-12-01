//go:build e2e

// Drills for configuration deployment: a gateway must run what it is told,
// keep running it when a later revision is bad, and keep collecting after a
// restart even when it cannot reach the broker to be told again.
package e2e

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os/exec"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/eclipse/paho.golang/paho"
)

const (
	toxiproxyAPI    = "http://localhost:8474"
	desiredTopic    = "config/gw1/desired"
	reportedTopic   = "config/gw1/reported"
	rawTopicPattern = "raw/gw1/plc1/#"
)

// nextRevision is a revision that is certainly higher than any a previous run
// left in the retained desired message, which the gateway would otherwise
// ignore as old.
func nextRevision() int {
	return int(time.Now().Unix())
}

func desiredConfig(revision int, endpoint string) []byte {
	cfg := map[string]any{
		"revision":   revision,
		"gateway_id": "gw1",
		"sources": []any{map[string]any{
			"source_id":       "plc1",
			"endpoint":        endpoint,
			"security_policy": "None",
			"security_mode":   "None",
			"tags": []any{
				"ns=2;s=Machine.Running",
				"ns=2;s=Machine.Temperature",
				"ns=2;s=Machine.PartCount",
			},
			"sampling_interval_ms": 0,
			"queue_size":           100,
		}},
	}
	b, err := json.Marshal(cfg)
	if err != nil {
		panic(err)
	}
	return b
}

// deploy publishes a desired configuration, retained, as the tester identity.
func deploy(t *testing.T, payload []byte) {
	t.Helper()
	pub := connect(t, "tester", fmt.Sprintf("deployer-%d", time.Now().UnixNano()), true)

	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	resp, err := pub.Publish(ctx, &paho.Publish{
		Topic:   desiredTopic,
		QoS:     1,
		Retain:  true,
		Payload: payload,
	})
	if err != nil {
		t.Fatalf("publish desired: %v", err)
	}
	if resp != nil && resp.ReasonCode >= 0x80 {
		t.Fatalf("publish desired refused: reason 0x%02x", resp.ReasonCode)
	}
}

// waitForReport waits for the retained report to show a revision and status.
func waitForReport(t *testing.T, revision int, status string, timeout time.Duration) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	var lastRev int
	var lastStatus, lastErr string

	for time.Now().Before(deadline) {
		rev, st, errText, ok := readReport(t)
		if ok {
			lastRev, lastStatus, lastErr = rev, st, errText
			if rev == revision && st == status {
				return
			}
		}
		time.Sleep(500 * time.Millisecond)
	}
	t.Fatalf("%s did not report revision %d as %q within %s "+
		"(last seen revision %d, status %q, error %q)",
		reportedTopic, revision, status, timeout, lastRev, lastStatus, lastErr)
}

func readReport(t *testing.T) (revision int, status, errText string, ok bool) {
	t.Helper()
	got := make(chan [3]string, 1)

	sub := connect(t, "tester", fmt.Sprintf("report-reader-%d", time.Now().UnixNano()), true)
	sub.AddOnPublishReceived(func(pr paho.PublishReceived) (bool, error) {
		var r struct {
			Revision int    `json:"revision"`
			Status   string `json:"status"`
			Error    string `json:"error"`
		}
		if err := json.Unmarshal(pr.Packet.Payload, &r); err == nil {
			select {
			case got <- [3]string{strconv.Itoa(r.Revision), r.Status, r.Error}:
			default:
			}
		}
		return true, nil
	})

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if _, err := sub.Subscribe(ctx, &paho.Subscribe{
		Subscriptions: []paho.SubscribeOptions{{Topic: reportedTopic, QoS: 1}},
	}); err != nil {
		return 0, "", "", false
	}

	select {
	case v := <-got:
		rev, _ := strconv.Atoi(v[0])
		return rev, v[1], v[2], true
	case <-time.After(3 * time.Second):
		return 0, "", "", false
	}
}

// rawCounter subscribes to the gateway's raw namespace and counts what arrives.
type rawCounter struct {
	mu sync.Mutex
	n  int
}

func (c *rawCounter) count() int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.n
}

func watchRaw(t *testing.T) *rawCounter {
	t.Helper()
	counter := &rawCounter{}

	sub := connect(t, "tester", fmt.Sprintf("raw-watcher-%d", time.Now().UnixNano()), true)
	sub.AddOnPublishReceived(func(paho.PublishReceived) (bool, error) {
		counter.mu.Lock()
		counter.n++
		counter.mu.Unlock()
		return true, nil
	})

	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	if _, err := sub.Subscribe(ctx, &paho.Subscribe{
		Subscriptions: []paho.SubscribeOptions{{Topic: rawTopicPattern, QoS: 1}},
	}); err != nil {
		t.Fatalf("subscribe to %s: %v", rawTopicPattern, err)
	}
	return counter
}

// waitForRawFlow waits until new raw messages are arriving.
func waitForRawFlow(t *testing.T, counter *rawCounter, timeout time.Duration) {
	t.Helper()
	start := counter.count()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		if counter.count() > start+5 {
			return
		}
		time.Sleep(250 * time.Millisecond)
	}
	t.Fatalf("no new raw messages within %s (count stuck at %d)", timeout, counter.count())
}

// --- toxiproxy -------------------------------------------------------------

func addToxic(t *testing.T, name string) {
	t.Helper()
	body, _ := json.Marshal(map[string]any{
		"name":       name,
		"type":       "timeout",
		"stream":     "upstream",
		"toxicity":   1.0,
		"attributes": map[string]any{"timeout": 0},
	})
	req, err := http.NewRequest("POST", toxiproxyAPI+"/proxies/mosquitto/toxics",
		bytes.NewReader(body))
	if err != nil {
		t.Fatalf("build toxic request: %v", err)
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := noProxyClient().Do(req)
	if err != nil {
		t.Fatalf("add toxic (run `make stack-up`): %v", err)
	}
	defer resp.Body.Close()
	if resp.StatusCode >= 300 {
		t.Fatalf("add toxic: status %d", resp.StatusCode)
	}
	t.Cleanup(func() { removeToxic(t, name) })
}

func removeToxic(t *testing.T, name string) {
	t.Helper()
	req, err := http.NewRequest("DELETE",
		toxiproxyAPI+"/proxies/mosquitto/toxics/"+name, nil)
	if err != nil {
		return
	}
	resp, err := noProxyClient().Do(req)
	if err != nil {
		return
	}
	_ = resp.Body.Close()
}

func noProxyClient() *http.Client {
	return &http.Client{Timeout: 10 * time.Second, Transport: &http.Transport{Proxy: nil}}
}

// bufferDepth reads the gateway's buffer depth, reporting false while the
// endpoint is unreachable. A restarting container refuses connections for a
// moment, and treating that as a failure would make every restart drill flaky.
func bufferDepth(t *testing.T) (float64, bool) {
	t.Helper()
	req, err := http.NewRequest("GET", metricsURL, nil)
	if err != nil {
		t.Fatalf("build request: %v", err)
	}
	resp, err := noProxyClient().Do(req)
	if err != nil {
		return 0, false
	}
	defer resp.Body.Close()
	if resp.StatusCode != 200 {
		return 0, false
	}
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		return 0, false
	}
	for _, line := range strings.Split(string(body), "\n") {
		if !strings.HasPrefix(line, "buffer_depth ") {
			continue
		}
		v, err := strconv.ParseFloat(
			strings.TrimSpace(strings.TrimPrefix(line, "buffer_depth ")), 64)
		if err != nil {
			return 0, false
		}
		return v, true
	}
	return 0, false
}

func restartGateway(t *testing.T) {
	t.Helper()
	cmd := exec.Command("docker", "compose", "-f", composeFile, "restart", "gateway")
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("restart the gateway: %v\n%s", err, out)
	}
}

// --- tests -----------------------------------------------------------------

// A configuration deployed over MQTT must be applied and reported, and must
// survive a restart that happens while the broker is unreachable: that is the
// case the last-good cache exists for, and without it a gateway rebooting
// during an outage would collect nothing.
func TestDeployThenRestartUsesLastGood(t *testing.T) {
	revision := nextRevision()
	raw := watchRaw(t)

	deploy(t, desiredConfig(revision, "opc.tcp://testserver:4840"))
	waitForReport(t, revision, "applied", 90*time.Second)
	waitForRawFlow(t, raw, 60*time.Second)

	// Cut the gateway's path to the broker, then restart it. It cannot be told
	// anything now, so whatever it collects comes from the cache on disk.
	addToxic(t, "deploy-cut")
	restartGateway(t)

	waitFor(t, 120*time.Second, "the gateway to buffer while it cannot publish", func() bool {
		depth, ok := bufferDepth(t)
		return ok && depth > 0
	})

	// Restore the link: the backlog drains and data flows again.
	removeToxic(t, "deploy-cut")
	waitFor(t, 120*time.Second, "the buffer to drain after the link is restored", func() bool {
		depth, ok := bufferDepth(t)
		return ok && depth == 0
	})
	waitForRawFlow(t, raw, 60*time.Second)
}

// A later revision that cannot be brought up must be reported failed and must
// leave the working one running. A bad deploy taking a line down is the
// failure this guards against.
func TestBadRevisionKeepsDataFlowing(t *testing.T) {
	good := nextRevision()
	raw := watchRaw(t)

	deploy(t, desiredConfig(good, "opc.tcp://testserver:4840"))
	waitForReport(t, good, "applied", 90*time.Second)
	waitForRawFlow(t, raw, 60*time.Second)

	// An endpoint that nothing is listening on.
	bad := good + 1
	deploy(t, desiredConfig(bad, "opc.tcp://testserver:4999"))
	waitForReport(t, bad, "failed", 120*time.Second)

	// The good revision's data is still arriving.
	waitForRawFlow(t, raw, 60*time.Second)

	// Leave the stack on a working configuration for whatever runs next.
	final := bad + 1
	deploy(t, desiredConfig(final, "opc.tcp://testserver:4840"))
	waitForReport(t, final, "applied", 90*time.Second)
}

// waitFor polls until cond holds.
func waitFor(t *testing.T, timeout time.Duration, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(500 * time.Millisecond)
	}
	t.Fatalf("timed out after %s waiting for %s", timeout, what)
}
