// Package driver is the seam between the gateway and the protocols it speaks.
//
// Everything downstream of a driver -- buffering, the raw envelope, publishing,
// health -- is protocol-neutral and must stay that way. Before this package
// existed, source.Sample carried a ua.StatusCode, so internal/raw imported the
// OPC UA library to ask whether a value was usable. That one field was most of
// what made the gateway an OPC UA gateway rather than a gateway.
//
// A driver's whole job: connect to one source, stream every value change to a
// channel, say when it connects and disconnects, and keep trying until its
// context is done. A PLC put into STOP, a server that restarts, a cable pulled
// -- none of those end a driver's work.
package driver

import (
	"context"
	"fmt"
	"sort"
	"strings"
	"time"

	"uns/gateway/internal/contracts"
)

// Quality is what the platform can say about a value, independent of the
// protocol that produced it.
//
// Two values, not three. "Stale" belongs to the modelling engine, which marks
// a tag stale when its gateway goes offline -- a gateway cannot report its own
// silence, so a driver has no honest way to produce it.
type Quality int

const (
	// Good: the device reported this value and vouched for it.
	Good Quality = iota
	// Bad: anything else. A protocol that distinguishes "uncertain" from
	// "bad" collapses both to here, because a consumer that cannot act
	// differently on the two is better served by trusting neither.
	Bad
)

func (q Quality) String() string {
	if q == Good {
		return "good"
	}
	return "bad"
}

// Sample is one value change, as a driver reports it.
//
// Address is whatever identifies the point within its source, in that
// protocol's own spelling: an OPC UA node id, a Modbus area and register, an
// MQTT topic. It is carried through to the raw topic verbatim, so lineage
// survives: someone reading a UNS value can see the exact address it came
// from. The platform does not parse it.
//
// DataType is the platform's own type vocabulary, spelled as
// raw-envelope.schema.json spells it. Each driver maps its protocol's types
// into it. The mapping matters most for integers: an Int64 or UInt64 must
// arrive here as an int64 or uint64 and stay one, never becoming a float,
// because above 2^53 a float64 changes the value silently.
type Sample struct {
	SourceID    string
	Address     string
	DataType    string
	Value       any
	Quality     Quality
	SourceTime  time.Time
	GatewayTime time.Time
}

// StateFunc is called whenever a source connects or disconnects, so health can
// report which sources are up, since when, and why one is not. reason is for a
// person to read, so a driver never puts a password in it; it is empty when
// there is none to give, as when the gateway itself ends the connection.
type StateFunc func(sourceID string, connected bool, reason string, at time.Time)

// Driver collects from one kind of source.
//
// Run returns only when ctx is done. Nothing starts a source again after it
// returns, so returning on a connection failure would end the collection for
// good; reconnection is the driver's own business, with its own backoff.
type Driver interface {
	// Protocol is the discriminator this driver answers to, matching the
	// `protocol` field of gateway-config.schema.json.
	Protocol() string

	Run(ctx context.Context, cfg contracts.Source, out chan<- Sample, state StateFunc) error
}

// Browser is a driver that can enumerate what a source offers, for the
// onboarding UI. Optional: Modbus has no discovery to speak of -- a register
// map is a document, not something on the wire -- so its driver does not
// implement this, and the UI asks for a tag list instead.
//
// It takes a DiscoveryRequest, not a Source. A Source requires a tag list with
// at least one entry, which is right -- a source with no tags collects nothing
// -- but it means a device nobody has chosen tags on yet cannot be expressed
// as one, and that device is the entire reason discovery exists. The request
// carries a connection, which is strictly less than a source.
//
// Browsing must not change what the gateway is collecting. A Browse call is
// a separate, short-lived connection; it never touches the running
// configuration, and TestBrowseDoesNotTouchTheRunningConfiguration holds it to
// that.
type Browser interface {
	Browse(ctx context.Context, req contracts.DiscoveryRequest) ([]Node, error)
}

// Checker is a driver that can say whether a device answers with these
// settings, without listing or reading anything on it. It is what "Test
// connection" asks, before the settings are saved.
type Checker interface {
	Check(ctx context.Context, req contracts.DiscoveryRequest) error
}

// Node is one entry in a source's address space.
//
// This is the seam's own shape, kept in plain strings so a driver can fill it
// in without reaching for generated enum types. internal/discover translates
// it into contracts.DiscoveredNode for the wire, and that translation is where
// DataType is checked against the platform's vocabulary: a driver that
// reported a type nobody else knows has it dropped there rather than published.
type Node struct {
	// Address in the protocol's own spelling, ready to be put in a tag list.
	Address string
	// What to show a person.
	Name string
	// DataType in the platform's vocabulary, as raw-envelope.schema.json
	// spells it. Empty when the source does not say, or when the type has no
	// representation here -- an OPC UA structure, say.
	DataType string
	// Whether this node has children worth asking for.
	HasChildren bool
	// Whether this node carries a value, as opposed to being only a folder.
	Readable bool
	// Sample is a value seen at this address while discovering, as text.
	//
	// Only discovery by observation produces one. A browse of an address space
	// deliberately does not read values: on some OPC UA servers a read has
	// side effects, and on all of them it is work nobody asked for.
	Sample string
	// Seen is how many messages arrived at this address during an observation
	// window, and is zero for every other kind of discovery.
	Seen int
}

// Registry is the set of protocols a gateway can actually collect from, keyed
// by the `protocol` discriminator.
//
// It is deliberately separate from the schema's protocol enum. The enum says
// what a configuration may name; the registry says what this binary can do.
// They come apart on purpose: a protocol lands in the contract, the examples
// and the console before its driver is written, and during that window a
// configuration naming it has to be refused outright. Starting the other
// sources and quietly skipping that one would leave a gateway reporting a
// revision applied while collecting nothing from the device the revision was
// deployed for.
type Registry map[string]Driver

// Register adds d under its own protocol name. A second driver for the same
// protocol is a programming error, not a configuration one: it would make
// which driver runs depend on registration order.
func (r Registry) Register(d Driver) {
	p := d.Protocol()
	if _, dup := r[p]; dup {
		panic("driver: two drivers registered for protocol " + p)
	}
	r[p] = d
}

// For returns the driver for a source, or an error naming what is missing and
// what this binary does have.
func (r Registry) For(protocol string) (Driver, error) {
	if d, ok := r[protocol]; ok {
		return d, nil
	}
	have := make([]string, 0, len(r))
	for p := range r {
		have = append(have, p)
	}
	sort.Strings(have)
	return nil, fmt.Errorf(
		"no driver for protocol %q; this gateway speaks %s",
		protocol, strings.Join(have, ", "))
}
