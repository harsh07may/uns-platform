// Command gateway reads OPC UA sources and publishes every value change to
// the broker, buffering to disk so nothing is lost when the broker, the
// network or the gateway itself goes away.
package main

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"strconv"
	"sync"
	"syscall"
	"time"

	"uns/gateway/internal/bootstrap"
	"uns/gateway/internal/buffer"
	"uns/gateway/internal/config"
	"uns/gateway/internal/discover"
	"uns/gateway/internal/health"
	"uns/gateway/internal/publish"
	"uns/gateway/internal/raw"
	"uns/gateway/internal/source"
	"uns/gateway/mqtt"
)

const (
	// defaultBufferMaxBytes is the write-ahead buffer's cap. Two gibibytes is
	// several hours of backlog at the 1,000 msg/s target, and bounded so a
	// long outage cannot fill the gateway's disk.
	defaultBufferMaxBytes int64 = 2 << 30

	// appendBatch and appendInterval decide how samples reach the buffer:
	// whichever comes first. Batching amortises the fsync each append costs,
	// and the interval keeps a quiet source's samples from waiting.
	appendBatch    = 500
	appendInterval = 50 * time.Millisecond

	// shutdownDrain is how long a clean stop waits for messages already
	// handed to the broker to be acknowledged.
	shutdownDrain = 5 * time.Second

	// defaultPublishConnections is how many broker connections the publisher
	// spreads across. One connection publishing serially measures about 2,200
	// messages a second against a local broker, so eight clears the 12,000
	// msg/s replay target with room to spare. See publish.Pool for why the
	// answer is more connections rather than more publishes in flight on one.
	defaultPublishConnections = 8
)

func main() {
	slog.SetDefault(slog.New(slog.NewJSONHandler(os.Stderr, &slog.HandlerOptions{
		Level: slog.LevelInfo,
	})))

	if err := run(); err != nil {
		slog.Error("gateway stopped", "error", err)
		os.Exit(1)
	}
}

func run() error {
	settings, err := bootstrap.FromEnv()
	if err != nil {
		return err
	}
	slog.Info("starting",
		"gateway_id", settings.GatewayID,
		"broker", settings.MQTTURL,
		"version", health.Version,
		"allow_insecure", settings.AllowInsecure)

	maxBytes, err := bufferMaxBytes()
	if err != nil {
		return err
	}
	if err := os.MkdirAll(settings.DataDir, 0o700); err != nil {
		return fmt.Errorf("create data dir %s: %w", settings.DataDir, err)
	}
	buf, err := buffer.Open(settings.DataDir+"/buffer.db", maxBytes)
	if err != nil {
		return err
	}
	defer func() {
		if err := buf.Close(); err != nil {
			slog.Error("closing the buffer", "error", err)
		}
	}()

	// The configuration to run comes from the broker; until it arrives the
	// last-good cache is what a gateway restarting during an outage has.
	active, err := config.LoadLastGood(settings.DataDir)
	if err != nil {
		return err
	}
	if active == nil {
		slog.Warn("no cached configuration; waiting for one over MQTT",
			"topic", "config/"+settings.GatewayID+"/desired")
	} else if err := config.Validate(active, settings); err != nil {
		// A cache that no longer validates, because the environment changed
		// under it, is not something to run on.
		slog.Error("cached configuration is no longer valid; waiting for a new one",
			"revision", active.Revision, "error", err)
		active = nil
	}

	metrics := health.NewMetrics()
	states := newSourceStates()

	// Signals first, so a SIGTERM during connection setup is still honoured.
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()

	// The health connection carries the last will, so it uses the gateway's
	// own client id: that is the session whose disappearance the broker
	// announces.
	// Sources feed one channel, and a single batcher owns the buffer writes.
	samples := make(chan source.Sample, 65536)
	sup := newSupervisor(settings, samples, states)
	defer sup.Close()

	// The handler is installed before connecting so the retained desired
	// message, which the broker sends as soon as the subscription is made, is
	// not missed.
	deploys := newDeployHandler()
	discoveries := newDiscoverHandler()

	willTopic, willPayload := health.Will(settings.GatewayID)
	opts := brokerOptions(settings, settings.GatewayID,
		&mqtt.Will{Topic: willTopic, Payload: willPayload})
	opts.Subscriptions = []string{
		config.DesiredTopic(settings.GatewayID),
		discover.RequestTopic(settings.GatewayID),
	}
	// One callback for both subscriptions, because the client has one. Each
	// handler ignores a topic that is not its own, so the dispatch is the
	// topic check they already do rather than a table here that could disagree
	// with them.
	opts.OnMessage = func(topic string, payload []byte) {
		deploys.handle(topic, payload)
		discoveries.handle(topic, payload)
	}
	client, err := mqtt.Connect(ctx, opts)
	if err != nil {
		return err
	}

	connections, err := publishConnections()
	if err != nil {
		return err
	}
	publishClients := make([]publish.Client, 0, connections)
	for i := 0; i < connections; i++ {
		pc, err := mqtt.Connect(ctx, brokerOptions(settings,
			fmt.Sprintf("%s-pub%d", settings.GatewayID, i), nil))
		if err != nil {
			return err
		}
		defer func() {
			disconnectCtx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
			defer cancel()
			_ = pc.Disconnect(disconnectCtx)
		}()
		publishClients = append(publishClients, pc)
	}
	pool, err := publish.NewPool(publishClients...)
	if err != nil {
		return err
	}
	slog.Info("publisher ready", "connections", pool.Size())

	var wg sync.WaitGroup
	defer wg.Wait()

	// Metrics endpoint. Served for as long as the process lives; a scrape
	// failing is not a reason to stop publishing.
	metricsServer := &http.Server{
		Addr:              settings.MetricsAddr,
		Handler:           metricsMux(metrics),
		ReadHeaderTimeout: 5 * time.Second,
	}
	wg.Add(1)
	go func() {
		defer wg.Done()
		if err := metricsServer.ListenAndServe(); err != nil &&
			!errors.Is(err, http.ErrServerClosed) {
			slog.Error("metrics endpoint", "addr", settings.MetricsAddr, "error", err)
		}
	}()
	defer func() {
		shutdownCtx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		defer cancel()
		_ = metricsServer.Shutdown(shutdownCtx)
	}()

	// Health reads the revision from the supervisor rather than from a value
	// captured at start, so it reports what is actually running after a deploy.
	wg.Add(1)
	go func() {
		defer wg.Done()
		if err := health.Run(ctx, client, settings.GatewayID, metrics,
			states.snapshot, sup.Revision); err != nil {
			slog.Error("health", "error", err)
		}
	}()

	// Closed when the publisher has returned, so the shutdown drain can wait
	// for it rather than racing it. See the drain below.
	publisherDone := make(chan struct{})
	wg.Add(1)
	go func() {
		defer wg.Done()
		defer close(publisherDone)
		if err := publish.Run(ctx, pool, buf, metrics, pool.Size()); err != nil {
			slog.Error("publisher", "error", err)
		}
	}()

	batcherDone := make(chan struct{})
	go func() {
		defer close(batcherDone)
		batch(ctx, settings.GatewayID, buf, metrics, samples)
	}()

	// Run the cached configuration straight away, so a gateway restarting
	// during a broker outage keeps collecting instead of waiting for a deploy
	// it cannot receive.
	if active != nil {
		// StartCached, not Apply: the sources stay running even if they do not
		// connect in time. The reason this path is being taken is that the
		// broker is unreachable, so there is no deploy to wait for.
		if err := sup.StartCached(ctx, active); err != nil {
			slog.Error("cached configuration has not come up yet; its sources "+
				"keep retrying", "revision", active.Revision, "error", err)
		}
	}

	// Product configuration arrives only here. The message is retained, so it
	// is redelivered on every reconnect and HandleDesired ignores a revision
	// at or below the one running.
	deploys.init(ctx, client, settings, sup, states)
	// Discovery is ready as soon as the client is. It reads no configuration
	// and changes none, so unlike a deploy there is nothing for it to wait
	// for: a gateway with no configuration at all can still be asked what a
	// device offers, which is exactly the state someone onboarding one is in.
	discoveries.init(ctx, client, settings, sup.Drivers())

	<-ctx.Done()
	slog.Info("stopping")

	// Stop reading first, so the batcher sees a quiet channel and can flush
	// what it already holds.
	sup.Close()
	close(samples)
	<-batcherDone

	// Give messages already with the broker a chance to be acknowledged. The
	// publisher's own context is already done, so this is the buffer draining
	// what it can rather than new work starting.
	//
	// Wait for the first publisher to return first. Two publish.Run calls on
	// one pool and buffer keep two independent delivered sets and two busy
	// maps, so between them they can hand the same key out twice and let a
	// tag's newer value overtake its older one -- the two things the single
	// publisher goes to some trouble to prevent. The overlap would be brief,
	// but it is in the data path, so it is closed rather than reasoned about.
	<-publisherDone

	drainCtx, cancelDrain := context.WithTimeout(context.Background(), shutdownDrain)
	defer cancelDrain()
	if err := publish.Run(drainCtx, pool, buf, metrics, pool.Size()); err != nil {
		slog.Warn("draining the buffer on shutdown", "error", err)
	}
	if depth := buf.Stats().Depth; depth > 0 {
		slog.Info("messages remain buffered and will be published on restart",
			"depth", depth)
	}

	// A clean disconnect means the broker does not publish the will; the
	// gateway says offline itself.
	sayGoodbye(client, settings.GatewayID)
	disconnectCtx, cancelDisconnect := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancelDisconnect()
	if err := client.Disconnect(disconnectCtx); err != nil {
		slog.Warn("disconnecting from the broker", "error", err)
	}
	return nil
}

func brokerOptions(s bootstrap.Settings, clientID string, will *mqtt.Will) mqtt.Options {
	return mqtt.Options{
		URL:      s.MQTTURL,
		ClientID: clientID,
		CAFile:   s.CAFile,
		CertFile: s.CertFile,
		KeyFile:  s.KeyFile,
		Will:     will,
	}
}

func bufferMaxBytes() (int64, error) {
	raw := os.Getenv("GW_BUFFER_MAX_BYTES")
	if raw == "" {
		return defaultBufferMaxBytes, nil
	}
	v, err := strconv.ParseInt(raw, 10, 64)
	if err != nil || v <= 0 {
		return 0, fmt.Errorf("GW_BUFFER_MAX_BYTES must be a positive integer, got %q", raw)
	}
	return v, nil
}

func publishConnections() (int, error) {
	raw := os.Getenv("GW_PUBLISH_CONNECTIONS")
	if raw == "" {
		return defaultPublishConnections, nil
	}
	v, err := strconv.Atoi(raw)
	if err != nil || v <= 0 {
		return 0, fmt.Errorf("GW_PUBLISH_CONNECTIONS must be a positive integer, got %q", raw)
	}
	return v, nil
}

func metricsMux(m *health.Metrics) http.Handler {
	mux := http.NewServeMux()
	mux.Handle("/metrics", m.Handler())
	mux.HandleFunc("/healthz", func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write([]byte("ok\n"))
	})
	return mux
}

// batch moves samples into the buffer, in batches of up to appendBatch or
// every appendInterval, whichever comes first.
func batch(
	ctx context.Context,
	gatewayID string,
	buf *buffer.Buffer,
	metrics *health.Metrics,
	samples <-chan source.Sample,
) {
	pending := make([]buffer.Item, 0, appendBatch)
	ticker := time.NewTicker(appendInterval)
	defer ticker.Stop()

	flush := func() {
		if len(pending) == 0 {
			return
		}
		if err := buf.Append(pending); err != nil {
			// Losing a batch here is data loss, so it is reported loudly. The
			// batch is dropped rather than retried: a buffer that cannot
			// accept writes will not accept them a moment later either, and
			// blocking would stall every source.
			slog.Error("could not buffer samples", "count", len(pending), "error", err)
		}
		pending = pending[:0]
		metrics.SetBuffer(buf.Stats())
	}

	for {
		select {
		case s, ok := <-samples:
			if !ok {
				flush()
				return
			}
			metrics.ObserveSkew(skew(s))
			pending = append(pending, item(gatewayID, s))
			if len(pending) >= appendBatch {
				flush()
			}
		case <-ticker.C:
			flush()
		case <-ctx.Done():
			// Drain whatever is already queued before going.
			for {
				select {
				case s, ok := <-samples:
					if !ok {
						flush()
						return
					}
					pending = append(pending, item(gatewayID, s))
					if len(pending) >= appendBatch {
						flush()
					}
				default:
					flush()
					return
				}
			}
		}
	}
}

func item(gatewayID string, s source.Sample) buffer.Item {
	return buffer.Item{
		SourceID: s.SourceID,
		Topic:    raw.Topic(gatewayID, s.SourceID, s.Address),
		Enqueued: s.GatewayTime,
		// Encoding happens inside the buffer's transaction, with the sequence
		// number that was persisted, so the payload can never carry a number
		// the buffer did not assign.
		Encode: func(seq uint64) ([]byte, error) { return raw.Envelope(s, seq) },
	}
}

// skew is |gateway time - source time| for one sample, which is what health
// reports as clock_skew_ms.
func skew(s source.Sample) time.Duration {
	if s.SourceTime.IsZero() {
		return 0
	}
	d := s.GatewayTime.Sub(s.SourceTime)
	if d < 0 {
		return -d
	}
	return d
}

func sayGoodbye(client *mqtt.Client, gatewayID string) {
	payload, err := health.OfflinePayload()
	if err != nil {
		return
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	if err := client.Publish(ctx, health.Topic(gatewayID), payload, true); err != nil {
		slog.Warn("publishing the offline health message", "error", err)
	}
}
