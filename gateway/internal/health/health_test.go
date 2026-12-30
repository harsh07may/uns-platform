package health

import (
	"encoding/json"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"uns/gateway/internal/buffer"
	"uns/gateway/internal/contracts"
)

// The last will is published by the broker when the gateway dies without
// saying goodbye, so it has to be a valid health message: a consumer cannot
// treat a malformed will as "offline".
func TestWillPayloadIsOfflineHealth(t *testing.T) {
	topic, payload := Will("gw1")

	if want := "_meta/gw1/health"; topic != want {
		t.Errorf("will topic = %q, want %q", topic, want)
	}
	if err := contracts.ValidateBytes("health", payload); err != nil {
		t.Fatalf("will payload does not match the health schema: %v\n%s", err, payload)
	}

	var h contracts.Health
	if err := json.Unmarshal(payload, &h); err != nil {
		t.Fatalf("decode will payload: %v", err)
	}
	if h.Status != contracts.HealthStatusOffline {
		t.Errorf("will status = %q, want offline", h.Status)
	}
}

func TestOnlinePayloadValidates(t *testing.T) {
	m := NewMetrics()
	sources := map[string]SourceState{
		"plc1": {Connected: true, Since: time.Now().UTC()},
		"plc2": {Connected: false, Since: time.Now().UTC(), Error: "connection refused"},
	}

	payload, err := OnlinePayload("gw1", m, sources, 7)
	if err != nil {
		t.Fatalf("OnlinePayload: %v", err)
	}
	if err := contracts.ValidateBytes("health", payload); err != nil {
		t.Fatalf("health payload does not match the schema: %v\n%s", err, payload)
	}

	var h contracts.Health
	if err := json.Unmarshal(payload, &h); err != nil {
		t.Fatalf("decode: %v", err)
	}
	if h.Status != contracts.HealthStatusOnline {
		t.Errorf("status = %q, want online", h.Status)
	}
	if len(h.Sources) != 2 {
		t.Errorf("sources has %d entries, want 2", len(h.Sources))
	}
	if e := h.Sources["plc2"].Error; e == nil || *e != "connection refused" {
		t.Errorf("plc2 does not say why it is down: %v", e)
	}
	if h.Sources["plc1"].Error != nil {
		t.Errorf("plc1 is connected and gives a reason: %q", *h.Sources["plc1"].Error)
	}
	if h.Sources["plc1"].Connected != true {
		t.Error("plc1 should be reported connected")
	}
	if h.ConfigRevision == nil || *h.ConfigRevision != 7 {
		t.Errorf("config_revision = %v, want 7", h.ConfigRevision)
	}
}

// A person fixing a device watches the reason change. Ten seconds is long.
func TestANewReasonIsPublishedAtOnce(t *testing.T) {
	since := time.Now().UTC()
	one := map[string]SourceState{"plc1": {Since: since, Error: "no such host"}}
	other := map[string]SourceState{"plc1": {Since: since, Error: "connection refused"}}
	if fingerprint(one) == fingerprint(other) {
		t.Error("a changed reason waits for the next report")
	}
}

func TestSnapshotValidatesAgainstMetricsSchema(t *testing.T) {
	m := NewMetrics()
	m.IncPublished(5)
	m.ObserveLatency(42 * time.Millisecond)
	m.SetBuffer(buffer.Stats{Depth: 3, Bytes: 4096, Dropped: 1})
	m.ObserveSkew(12 * time.Millisecond)

	payload, err := json.Marshal(m.Snapshot())
	if err != nil {
		t.Fatalf("marshal snapshot: %v", err)
	}
	if err := contracts.ValidateBytes("metrics", payload); err != nil {
		t.Fatalf("snapshot does not match the metrics schema: %v\n%s", err, payload)
	}
}

func TestSnapshotCarriesEveryMetricName(t *testing.T) {
	m := NewMetrics()
	m.IncPublished(5)
	m.ObserveLatency(42 * time.Millisecond)
	m.SetBuffer(buffer.Stats{Depth: 3, Bytes: 4096, Dropped: 1})
	m.ObserveSkew(12 * time.Millisecond)

	got := m.Snapshot().Values
	for _, name := range []string{
		"published_total",
		"publish_latency_p95_ms",
		"buffer_depth",
		"buffer_bytes",
		"buffer_dropped_total",
		"clock_skew_ms_max",
	} {
		if _, ok := got[name]; !ok {
			t.Errorf("snapshot is missing %q", name)
		}
	}
	if got["published_total"] != 5 {
		t.Errorf("published_total = %v, want 5", got["published_total"])
	}
	if got["buffer_depth"] != 3 {
		t.Errorf("buffer_depth = %v, want 3", got["buffer_depth"])
	}
	if got["buffer_dropped_total"] != 1 {
		t.Errorf("buffer_dropped_total = %v, want 1", got["buffer_dropped_total"])
	}
}

// The MVP target is a p95 publish latency under one second, so the figure the
// gateway reports has to be the real p95 and not an average.
func TestP95OverWindow(t *testing.T) {
	m := NewMetrics()
	for i := 1; i <= 100; i++ {
		m.ObserveLatency(time.Duration(i) * time.Millisecond)
	}

	got := m.Snapshot().Values["publish_latency_p95_ms"]
	if got < 94 || got > 96 {
		t.Errorf("p95 = %v ms, want 95 +/- 1", got)
	}
}

// The window is what makes the figure useful: a slow minute an hour ago must
// not keep the reported p95 high forever.
func TestP95ForgetsOldObservations(t *testing.T) {
	m := NewMetrics()
	now := time.Now()
	m.now = func() time.Time { return now }

	for i := 0; i < 50; i++ {
		m.ObserveLatency(5 * time.Second)
	}
	if got := m.Snapshot().Values["publish_latency_p95_ms"]; got < 4000 {
		t.Fatalf("p95 = %v ms immediately after slow observations, want about 5000", got)
	}

	// Step past the window.
	now = now.Add(11 * time.Second)
	for i := 0; i < 50; i++ {
		m.ObserveLatency(10 * time.Millisecond)
	}

	if got := m.Snapshot().Values["publish_latency_p95_ms"]; got > 50 {
		t.Errorf("p95 = %v ms after the slow observations aged out, want about 10", got)
	}
}

// Clock skew is reported as the worst case in the window, because one badly
// skewed source is what an operator needs to see.
func TestSkewReportsTheWindowMaximum(t *testing.T) {
	m := NewMetrics()
	now := time.Now()
	m.now = func() time.Time { return now }

	m.ObserveSkew(10 * time.Millisecond)
	m.ObserveSkew(250 * time.Millisecond)
	m.ObserveSkew(30 * time.Millisecond)

	if got := m.Snapshot().Values["clock_skew_ms_max"]; got != 250 {
		t.Errorf("clock_skew_ms_max = %v, want 250", got)
	}

	now = now.Add(11 * time.Second)
	m.ObserveSkew(15 * time.Millisecond)
	if got := m.Snapshot().Values["clock_skew_ms_max"]; got != 15 {
		t.Errorf("clock_skew_ms_max = %v after the window moved on, want 15", got)
	}
}

func TestMetricsHandlerServesPrometheusText(t *testing.T) {
	m := NewMetrics()
	m.IncPublished(7)
	m.ObserveLatency(12 * time.Millisecond)
	m.SetBuffer(buffer.Stats{Depth: 2, Bytes: 1024, Dropped: 3})

	req := httptest.NewRequest("GET", "/metrics", nil)
	rec := httptest.NewRecorder()
	m.Handler().ServeHTTP(rec, req)

	if rec.Code != 200 {
		t.Fatalf("status %d, want 200", rec.Code)
	}
	body := rec.Body.String()
	for _, name := range []string{
		"published_total",
		"publish_latency_p95_ms",
		"buffer_depth",
		"buffer_bytes",
		"buffer_dropped_total",
		"clock_skew_ms_max",
	} {
		if !strings.Contains(body, name) {
			t.Errorf("/metrics does not mention %q\n%s", name, body)
		}
	}
	if !strings.Contains(body, "published_total 7") {
		t.Errorf("/metrics does not report published_total 7\n%s", body)
	}
}

// Counters must not go backwards across a scrape, and published_total is what
// a drill compares against the number of rows stored.
func TestPublishedTotalAccumulates(t *testing.T) {
	m := NewMetrics()
	m.IncPublished(3)
	m.IncPublished(4)

	if got := m.Snapshot().Values["published_total"]; got != 7 {
		t.Errorf("published_total = %v, want 7", got)
	}
}
