package egress

import (
	"context"
	"encoding/json"
	"errors"
	"log/slog"
	"time"

	"uns/gateway/internal/contracts"
)

// tryFor is less than control waits for the answer, so that what a person
// reads is why it took too long and not that nobody answered.
const tryFor = 20 * time.Second

// Try answers a request to try a destination that may not be saved yet. There
// is no answer to what is not such a request, or is somebody else's.
func Try(ctx context.Context, id string, request []byte,
	check func(context.Context, contracts.Destination) error) []byte {
	var asked struct {
		GatewayID     string          `json:"gateway_id"`
		CorrelationID string          `json:"correlation_id"`
		Destination   json.RawMessage `json:"destination"`
	}
	err := contracts.ValidateBytes("destination-test-request", request)
	if err == nil {
		err = json.Unmarshal(request, &asked)
	}
	if err == nil && asked.GatewayID != id {
		err = errors.New("it is for " + asked.GatewayID)
	}
	if err != nil {
		slog.Error("a request to try a destination has no answer", "error", err)
		return nil
	}

	answer := contracts.DestinationTestResponse{GatewayId: id, CorrelationId: asked.CorrelationID, Ok: true}
	if err := try(ctx, asked.Destination, check); err != nil {
		reason := Reason(err)
		answer.Ok, answer.Error = false, &reason
	}
	b, err := json.Marshal(answer)
	if err != nil {
		slog.Error("encoding the answer to a tried destination", "error", err)
		return nil
	}
	return b
}

func try(ctx context.Context, destination json.RawMessage,
	check func(context.Context, contracts.Destination) error) error {
	ctx, cancel := context.WithTimeout(ctx, tryFor)
	defer cancel()
	// As the one destination of a configuration, which is where its schema is.
	document, err := json.Marshal(map[string]any{
		"revision": 1, "destinations": []json.RawMessage{destination}, "routes": []any{},
	})
	if err != nil {
		return err
	}
	c, err := parse(document)
	if err != nil {
		return err
	}
	return check(ctx, c.Destinations[0])
}
