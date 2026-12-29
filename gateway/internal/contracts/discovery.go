package contracts

import (
	"fmt"
	"strings"
)

// The discovery rules the schemas deliberately do not express, for the same
// reason source.go's do: the natural spelling is `oneOf` or `if`/`then`, and
// neither may be used in a schema this repository generates from. See
// ValidateSource for the evidence.
//
// There is a second generator defect on this pair of schemas, found while
// writing them and recorded in discovery-response.schema.json's own
// description: an *optional array* serialises identically whether it is empty
// or absent, because go-jsonschema emits `omitempty` and cargo-typify emits
// `skip_serializing_if = "Vec::is_empty"`. A rule of the form "nodes is
// present when status is ok" would therefore be broken by the gateway's own
// correct answer about an empty folder. `nodes` is required instead, and the
// rule below is about `error` only.

// ValidateDiscoveryRequest enforces the rules the request schema does not.
//
// **Exactly one connection object, matching `protocol` -- except for a
// browse over modbus_tcp, which carries none.** The asymmetry is the contract, not an
// oversight: Modbus TCP has no discovery at all, so there is nothing to
// connect to and no block to carry. A request naming it is answered with a
// refusal, which is a real answer and the one the UI shows as the reason it
// asks for a register map by hand.
//
// **An MQTT filter that cannot reach this platform's own namespaces.** The
// same rule as a configured MQTT source, for the same reason, and it has to be
// repeated here because a discovery request is a connection a person typed
// that has never been through configuration validation. Observing `raw/#` on
// this platform's own broker is not device discovery; it is reading back the
// gateway's own output and offering it as tags to collect.
//
// **A browse of a broker says what to listen to.** A connect need not: it is
// how a broker is tried before anybody has chosen its topics.
func ValidateDiscoveryRequest(r DiscoveryRequest) error {
	if err := exactlyOneConnectionBlock(r); err != nil {
		return err
	}
	if r.Mqtt != nil {
		if r.Mqtt.TopicFilter == nil {
			if r.Mode == DiscoveryRequestModeConnect {
				return nil
			}
			return fmt.Errorf(
				"source %s: say which topics to listen to; a broker cannot say what it carries",
				r.SourceId)
		}
		if prefix, bad := matchesReserved(*r.Mqtt.TopicFilter); bad {
			return fmt.Errorf(
				"source %s: topic_filter %q can match this platform's own %s "+
					"namespace; observing that is not device discovery, it is "+
					"reading back this gateway's own output",
				r.SourceId, *r.Mqtt.TopicFilter, prefix)
		}
	}
	return nil
}

func exactlyOneConnectionBlock(r DiscoveryRequest) error {
	present := make([]string, 0, 3)
	if r.Opcua != nil {
		present = append(present, "opcua")
	}
	if r.Mqtt != nil {
		present = append(present, "mqtt")
	}
	if r.ModbusTcp != nil {
		present = append(present, "modbus_tcp")
	}

	want := string(r.Protocol)
	// A browse over modbus_tcp carries no connection block, because it has no
	// discovery. A request carrying one is a request built by something that
	// has not read this contract, and answering it would mean browsing a
	// device over a protocol that cannot be browsed. Asking only whether the
	// device is there is another matter.
	if r.Protocol == DiscoveryRequestProtocolModbusTcp && r.Mode != DiscoveryRequestModeConnect {
		if len(present) > 0 {
			return fmt.Errorf(
				"source %s: protocol is \"modbus_tcp\", which has no discovery and "+
					"takes no connection object, but %s is present",
				r.SourceId, strings.Join(present, " and "))
		}
		return nil
	}

	switch len(present) {
	case 0:
		return fmt.Errorf(
			"source %s: protocol is %q but there is no %q connection object",
			r.SourceId, want, want)
	case 1:
		if present[0] != want {
			return fmt.Errorf(
				"source %s: protocol is %q but the connection object is %q; "+
					"the two must name the same driver",
				r.SourceId, want, present[0])
		}
		return nil
	default:
		return fmt.Errorf(
			"source %s: %d connection objects (%s) but a request browses one device",
			r.SourceId, len(present), strings.Join(present, ", "))
	}
}

// ValidateDiscoveryResponse enforces the one pairing the response schema
// leaves to hand: `status` against `error`.
//
// It is checked on the receiving side rather than only on the sending one. A
// gateway builds its own responses and could be trusted with them, but the
// control API is reading a message off a broker that any holder of a gateway's
// certificate may publish to, and a response claiming `ok` with no nodes and
// no error would show a person an empty address space and no reason for it.
func ValidateDiscoveryResponse(r DiscoveryResponse) error {
	hasError := r.Error != nil && strings.TrimSpace(*r.Error) != ""
	switch r.Status {
	case DiscoveryResponseStatusOk:
		if hasError {
			return fmt.Errorf(
				"status is \"ok\" but an error is given (%q); a discovery either "+
					"succeeded or has a reason it did not", *r.Error)
		}
	case DiscoveryResponseStatusRefused, DiscoveryResponseStatusFailed:
		if !hasError {
			return fmt.Errorf(
				"status is %q but no error is given; a refusal a person cannot "+
					"read is a blank panel", r.Status)
		}
		if len(r.Nodes) > 0 {
			return fmt.Errorf(
				"status is %q but %d nodes are listed; nothing was discovered",
				r.Status, len(r.Nodes))
		}
	default:
		return fmt.Errorf("unknown discovery status %q", r.Status)
	}

	// Addresses become raw topics once chosen, so two nodes sharing one would
	// offer a person two entries that collect to the same place.
	seen := make(map[string]struct{}, len(r.Nodes))
	for _, n := range r.Nodes {
		if _, dup := seen[n.Address]; dup {
			return fmt.Errorf("two discovered nodes are both at address %q", n.Address)
		}
		seen[n.Address] = struct{}{}

		// `seen` counts messages observed, and `sample` is one of them. One
		// without the other means the count or the evidence was lost on the
		// way, and a UI showing "seen 400 times" beside no payload, or a
		// payload beside no count, is showing half a fact.
		hasSample := n.Sample != nil && *n.Sample != ""
		hasSeen := n.Seen != nil && *n.Seen > 0
		if hasSample != hasSeen {
			return fmt.Errorf(
				"node %q carries %s but not the other; observation produces both",
				n.Address, either(hasSample, "a sample", "a seen count"))
		}
	}
	return nil
}

func either(first bool, a, b string) string {
	if first {
		return a
	}
	return b
}
