// Package health reports what the gateway is doing: a retained health message
// that doubles as the MQTT last will, a metrics message every ten seconds, and
// a Prometheus endpoint.
//
// The last will is the part that matters most. A gateway that loses power
// publishes nothing, so without a will the broker would keep serving a stale
// "online" health message forever and nothing would notice the gateway had
// gone.
package health

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"sort"
	"sync"
	"time"

	hdr "github.com/HdrHistogram/hdrhistogram-go"
	"github.com/prometheus/client_golang/prometheus"
	"github.com/prometheus/client_golang/prometheus/promhttp"

	"uns/gateway/internal/buffer"
	"uns/gateway/internal/contracts"
)

// Version is the build version reported in health. main overrides it at build
// time with -ldflags.
var Version = "0.1.0-dev"

// The latency percentile and the skew maximum look back over this window,
// which matches the metrics publishing interval so each message describes the
// period since the last one rather than the whole run.
//
// It is implemented as a ring of one-second buckets rather than two rotating
// halves: with two halves an observation could still be counted twenty seconds
// after it happened, and a slow burst would keep the reported p95 high long
// after things recovered. One extra bucket holds the current, partial second.
const (
	window      = 10 * time.Second
	bucketSize  = time.Second
	bucketCount = int(window/bucketSize) + 1
)

// Publisher is the subset of an MQTT client this package needs. Health
// publishes at QoS 1.
type Publisher interface {
	Publish(ctx context.Context, topic string, payload []byte, retain bool) error
}

// SourceState is one source's connection state, as health reports it.
type SourceState struct {
	Connected bool
	Since     time.Time
	// Error is why it is not connected, if that is known.
	Error string
	// LastValue is when it last sent something, if it has since this service
	// started. It is in the next report and is no reason to make one.
	LastValue time.Time
}

// Metrics collects what the gateway reports about itself.
//
// Latency is kept as a histogram over a sliding window rather than a running
// average, because the target is a p95 and an average hides exactly the tail
// the target is about.
type Metrics struct {
	mu sync.Mutex

	published uint64

	hist [bucketCount]*hdr.Histogram
	skew [bucketCount]time.Duration
	head int
	// headStart is the start of the second the head bucket covers.
	headStart time.Time

	depth   int
	bytes   int64
	dropped uint64

	// now is replaceable so tests can step past the window without sleeping.
	now func() time.Time
}

func NewMetrics() *Metrics {
	m := &Metrics{now: time.Now}
	for i := range m.hist {
		m.hist[i] = newHistogram()
	}
	m.headStart = m.now().Truncate(bucketSize)
	return m
}

// newHistogram covers one microsecond to ten minutes with three significant
// figures, which is ample for a target expressed in milliseconds.
func newHistogram() *hdr.Histogram {
	return hdr.New(1, int64(10*time.Minute/time.Microsecond), 3)
}

// advanceLocked moves the ring forward to the current second, clearing the
// buckets that have been passed so nothing older than the window is counted.
func (m *Metrics) advanceLocked() {
	now := m.now()
	elapsed := now.Sub(m.headStart)
	if elapsed < bucketSize {
		return
	}
	steps := int(elapsed / bucketSize)
	if steps >= bucketCount {
		// Nothing in the ring is still in the window.
		for i := range m.hist {
			m.hist[i].Reset()
			m.skew[i] = 0
		}
		m.head = 0
		m.headStart = now.Truncate(bucketSize)
		return
	}
	for i := 0; i < steps; i++ {
		m.head = (m.head + 1) % bucketCount
		m.hist[m.head].Reset()
		m.skew[m.head] = 0
	}
	m.headStart = m.headStart.Add(time.Duration(steps) * bucketSize)
}

func (m *Metrics) ObserveLatency(d time.Duration) {
	if d < 0 {
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	m.advanceLocked()
	// RecordValue only fails when the value is outside the histogram's range,
	// which for a latency over ten minutes means the figure is already beyond
	// anything the target cares about.
	_ = m.hist[m.head].RecordValue(d.Microseconds())
}

func (m *Metrics) IncPublished(n int) {
	if n <= 0 {
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	m.published += uint64(n)
}

func (m *Metrics) SetBuffer(s buffer.Stats) {
	m.mu.Lock()
	defer m.mu.Unlock()
	m.depth, m.bytes, m.dropped = s.Depth, s.Bytes, s.Dropped
}

// ObserveSkew records |gateway time - source time| for one sample. The worst
// case in the window is reported, because one badly skewed source is what an
// operator needs to see.
func (m *Metrics) ObserveSkew(d time.Duration) {
	if d < 0 {
		d = -d
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	m.advanceLocked()
	if d > m.skew[m.head] {
		m.skew[m.head] = d
	}
}

// LatencyP95 is the 95th percentile publish latency over the window.
func (m *Metrics) LatencyP95() time.Duration {
	m.mu.Lock()
	defer m.mu.Unlock()
	return m.latencyP95Locked()
}

func (m *Metrics) latencyP95Locked() time.Duration {
	m.advanceLocked()
	merged := newHistogram()
	for _, h := range m.hist {
		// Merge only fails for values outside the target's range, and every
		// bucket has the same bounds as the merge target.
		_ = merged.Merge(h)
	}
	if merged.TotalCount() == 0 {
		return 0
	}
	return time.Duration(merged.ValueAtQuantile(95)) * time.Microsecond
}

func (m *Metrics) skewMaxLocked() time.Duration {
	m.advanceLocked()
	var worst time.Duration
	for _, s := range m.skew {
		if s > worst {
			worst = s
		}
	}
	return worst
}

// Snapshot is the metrics message published to _meta/<gateway-id>/metrics.
func (m *Metrics) Snapshot() contracts.Metrics {
	m.mu.Lock()
	defer m.mu.Unlock()

	return contracts.Metrics{
		Ts: m.now().UTC(),
		Values: map[string]float64{
			"published_total":        float64(m.published),
			"publish_latency_p95_ms": msOf(m.latencyP95Locked()),
			"buffer_depth":           float64(m.depth),
			"buffer_bytes":           float64(m.bytes),
			"buffer_dropped_total":   float64(m.dropped),
			"clock_skew_ms_max":      msOf(m.skewMaxLocked()),
		},
	}
}

func msOf(d time.Duration) float64 {
	return float64(d.Microseconds()) / 1000.0
}

// exported describes every metric the endpoint serves, in order, with the
// Prometheus type its name claims to be.
//
// The type matters as much as the name. These were all registered as gauges,
// including the two _total names, and a counter served as a gauge makes rate()
// and increase() quietly wrong for whoever builds the first dashboard on it --
// a reset to zero on restart reads as a real drop rather than a reset.
var exported = []struct {
	name string
	help string
	kind prometheus.ValueType
}{
	{"published_total", "Messages acknowledged by the broker since start.", prometheus.CounterValue},
	{"publish_latency_p95_ms", "95th percentile time from sample to PUBACK, over the last 10 s.", prometheus.GaugeValue},
	{"buffer_depth", "Messages waiting in the write-ahead buffer.", prometheus.GaugeValue},
	{"buffer_bytes", "Bytes held in the write-ahead buffer.", prometheus.GaugeValue},
	{"buffer_dropped_total", "Messages dropped because the buffer reached its cap.", prometheus.CounterValue},
	{"clock_skew_ms_max", "Largest |gateway time - source time| over the last 10 s.", prometheus.GaugeValue},
}

// collector reports all of the metrics from one Snapshot.
//
// One snapshot per scrape, not one per metric: the GaugeFunc version called
// Snapshot six times for a single scrape, which took the lock six times, merged
// the two 11-bucket histograms six times, and could serve six different
// instants in one response -- so buffer_depth and published_total in the same
// scrape did not necessarily describe the same moment.
type collector struct {
	m     *Metrics
	descs []*prometheus.Desc
}

func newCollector(m *Metrics) *collector {
	c := &collector{m: m, descs: make([]*prometheus.Desc, len(exported))}
	for i, e := range exported {
		c.descs[i] = prometheus.NewDesc(e.name, e.help, nil, nil)
	}
	return c
}

func (c *collector) Describe(ch chan<- *prometheus.Desc) {
	for _, d := range c.descs {
		ch <- d
	}
}

func (c *collector) Collect(ch chan<- prometheus.Metric) {
	snap := c.m.Snapshot()
	for i, e := range exported {
		ch <- prometheus.MustNewConstMetric(c.descs[i], e.kind, snap.Values[e.name])
	}
}

// Handler serves the metrics in Prometheus text format. The values are read on
// scrape, so the endpoint and the published message never disagree.
func (m *Metrics) Handler() http.Handler {
	reg := prometheus.NewRegistry()
	reg.MustRegister(newCollector(m))
	return promhttp.HandlerFor(reg, promhttp.HandlerOpts{})
}

// --- health messages -------------------------------------------------------

// Topic is where a service publishes its health.
func Topic(gatewayID string) string {
	return "_meta/" + gatewayID + "/health"
}

// MetricsTopic is where a service publishes its metrics.
func MetricsTopic(gatewayID string) string {
	return "_meta/" + gatewayID + "/metrics"
}

// OfflinePayload is the health message a service publishes for itself on a
// clean shutdown. It is the same content as the will, which the broker then
// does not need to send.
func OfflinePayload() ([]byte, error) {
	b, err := json.Marshal(contracts.Health{
		Status:  contracts.HealthStatusOffline,
		Ts:      time.Now().UTC(),
		Version: Version,
	})
	if err != nil {
		return nil, fmt.Errorf("encode offline health: %w", err)
	}
	return b, nil
}

// Will is the retained last-will message the broker publishes if the gateway
// disappears without a clean disconnect.
func Will(gatewayID string) (string, []byte) {
	payload, err := json.Marshal(contracts.Health{
		Status:  contracts.HealthStatusOffline,
		Ts:      time.Now().UTC(),
		Version: Version,
	})
	if err != nil {
		// The struct is fixed and contains no unmarshalable field, so this
		// cannot fail; a minimal literal keeps the will valid regardless.
		payload = []byte(`{"status":"offline","ts":"1970-01-01T00:00:00Z","version":"unknown"}`)
	}
	return Topic(gatewayID), payload
}

// OnlinePayload is the health message for a running gateway.
func OnlinePayload(
	gatewayID string,
	m *Metrics,
	sources map[string]SourceState,
	configRevision int,
) ([]byte, error) {
	skew := int(0)
	if m != nil {
		m.mu.Lock()
		skew = int(m.skewMaxLocked().Milliseconds())
		m.mu.Unlock()
	}

	h := contracts.Health{
		Status:         contracts.HealthStatusOnline,
		Ts:             time.Now().UTC(),
		Version:        Version,
		ClockSkewMs:    &skew,
		Sources:        make(map[string]contracts.SourceHealth, len(sources)),
		ConfigRevision: &configRevision,
	}
	for id, st := range sources {
		source := contracts.SourceHealth{Connected: st.Connected, Since: st.Since.UTC()}
		if st.Error != "" {
			source.Error = &st.Error
		}
		if !st.LastValue.IsZero() {
			source.LastValue = &st.LastValue
		}
		h.Sources[id] = source
	}

	b, err := json.Marshal(h)
	if err != nil {
		return nil, fmt.Errorf("encode health for %s: %w", gatewayID, err)
	}
	return b, nil
}

// Run publishes health and metrics for as long as ctx lives: health retained
// on start, whenever a source's state changes, and every ten seconds; metrics
// every ten seconds, not retained.
//
// Health is published on every state change rather than only on the timer,
// because a source dropping is the event an operator reacts to and waiting up
// to ten seconds to say so is too slow.
func Run(
	ctx context.Context,
	pub Publisher,
	gatewayID string,
	m *Metrics,
	sources func() map[string]SourceState,
	configRevision func() int,
) error {
	go Every(ctx, window, func() {
		if payload, err := json.Marshal(m.Snapshot()); err == nil {
			_ = pub.Publish(ctx, MetricsTopic(gatewayID), payload, false)
		}
	})
	return Keep(ctx, pub, gatewayID,
		func() ([]byte, error) { return OnlinePayload(gatewayID, m, sources(), configRevision()) },
		func() string { return fingerprint(sources()) })
}

// Every calls f each time the interval has passed, until ctx ends.
func Every(ctx context.Context, interval time.Duration, f func()) {
	ticker := time.NewTicker(interval)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
			f()
		}
	}
}

// Keep publishes a service's health for as long as ctx lives: at the start,
// every ten seconds, and soon after state says something new.
func Keep(
	ctx context.Context,
	pub Publisher,
	serviceID string,
	payload func() ([]byte, error),
	state func() string,
) error {
	publishHealth := func() {
		if b, err := payload(); err == nil {
			_ = pub.Publish(ctx, Topic(serviceID), b, true)
		}
	}
	last := state()
	publishHealth()

	ticker := time.NewTicker(window)
	defer ticker.Stop()
	// The state is polled far more often than the ten-second report so a
	// change is announced promptly.
	changes := time.NewTicker(250 * time.Millisecond)
	defer changes.Stop()

	for {
		select {
		case <-ctx.Done():
			return nil
		case <-changes.C:
			if now := state(); now != last {
				last = now
				publishHealth()
			}
		case <-ticker.C:
			publishHealth()
		}
	}
}

// fingerprint summarises source state so a change can be detected without
// comparing maps field by field.
func fingerprint(sources map[string]SourceState) string {
	ids := make([]string, 0, len(sources))
	for id := range sources {
		ids = append(ids, id)
	}
	sort.Strings(ids)

	var b []byte
	for _, id := range ids {
		st := sources[id]
		b = append(b, id...)
		if st.Connected {
			b = append(b, '+')
		} else {
			b = append(b, '-')
		}
		b = append(b, st.Since.UTC().Format(time.RFC3339Nano)...)
		b = append(b, st.Error...)
		b = append(b, ';')
	}
	return string(b)
}
