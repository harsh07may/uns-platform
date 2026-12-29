// Package discover answers "what does this device offer?".
//
// It is the one place in the gateway that reads a device without collecting
// from it. Everything about it is deliberately separate from the collection
// path: a discovery request never reaches the supervisor, never changes the
// running configuration, and never publishes a sample. A gateway in the middle
// of a browse is collecting exactly what it was collecting before, and a
// browse that fails leaves nothing behind.
//
// Discovery degrades per protocol, and the answer says which it did:
//
//   - OPC UA browses the server's address space. The server already knows what
//     it offers and says so; nothing is read.
//   - MQTT ingest subscribes to the filter for a bounded window and reports
//     the topics that actually carried a message. MQTT has no way to ask a
//     broker what topics exist, so this is observation, not enumeration, and
//     a topic that was quiet is simply not found. The UI says so rather than
//     pretending the list is complete.
//   - Modbus TCP is refused. A register map is a document, not something on
//     the wire: probing a range blind reads arbitrary memory on a live PLC,
//     for a worse answer than the device's own manual. The refusal is the
//     answer, and it is what the form shows as the reason it asks for a
//     register map by hand.
package discover

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/driver"
)

// RequestTopic is where a gateway is asked to discover.
//
// Not retained, which matters more here than for configuration: a retained
// request would be redelivered on every reconnect, so one browse would become
// a browse after every outage, against a device nobody is looking at.
func RequestTopic(gatewayID string) string {
	return "discover/" + gatewayID + "/request"
}

// ResponseTopic is where it answers. One message per request, not retained:
// an address space is a point-in-time answer, and a retained one would hand
// the next asker a device's shape as it was before someone rewired it.
func ResponseTopic(gatewayID string) string {
	return "discover/" + gatewayID + "/response"
}

// MaxNodes is the most a single answer carries.
//
// A folder with a hundred thousand children is a real thing on a large OPC UA
// server. The limit is the schema's `maxItems`, enforced here so the gateway
// never builds a message the schema would reject, and a truncated answer says
// so rather than stopping silently.
const MaxNodes = 5000

// maxSample is how much of an observed payload is carried, matching the
// schema's maxLength. A sample exists to show someone the shape of a payload,
// not to transport it.
const maxSample = 512

// Budget is the longest a single discovery may take, whatever the protocol.
//
// A browse holds a session on someone's PLC, so it is bounded here rather than
// left to the driver: an OPC UA server that accepts a connection and then
// stops answering would otherwise hold the request open until the asker gave
// up, and the asker's timeout is not a thing this gateway can see.
const Budget = 20 * time.Second

// Parse validates a request payload and decodes it.
//
// The same two steps as config.Parse, in the same order and for the same
// reasons: the schema catches what the decoder does not, the decoder applies
// the schema's declared defaults, and the hand-written rules then run on the
// request a driver will actually see.
func Parse(b []byte) (*contracts.DiscoveryRequest, error) {
	if err := contracts.ValidateBytes("discovery-request", b); err != nil {
		return nil, fmt.Errorf("discovery request: %w", err)
	}
	var r contracts.DiscoveryRequest
	if err := json.Unmarshal(b, &r); err != nil {
		return nil, fmt.Errorf("discovery request: %w", err)
	}
	if err := contracts.ValidateDiscoveryRequest(r); err != nil {
		return nil, fmt.Errorf("discovery request: %w", err)
	}
	return &r, nil
}

// Answer runs one discovery and builds the response to publish.
//
// It never returns an error. Every outcome a person needs to see is a status
// and a sentence in the response itself: an error returned here would be
// logged on the gateway, where the person onboarding the device is not
// looking. The only thing that stops a response being published is the
// gateway being unable to publish at all, which is the caller's problem.
func Answer(
	ctx context.Context,
	req contracts.DiscoveryRequest,
	registry driver.Registry,
	now func() time.Time,
) contracts.DiscoveryResponse {
	d, err := registry.For(string(req.Protocol))
	if err != nil {
		// A protocol in the contract with no driver in this binary. Refused,
		// not failed: no retry will make this gateway speak it.
		return refuse(req, now, err.Error())
	}

	if req.Mode == contracts.DiscoveryRequestModeConnect {
		return check(ctx, d, req, now)
	}

	b, ok := d.(driver.Browser)
	if !ok {
		return refuse(req, now, fmt.Sprintf(
			"%s has no discovery: a register map is a document, not something on "+
				"the wire, and probing a range blind reads arbitrary memory on a "+
				"live PLC. Enter the areas, addresses and types from the device's "+
				"own documentation.", req.Protocol))
	}

	ctx, cancel := context.WithTimeout(ctx, Budget)
	defer cancel()

	nodes, err := b.Browse(ctx, req)
	if err != nil {
		return failed(req, now, err)
	}
	return answered(req, now, nodes)
}

// CheckBudget is how long a device has to answer a connection test. Somebody is
// watching it, and one that has not answered by now is not going to.
const CheckBudget = 8 * time.Second

func check(
	ctx context.Context,
	d driver.Driver,
	req contracts.DiscoveryRequest,
	now func() time.Time,
) contracts.DiscoveryResponse {
	c, ok := d.(driver.Checker)
	if !ok {
		return refuse(req, now, fmt.Sprintf("a %s connection cannot be tested", req.Protocol))
	}
	ctx, cancel := context.WithTimeout(ctx, CheckBudget)
	defer cancel()
	if err := c.Check(ctx, req); err != nil {
		if errors.Is(ctx.Err(), context.DeadlineExceeded) {
			err = fmt.Errorf("no answer within %s (%w)", CheckBudget, err)
		}
		return failed(req, now, err)
	}
	return answered(req, now, nil)
}

// failed says why. A refusal the driver can be sure of -- an unencrypted
// connection nobody accepted -- is distinguished from a failure, because the
// first will never succeed and the second is worth retrying. Only the driver
// knows which it is.
func failed(
	req contracts.DiscoveryRequest,
	now func() time.Time,
	err error,
) contracts.DiscoveryResponse {
	var r Refusal
	if errors.As(err, &r) {
		return refuse(req, now, r.Reason)
	}
	response := refuse(req, now, err.Error())
	response.Status = contracts.DiscoveryResponseStatusFailed
	return response
}

func answered(
	req contracts.DiscoveryRequest,
	now func() time.Time,
	nodes []driver.Node,
) contracts.DiscoveryResponse {
	wire, truncated := Wire(nodes)
	return contracts.DiscoveryResponse{
		GatewayId:     req.GatewayId,
		CorrelationId: req.CorrelationId,
		SourceId:      req.SourceId,
		Protocol:      contracts.DiscoveryResponseProtocol(req.Protocol),
		Status:        contracts.DiscoveryResponseStatusOk,
		Ts:            now(),
		Path:          req.Path,
		Truncated:     truncated,
		Nodes:         wire,
	}
}

// Refusal is an error a driver returns when no retry would help.
//
// A driver cannot build a DiscoveryResponse -- it does not know the
// correlation id and should not have to -- so it says "refused, because" this
// way and Answer turns it into one. Everything else a driver returns is a
// failure, which is the safer default: a transient fault reported as a refusal
// would tell a person to stop trying.
type Refusal struct{ Reason string }

func (r Refusal) Error() string { return r.Reason }

// Refuse wraps a reason as a Refusal, for drivers to return.
func Refuse(format string, args ...any) error {
	return Refusal{Reason: fmt.Sprintf(format, args...)}
}

// Wire converts what a driver found into what goes on the broker, and reports
// whether it had to stop early.
//
// Two things happen here that are worth doing in one place. Nodes beyond
// MaxNodes are dropped and the answer is marked truncated, so the gateway
// cannot build a message the schema would reject. And DataType is checked
// against the platform's vocabulary: a driver that reported a type nobody else
// knows has it dropped rather than published, because a node with no declared
// type can still be collected, while a node with an unrecognised one would be
// a document the schema refuses and nothing at all would reach the person.
func Wire(nodes []driver.Node) ([]contracts.DiscoveredNode, bool) {
	truncated := len(nodes) > MaxNodes
	if truncated {
		nodes = nodes[:MaxNodes]
	}
	out := make([]contracts.DiscoveredNode, 0, len(nodes))
	for _, n := range nodes {
		w := contracts.DiscoveredNode{
			Address:     n.Address,
			Name:        n.Name,
			HasChildren: n.HasChildren,
			Readable:    n.Readable,
		}
		if t, ok := dataType(n.DataType); ok {
			w.DataType = &t
		}
		// A sample and its count travel together or not at all: the response
		// validation refuses one without the other, because "seen 400 times"
		// beside no payload is half a fact.
		if n.Sample != "" && n.Seen > 0 {
			s := n.Sample
			if len(s) > maxSample {
				s = s[:maxSample]
			}
			seen := n.Seen
			w.Sample, w.Seen = &s, &seen
		}
		out = append(out, w)
	}
	return out, truncated
}

// dataType maps a driver's type name onto the schema's enum, reporting whether
// it is one this platform has a representation for.
func dataType(name string) (contracts.DiscoveredNodeDataType, bool) {
	for _, v := range []contracts.DiscoveredNodeDataType{
		contracts.DiscoveredNodeDataTypeBoolean,
		contracts.DiscoveredNodeDataTypeSByte,
		contracts.DiscoveredNodeDataTypeByte,
		contracts.DiscoveredNodeDataTypeInt16,
		contracts.DiscoveredNodeDataTypeUInt16,
		contracts.DiscoveredNodeDataTypeInt32,
		contracts.DiscoveredNodeDataTypeUInt32,
		contracts.DiscoveredNodeDataTypeInt64,
		contracts.DiscoveredNodeDataTypeUInt64,
		contracts.DiscoveredNodeDataTypeFloat,
		contracts.DiscoveredNodeDataTypeDouble,
		contracts.DiscoveredNodeDataTypeString,
		contracts.DiscoveredNodeDataTypeDateTime,
	} {
		if string(v) == name {
			return v, true
		}
	}
	return "", false
}

func refuse(
	req contracts.DiscoveryRequest,
	now func() time.Time,
	reason string,
) contracts.DiscoveryResponse {
	return contracts.DiscoveryResponse{
		GatewayId:     req.GatewayId,
		CorrelationId: req.CorrelationId,
		SourceId:      req.SourceId,
		Protocol:      contracts.DiscoveryResponseProtocol(req.Protocol),
		Status:        contracts.DiscoveryResponseStatusRefused,
		Ts:            now(),
		Path:          req.Path,
		Error:         ptr(reason),
		Nodes:         []contracts.DiscoveredNode{},
	}
}

func ptr[T any](v T) *T { return &v }
