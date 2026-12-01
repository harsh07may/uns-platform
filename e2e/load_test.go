//go:build e2e

// Sustained load: the MVP target is 1,000 tag changes a second per gateway,
// with a publish latency p95 under one second and a buffer that does not grow.
package e2e

import (
	"encoding/json"
	"fmt"
	"sync"
	"testing"
	"time"
)

// loadDuration is how long TestSustained1000PerSecond runs. Two minutes by
// default, as CI does; E2E_LOAD=10m runs the longer local check the plan asks
// for before release.
func loadDuration(t *testing.T) time.Duration {
	t.Helper()
	return envDuration(t, "E2E_LOAD", 2*time.Minute)
}

// sample is one reading of the gateway's metrics message.
type sample struct {
	latencyP95 float64
	depth      float64
}

// collectMetrics records every metrics message the gateway publishes, which is
// what the thresholds are judged against: the figures the gateway itself
// reports, not ones the test computes.
func collectMetrics(t *testing.T) func() []sample {
	t.Helper()
	var mu sync.Mutex
	var samples []sample

	subscribeJSON(t, gwMetricsTopic, fmt.Sprintf("load-%d", time.Now().UnixNano()),
		func(_ string, payload []byte) {
			var m struct {
				Values map[string]float64 `json:"values"`
			}
			if err := json.Unmarshal(payload, &m); err != nil {
				return
			}
			mu.Lock()
			samples = append(samples, sample{
				latencyP95: m.Values["publish_latency_p95_ms"],
				depth:      m.Values["buffer_depth"],
			})
			mu.Unlock()
		})

	return func() []sample {
		mu.Lock()
		defer mu.Unlock()
		return append([]sample(nil), samples...)
	}
}

// TestMetricsTopicCarriesBufferDepth keeps the metrics topic covered now that
// waitDepthZero reads the HTTP endpoint instead. The topic is what a consumer
// without access to the gateway's port sees.
func TestMetricsTopicCarriesBufferDepth(t *testing.T) {
	read := collectMetrics(t)
	waitFor(t, 60*time.Second, "a metrics message on the topic", func() bool {
		return len(read()) > 0
	})
	for _, s := range read() {
		if s.depth < 0 {
			t.Errorf("metrics message reported a negative buffer depth: %v", s.depth)
		}
	}
}

// TestSustained1000PerSecond runs the 1,000 tag scenario and holds the gateway
// to its targets throughout: every metrics message must report a p95 under a
// second and a buffer under 2,000 messages.
//
// A buffer that keeps growing is the signal that matters most: it means the
// gateway is collecting faster than it can publish, and the only question left
// is how long until the cap drops data.
func TestSustained1000PerSecond(t *testing.T) {
	duration := loadDuration(t)
	useScenario(t, "load-1000.json")
	deployConfig(t, nextRevision(), "load-1000.json")

	read := collectMetrics(t)

	// Let the first configuration settle before judging anything: the gateway
	// is still subscribing a thousand monitored items.
	time.Sleep(20 * time.Second)
	publishedBefore, ok := gatewayMetric(t, "published_total")
	if !ok {
		t.Fatal("could not read published_total before the run")
	}
	read() // discard the settling period
	settled := collectMetrics(t)

	t.Logf("holding 1,000 changes/s for %s", duration)
	time.Sleep(duration)

	samples := settled()
	if len(samples) < 3 {
		t.Fatalf("only %d metrics messages in %s; the gateway publishes one every "+
			"10 s, so something is wrong with it or with the subscription",
			len(samples), duration)
	}

	var worstLatency, worstDepth float64
	for _, s := range samples {
		if s.latencyP95 > worstLatency {
			worstLatency = s.latencyP95
		}
		if s.depth > worstDepth {
			worstDepth = s.depth
		}
	}
	t.Logf("%d metrics messages: worst p95 %.0f ms, worst buffer depth %.0f",
		len(samples), worstLatency, worstDepth)

	// The load has to have actually happened. Every threshold below passes
	// trivially if the gateway is moving ten messages a second -- a scenario
	// that failed to load, a configuration that subscribed to one tag, a dead
	// test server -- so the headline test for the headline number was green
	// whether or not the number was met.
	publishedAfter, ok := gatewayMetric(t, "published_total")
	if !ok {
		t.Fatal("could not read published_total after the run")
	}
	published := publishedAfter - publishedBefore
	wantAtLeast := 0.9 * 1000 * duration.Seconds()
	rate := published / duration.Seconds()
	t.Logf("published %.0f messages in %s (%.0f msg/s)", published, duration, rate)
	if published < wantAtLeast {
		t.Errorf("published %.0f messages in %s (%.0f msg/s), want at least "+
			"%.0f: the 1,000 changes/s load did not run, so the latency and "+
			"buffer figures below mean nothing",
			published, duration, rate, wantAtLeast)
	}

	if worstLatency >= 1000 {
		t.Errorf("publish latency p95 reached %.0f ms, want under 1000 ms", worstLatency)
	}
	if worstDepth >= 2000 {
		t.Errorf("buffer depth reached %.0f, want under 2000: the gateway is not "+
			"keeping up with the source", worstDepth)
	}

	// Under sustained load nothing may be dropped or duplicated either.
	if dropped, ok := gatewayMetric(t, "buffer_dropped_total"); ok && dropped > 0 {
		t.Errorf("the gateway dropped %.0f messages at the buffer cap", dropped)
	}
	if dupes := duplicateCount(t); dupes != 0 {
		t.Errorf("%d duplicate rows stored under sustained load", dupes)
	}
}
