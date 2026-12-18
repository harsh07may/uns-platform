package main

import (
	"context"
	"encoding/json"
	"log/slog"
	"time"

	"uns/gateway/internal/bootstrap"
	"uns/gateway/internal/contracts"
	"uns/gateway/internal/discover"
	"uns/gateway/internal/driver"
	"uns/gateway/mqtt"
)

// maxConcurrentDiscoveries is how many browses may run at once.
//
// Discovery opens a session on someone's device, and an asker that sent twenty
// requests -- a retry loop, an impatient console, a script -- would otherwise
// have this gateway open twenty sessions on twenty PLCs at once. Beyond this
// the request is answered with a refusal, which is a real answer and better
// than a timeout: it says the gateway is busy rather than leaving the asker to
// guess whether it is offline.
const maxConcurrentDiscoveries = 4

// discoverHandler answers discovery requests.
//
// It is deliberately not the deploy handler. The two share a subscription and
// nothing else: a deploy changes what the gateway collects and is serialised
// behind one mutex, while a browse changes nothing and several may run at
// once. Putting discovery behind the deploy mutex would mean a browse of a
// slow server blocked a configuration change, and a configuration change
// blocked every browse -- for no reason, since neither touches the other's
// state.
type discoverHandler struct {
	// Closed once init has stored the fields below. Same reason as
	// deployHandler's: the subscription is made from the connection callback,
	// so a request can arrive before this struct is filled in.
	started chan struct{}

	ctx      context.Context
	client   *mqtt.Client
	settings bootstrap.Settings
	drivers  driver.Registry

	// A token per concurrent discovery. Buffered, and taken without blocking:
	// a request that cannot get one is refused rather than queued, because an
	// asker is waiting on a timeout and a queued browse would be answered
	// after it had given up.
	slots chan struct{}
}

func newDiscoverHandler() *discoverHandler {
	slots := make(chan struct{}, maxConcurrentDiscoveries)
	for i := 0; i < maxConcurrentDiscoveries; i++ {
		slots <- struct{}{}
	}
	return &discoverHandler{started: make(chan struct{}), slots: slots}
}

func (h *discoverHandler) init(
	ctx context.Context,
	client *mqtt.Client,
	settings bootstrap.Settings,
	drivers driver.Registry,
) {
	h.ctx, h.client, h.settings, h.drivers = ctx, client, settings, drivers
	close(h.started)
}

// handle processes one discovery request.
//
// It returns immediately and does the work in a goroutine. A browse takes
// seconds, and paho routes incoming messages from one goroutine: blocking here
// would stop the gateway receiving its own desired configuration for the
// duration of someone else's browse.
func (h *discoverHandler) handle(topic string, payload []byte) {
	select {
	case <-h.started:
	case <-time.After(30 * time.Second):
		slog.Error("a discovery request arrived before the gateway was ready",
			"topic", topic)
		return
	}

	if topic != discover.RequestTopic(h.settings.GatewayID) {
		return
	}

	req, err := discover.Parse(payload)
	if err != nil {
		// Nothing can be answered: without a correlation id there is no
		// response anybody would match, and without a gateway id there is no
		// topic to answer on. Logged and dropped, and the asker's timeout is
		// what tells them. This is the one discovery failure that is not a
		// response, which is why Parse is the only thing between the broker
		// and Answer.
		slog.Error("discovery request rejected", "topic", topic, "error", err)
		return
	}
	// A request carrying someone else's gateway id reached us through a
	// mis-addressed publish or a broker ACL that is wider than it should be.
	// Answering it would hand a person an address space from the wrong
	// gateway and look like success.
	if req.GatewayId != h.settings.GatewayID {
		slog.Error("discovery request is for another gateway",
			"asked_for", req.GatewayId, "this_gateway", h.settings.GatewayID)
		return
	}

	select {
	case <-h.slots:
	default:
		h.answer(discoveryBusy(*req))
		return
	}

	go func() {
		defer func() { h.slots <- struct{}{} }()
		res := discover.Answer(h.ctx, *req, h.drivers, func() time.Time {
			return time.Now().UTC()
		})
		h.answer(res)
	}()
}

func discoveryBusy(req contracts.DiscoveryRequest) contracts.DiscoveryResponse {
	msg := "this gateway is already running as many discoveries as it allows at " +
		"once; try again in a moment"
	return contracts.DiscoveryResponse{
		GatewayId:     req.GatewayId,
		CorrelationId: req.CorrelationId,
		SourceId:      req.SourceId,
		Protocol:      contracts.DiscoveryResponseProtocol(req.Protocol),
		// Failed, not refused: it is worth retrying, and a refusal would tell
		// the person to stop.
		Status: contracts.DiscoveryResponseStatusFailed,
		Ts:     time.Now().UTC(),
		Path:   req.Path,
		Error:  &msg,
		Nodes:  []contracts.DiscoveredNode{},
	}
}

// answer publishes one response, not retained.
//
// A retained response would be redelivered to every later subscriber as though
// it were current, and the next person browsing the same gateway would see the
// previous person's answer about a different device before their own arrived.
func (h *discoverHandler) answer(res contracts.DiscoveryResponse) {
	// Checked before publishing, not only on receipt: this is the gateway
	// holding its own message to the contract, and a response that fails here
	// is a bug in Answer rather than something the asker should have to
	// diagnose from a malformed document.
	if err := contracts.ValidateDiscoveryResponse(res); err != nil {
		slog.Error("built an invalid discovery response; not publishing it",
			"correlation_id", res.CorrelationId, "error", err)
		return
	}
	out, err := json.Marshal(res)
	if err != nil {
		slog.Error("encoding a discovery response", "error", err)
		return
	}

	// A context of its own, not h.ctx: a gateway shutting down mid-browse
	// should still manage to say so, and h.ctx is already done by then.
	pub, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if err := h.client.Publish(pub,
		discover.ResponseTopic(h.settings.GatewayID), out, false); err != nil {
		slog.Error("publishing a discovery response",
			"correlation_id", res.CorrelationId, "error", err)
		return
	}
	slog.Info("discovery answered",
		"source", res.SourceId, "protocol", res.Protocol,
		"status", res.Status, "nodes", len(res.Nodes))
}
