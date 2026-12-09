//go:build e2e

// Drills for configuration deployment: a gateway must run what it is told,
// keep running it when a later revision is bad, and keep collecting after a
// restart even when it cannot reach the broker to be told again.
package e2e

import (
	"encoding/json"
	"fmt"
	"sync"
	"testing"
	"time"
)

// rawCounter counts raw messages arriving under the gateway's namespace.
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
	subscribeJSON(t, rawPrefix+"#",
		fmt.Sprintf("raw-watcher-%d", time.Now().UnixNano()),
		func(string, []byte) {
			counter.mu.Lock()
			counter.n++
			counter.mu.Unlock()
		})
	return counter
}

// waitForRawFlow waits until new raw messages are arriving.
func waitForRawFlow(t *testing.T, counter *rawCounter, timeout time.Duration) {
	t.Helper()
	start := counter.count()
	waitFor(t, timeout, "new raw messages", func() bool {
		return counter.count() > start+5
	})
}

// deployBadEndpoint publishes a revision pointing at a port nothing answers
// on, which is what a configuration that cannot be brought up looks like.
func deployBadEndpoint(t *testing.T, revision int) {
	t.Helper()
	claimRevision(t, revision)
	cfg := map[string]any{
		"revision":   revision,
		"gateway_id": gatewayID,
		"sources": []any{map[string]any{
			"source_id": sourceID,
			"protocol":  "opcua",
			"opcua": map[string]any{
				"endpoint":             "opc.tcp://testserver:4999",
				"security_policy":      "None",
				"security_mode":        "None",
				"tags":                 []any{"ns=2;s=Machine.Running"},
				"sampling_interval_ms": 0,
				"queue_size":           100,
			},
		}},
	}
	payload, err := json.Marshal(cfg)
	if err != nil {
		t.Fatalf("encode config: %v", err)
	}
	pub := connect(t, "tester", fmt.Sprintf("bad-deployer-%d", time.Now().UnixNano()), true)
	if code := publishPayload(t, pub, desiredTopic, payload, true); code >= 0x80 {
		t.Fatalf("publishing desired config: reason 0x%02x", code)
	}
}

// --- tests -----------------------------------------------------------------

// A configuration deployed over MQTT must be applied and reported, and must
// survive a restart that happens while the broker is unreachable: that is the
// case the last-good cache exists for, and without it a gateway rebooting
// during an outage would collect nothing.
func TestDeployThenRestartUsesLastGood(t *testing.T) {
	raw := watchRaw(t)
	deployConfig(t, nextRevision(), "basic.json")
	waitForRawFlow(t, raw, 60*time.Second)

	// Take the broker away, then restart the gateway. It cannot be told
	// anything now, so whatever it collects comes from the cache on disk.
	//
	// The broker is stopped rather than a proxied link stalled, because the
	// gateway connects straight to it: routing every connection through the
	// proxy halved throughput, so only the drill that needs a cuttable
	// mid-flight link does that.
	compose(t, "stop", "mosquitto")
	t.Cleanup(func() { compose(t, "start", "mosquitto") })
	compose(t, "restart", "gateway")

	waitFor(t, 120*time.Second, "the gateway to buffer while it cannot publish", func() bool {
		depth, ok := gatewayMetric(t, "buffer_depth")
		return ok && depth > 0
	})

	compose(t, "start", "mosquitto")
	waitForBroker(t, 180*time.Second)
	waitFor(t, 300*time.Second, "the buffer to drain after the broker returns", func() bool {
		depth, ok := gatewayMetric(t, "buffer_depth")
		return ok && depth == 0
	})
	waitForRawFlow(t, raw, 60*time.Second)
}

// A later revision that cannot be brought up must be reported failed and must
// leave the working one running. A bad deploy taking a line down is the
// failure this guards against.
func TestBadRevisionKeepsDataFlowing(t *testing.T) {
	raw := watchRaw(t)
	good := nextRevision()
	deployConfig(t, good, "basic.json")
	waitForRawFlow(t, raw, 60*time.Second)

	// Both from nextRevision, not good+1. All this test needs is "later", and
	// a derived revision is a number the suite's counter has not issued.
	bad := nextRevision()
	deployBadEndpoint(t, bad)
	waitForReport(t, bad, "failed", 150*time.Second)

	// The good revision's data is still arriving.
	waitForRawFlow(t, raw, 60*time.Second)

	// Leave the stack on a working configuration for whatever runs next.
	deployConfig(t, nextRevision(), "basic.json")
}
