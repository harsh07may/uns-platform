package main

import (
	"context"
	"encoding/json"
	"log/slog"
	"sync"
	"time"

	"uns/gateway/internal/bootstrap"
	"uns/gateway/internal/config"
	"uns/gateway/internal/contracts"
	"uns/gateway/mqtt"
)

// deployHandler takes desired configurations off the broker and answers on the
// reported topic.
//
// It is created before the broker connection, because the desired message is
// retained: the broker sends it the moment the subscription is made, which
// happens inside the connection's own callback. A handler installed afterwards
// would miss the first one and the gateway would sit idle until the next
// deploy.
type deployHandler struct {
	// started is closed once init has stored the fields below, which is what
	// makes them visible to handle. It is created by newDeployHandler and
	// never assigned again: creating it lazily, as both init and handle used
	// to, is itself a race -- each could allocate its own channel, init would
	// close the one it made, and handle would wait 30 s on the orphan and drop
	// the retained desired message. That message is the only one the gateway
	// gets until the next deploy, and the two really do run concurrently:
	// handle is called from paho's router as soon as the subscription made in
	// OnConnectionUp delivers, while init runs after eight TLS connections are
	// built and the cached configuration has been applied.
	started chan struct{}

	ctx      context.Context
	client   *mqtt.Client
	settings bootstrap.Settings
	sup      *supervisor
	states   *sourceStates

	// one deploy at a time: applying two configurations at once would leave
	// two sets of sources fighting over the same tags.
	mu sync.Mutex
}

func (d *deployHandler) init(
	ctx context.Context,
	client *mqtt.Client,
	settings bootstrap.Settings,
	sup *supervisor,
	states *sourceStates,
) {
	d.ctx, d.client, d.settings, d.sup, d.states = ctx, client, settings, sup, states
	close(d.started)
}

func newDeployHandler() *deployHandler {
	return &deployHandler{started: make(chan struct{})}
}

// handle processes one desired-configuration message.
func (d *deployHandler) handle(topic string, payload []byte) {
	// Messages can arrive before init finishes, since the subscription is made
	// from the connection callback. Wait rather than drop: the retained
	// message is the only one that will come until the next deploy.
	select {
	case <-d.started:
	case <-time.After(30 * time.Second):
		slog.Error("a desired configuration arrived before the gateway was ready",
			"topic", topic)
		return
	}

	if topic != config.DesiredTopic(d.settings.GatewayID) {
		return
	}

	d.mu.Lock()
	defer d.mu.Unlock()

	next, report := config.HandleDesired(payload, d.sup.Running(), d.settings,
		func(c *contracts.GatewayConfig) error { return d.sup.Apply(d.ctx, c) })

	if report.Status == "" {
		return // a revision already running; nothing to say
	}
	if next != nil {
		keep := make(map[string]bool, len(next.Sources))
		for i := range next.Sources {
			keep[string(next.Sources[i].SourceId)] = true
		}
		d.states.forget(keep)
	}
	slog.Info("desired configuration handled",
		"revision", report.Revision, "status", report.Status)

	out, err := json.Marshal(report)
	if err != nil {
		slog.Error("encoding the configuration report", "error", err)
		return
	}
	reportCtx, cancel := context.WithTimeout(d.ctx, 10*time.Second)
	defer cancel()
	if err := d.client.Publish(reportCtx,
		config.ReportedTopic(d.settings.GatewayID), out, true); err != nil {
		slog.Error("publishing the configuration report", "error", err)
	}
}
