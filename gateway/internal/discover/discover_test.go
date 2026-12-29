package discover

import (
	"context"
	"errors"
	"fmt"
	"strings"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/driver"
)

var at = time.Date(2026, 12, 18, 9, 14, 2, 0, time.UTC)

func clock() time.Time { return at }

func request(protocol contracts.DiscoveryRequestProtocol) contracts.DiscoveryRequest {
	r := contracts.DiscoveryRequest{
		GatewayId:     "gw_lab_1",
		CorrelationId: "0f8c2a4b6d1e3f50",
		SourceId:      "rig_plc",
		Protocol:      protocol,
	}
	switch protocol {
	case contracts.DiscoveryRequestProtocolOpcua:
		r.Opcua = &contracts.OpcuaConnection{
			Endpoint:       "opc.tcp://testserver:4840",
			SecurityPolicy: contracts.OpcuaConnectionSecurityPolicyBasic256Sha256,
			SecurityMode:   contracts.OpcuaConnectionSecurityModeSignAndEncrypt,
		}
	case contracts.DiscoveryRequestProtocolMqtt:
		filter := "site-b/#"
		r.Mqtt = &contracts.MqttConnection{
			BrokerUrl:   "mqtts://sensors.site-b.example:8883",
			TopicFilter: &filter,
		}
	}
	return r
}

// browsing is a driver that implements Browser and answers with whatever it is
// given. It never connects to anything.
type browsing struct {
	protocol string
	nodes    []driver.Node
	err      error

	sawRequests []contracts.DiscoveryRequest
}

func (b *browsing) Protocol() string { return b.protocol }

func (b *browsing) Run(context.Context, contracts.Source, chan<- driver.Sample, driver.StateFunc) error {
	return errors.New("this driver exists to be browsed, not run")
}

func (b *browsing) Browse(
	_ context.Context,
	req contracts.DiscoveryRequest,
) ([]driver.Node, error) {
	b.sawRequests = append(b.sawRequests, req)
	return b.nodes, b.err
}

// blind is a driver that is not a Browser: Modbus TCP, in all but name.
type blind struct{ protocol string }

func (b blind) Protocol() string { return b.protocol }

func (b blind) Run(context.Context, contracts.Source, chan<- driver.Sample, driver.StateFunc) error {
	return errors.New("not run in these tests")
}

func registryWith(ds ...driver.Driver) driver.Registry {
	r := driver.Registry{}
	for _, d := range ds {
		r.Register(d)
	}
	return r
}

// The invariant the whole package rests on: whatever happens, the thing Answer
// returns is a document the contract accepts. A response that fails validation
// is never published, so an Answer that could build one is an Answer that can
// leave a person's browse hanging with nothing in the log but "invalid".
func eachAnswerIsPublishable(t *testing.T, res contracts.DiscoveryResponse) {
	t.Helper()
	if err := contracts.ValidateDiscoveryResponse(res); err != nil {
		t.Fatalf("Answer built a response the contract refuses: %v", err)
	}
	if res.Nodes == nil {
		t.Error("nodes must be an empty array, never nil: an optional array " +
			"serialises the same whether it is empty or absent, which is why " +
			"the schema requires it")
	}
}

func TestADriverThatCannotBrowseIsRefusedWithTheReason(t *testing.T) {
	reg := registryWith(blind{protocol: "modbus_tcp"})
	res := Answer(context.Background(), request(contracts.DiscoveryRequestProtocolModbusTcp), reg, clock)

	eachAnswerIsPublishable(t, res)
	if res.Status != contracts.DiscoveryResponseStatusRefused {
		t.Fatalf("a protocol with no discovery is refused, not failed; got %q", res.Status)
	}
	if res.Error == nil || !strings.Contains(*res.Error, "register map") {
		t.Errorf("the refusal must explain itself in words a person onboarding a "+
			"device can act on; got %v", res.Error)
	}
	if res.CorrelationId != "0f8c2a4b6d1e3f50" {
		t.Errorf("a refusal still has to be matchable by the asker, got %q", res.CorrelationId)
	}
}

func TestAProtocolWithNoDriverAtAllIsRefused(t *testing.T) {
	// A protocol the contract names and this binary cannot speak. Refused, not
	// failed: no retry will make this gateway speak it.
	reg := registryWith(blind{protocol: "modbus_tcp"})
	res := Answer(context.Background(), request(contracts.DiscoveryRequestProtocolOpcua), reg, clock)

	eachAnswerIsPublishable(t, res)
	if res.Status != contracts.DiscoveryResponseStatusRefused {
		t.Fatalf("got %q, want refused", res.Status)
	}
	if res.Error == nil || !strings.Contains(*res.Error, "this gateway speaks") {
		t.Errorf("the refusal must say what this gateway does have; got %v", res.Error)
	}
}

// The distinction a driver controls, and the one that decides whether a person
// is told to try again. A Refusal will never succeed; everything else might.
func TestARefusalFromADriverIsRefusedAndAnythingElseFailed(t *testing.T) {
	t.Run("Refusal", func(t *testing.T) {
		reg := registryWith(&browsing{
			protocol: "opcua",
			err:      Refuse("security_policy %q is unencrypted and GW_ALLOW_INSECURE is not set", "None"),
		})
		res := Answer(context.Background(), request(contracts.DiscoveryRequestProtocolOpcua), reg, clock)
		eachAnswerIsPublishable(t, res)
		if res.Status != contracts.DiscoveryResponseStatusRefused {
			t.Fatalf("got %q, want refused", res.Status)
		}
		if res.Error == nil || !strings.Contains(*res.Error, "GW_ALLOW_INSECURE") {
			t.Errorf("the driver's own reason must reach the person; got %v", res.Error)
		}
	})

	t.Run("a wrapped Refusal is still a refusal", func(t *testing.T) {
		// errors.As, not a type assertion: a driver that adds context with %w
		// must not have its refusal downgraded to a failure.
		reg := registryWith(&browsing{
			protocol: "opcua",
			err:      fmt.Errorf("source rig_plc: %w", Refusal{Reason: "no discovery here"}),
		})
		res := Answer(context.Background(), request(contracts.DiscoveryRequestProtocolOpcua), reg, clock)
		if res.Status != contracts.DiscoveryResponseStatusRefused {
			t.Fatalf("a Refusal wrapped with %%w is still a refusal; got %q", res.Status)
		}
	})

	t.Run("an ordinary error", func(t *testing.T) {
		reg := registryWith(&browsing{
			protocol: "opcua",
			err:      errors.New("connect: dial tcp 10.3.0.14:4840: i/o timeout"),
		})
		res := Answer(context.Background(), request(contracts.DiscoveryRequestProtocolOpcua), reg, clock)
		eachAnswerIsPublishable(t, res)
		if res.Status != contracts.DiscoveryResponseStatusFailed {
			t.Fatalf("a timeout is worth retrying, so it is failed not refused; got %q", res.Status)
		}
		if res.Error == nil || !strings.Contains(*res.Error, "i/o timeout") {
			t.Errorf("the reason must reach the person; got %v", res.Error)
		}
	})
}

func TestASuccessfulBrowseCarriesWhatWasFound(t *testing.T) {
	d := &browsing{protocol: "opcua", nodes: []driver.Node{
		{Address: "ns=2;s=Press1", Name: "Press1", HasChildren: true},
		{Address: "ns=2;s=Press1.Running", Name: "Running", DataType: "Boolean", Readable: true},
	}}
	req := request(contracts.DiscoveryRequestProtocolOpcua)
	path := "ns=2;s=Line1"
	req.Path = &path

	res := Answer(context.Background(), req, registryWith(d), clock)
	eachAnswerIsPublishable(t, res)

	if res.Status != contracts.DiscoveryResponseStatusOk {
		t.Fatalf("got %q, want ok", res.Status)
	}
	if res.Error != nil {
		t.Errorf("a success carries no error, got %q", *res.Error)
	}
	if len(res.Nodes) != 2 {
		t.Fatalf("got %d nodes, want 2", len(res.Nodes))
	}
	if res.Nodes[1].DataType == nil || *res.Nodes[1].DataType != contracts.DiscoveredNodeDataTypeBoolean {
		t.Errorf("a declared type must survive to the wire, got %v", res.Nodes[1].DataType)
	}
	if res.Path == nil || *res.Path != path {
		t.Errorf("the path must be echoed so a UI knows which level it received, got %v", res.Path)
	}
	if !res.Ts.Equal(at) {
		t.Errorf("ts is the clock's, got %v", res.Ts)
	}
	// The request reaches the driver unchanged: a browse that silently
	// rewrote the endpoint or dropped the credentials would be a browse of a
	// different device than the person asked about.
	if len(d.sawRequests) != 1 {
		t.Fatalf("the driver was browsed %d times, want 1", len(d.sawRequests))
	}
	if d.sawRequests[0].Opcua.Endpoint != req.Opcua.Endpoint {
		t.Errorf("the driver saw endpoint %q, want %q",
			d.sawRequests[0].Opcua.Endpoint, req.Opcua.Endpoint)
	}
}

// An empty address space is a success with an empty list, not a failure. A
// folder really can have no children, and reporting that as an error would
// send someone hunting for a connection problem that is not there.
func TestAnEmptyAddressSpaceIsASuccess(t *testing.T) {
	reg := registryWith(&browsing{protocol: "opcua", nodes: nil})
	res := Answer(context.Background(), request(contracts.DiscoveryRequestProtocolOpcua), reg, clock)

	eachAnswerIsPublishable(t, res)
	if res.Status != contracts.DiscoveryResponseStatusOk {
		t.Fatalf("got %q, want ok", res.Status)
	}
	if len(res.Nodes) != 0 {
		t.Errorf("got %d nodes, want none", len(res.Nodes))
	}
	if res.Truncated {
		t.Error("nothing was cut short")
	}
}

func TestWireStopsAtTheLimitAndSaysSo(t *testing.T) {
	many := make([]driver.Node, MaxNodes+17)
	for i := range many {
		many[i] = driver.Node{Address: fmt.Sprintf("ns=2;i=%d", i), Readable: true}
	}
	out, truncated := Wire(many)

	if len(out) != MaxNodes {
		t.Fatalf("got %d nodes, want the limit of %d: a longer list is a message "+
			"the schema refuses, so nothing at all would reach the person",
			len(out), MaxNodes)
	}
	if !truncated {
		t.Error("a list that was cut short must say so; a silent stop looks like " +
			"a device with exactly MaxNodes tags")
	}

	exact, truncated := Wire(many[:MaxNodes])
	if len(exact) != MaxNodes || truncated {
		t.Errorf("a list of exactly the limit is complete, got %d truncated=%v",
			len(exact), truncated)
	}
}

// A type outside the platform's vocabulary -- an OPC UA structure, an
// enumeration, a Duration -- costs the node its type, not its place in the
// list. It is still collectable; the gateway reports whatever arrives.
func TestAnUnknownTypeDropsTheTypeAndKeepsTheNode(t *testing.T) {
	out, _ := Wire([]driver.Node{
		{Address: "ns=2;s=Recipe", Name: "Recipe", DataType: "Struct", Readable: true},
		{Address: "ns=2;s=Count", Name: "Count", DataType: "Int64", Readable: true},
		{Address: "ns=2;s=Blank", Name: "Blank", DataType: "", Readable: true},
	})
	if len(out) != 3 {
		t.Fatalf("got %d nodes, want all 3 kept", len(out))
	}
	if out[0].DataType != nil {
		t.Errorf("an unrepresentable type must be dropped, got %q", *out[0].DataType)
	}
	if out[1].DataType == nil || *out[1].DataType != contracts.DiscoveredNodeDataTypeInt64 {
		t.Errorf("a known type must survive, got %v", out[1].DataType)
	}
	if out[2].DataType != nil {
		t.Errorf("no declared type stays no declared type, got %q", *out[2].DataType)
	}
}

func TestWireTruncatesAnOversizedSample(t *testing.T) {
	long := strings.Repeat("x", maxSample*2)
	out, _ := Wire([]driver.Node{
		{Address: "plant/a", Name: "plant/a", Sample: long, Seen: 3, Readable: true},
	})
	if len(out) != 1 {
		t.Fatalf("got %d nodes, want 1", len(out))
	}
	if out[0].Sample == nil {
		t.Fatal("the sample must survive, truncated")
	}
	if len(*out[0].Sample) != maxSample {
		t.Errorf("sample is %d bytes, want it cut to the schema's %d",
			len(*out[0].Sample), maxSample)
	}
}

// Wire is the last thing between a driver and the wire, so it must not be able
// to emit the half-fact the response validation refuses.
func TestWireNeverEmitsHalfAnObservation(t *testing.T) {
	out, _ := Wire([]driver.Node{
		{Address: "plant/a", Name: "plant/a", Sample: "18.4", Seen: 0, Readable: true},
		{Address: "plant/b", Name: "plant/b", Sample: "", Seen: 9, Readable: true},
		{Address: "plant/c", Name: "plant/c", Sample: "true", Seen: 1, Readable: true},
	})
	for _, n := range out {
		hasSample := n.Sample != nil
		hasSeen := n.Seen != nil
		if hasSample != hasSeen {
			t.Errorf("node %q carries one of sample/seen without the other", n.Address)
		}
	}
	if out[0].Sample != nil {
		t.Error("a sample with no count must not be published")
	}
	if out[1].Seen != nil {
		t.Error("a count with no sample must not be published")
	}
	if out[2].Sample == nil || out[2].Seen == nil {
		t.Error("a complete observation must survive")
	}
}

func TestTopicsAreTheOnesTheContractNames(t *testing.T) {
	if got, want := RequestTopic("gw_lab_1"), "discover/gw_lab_1/request"; got != want {
		t.Errorf("RequestTopic = %q, want %q", got, want)
	}
	if got, want := ResponseTopic("gw_lab_1"), "discover/gw_lab_1/response"; got != want {
		t.Errorf("ResponseTopic = %q, want %q", got, want)
	}
}

func TestParseRefusesADocumentTheSchemaRefuses(t *testing.T) {
	for name, body := range map[string]string{
		"not json":          `{`,
		"no correlation id": `{"gateway_id":"gw1","source_id":"s","protocol":"modbus_tcp"}`,
		"correlation too short": `{"gateway_id":"gw1","correlation_id":"abc","source_id":"s",` +
			`"protocol":"modbus_tcp"}`,
		"unknown protocol": `{"gateway_id":"gw1","correlation_id":"0f8c2a4b6d1e3f50",` +
			`"source_id":"s","protocol":"ethernet_ip"}`,
		"unknown field": `{"gateway_id":"gw1","correlation_id":"0f8c2a4b6d1e3f50",` +
			`"source_id":"s","protocol":"modbus_tcp","recursive":true}`,
		// The hand-written rule, reached through Parse: the schema cannot
		// express it, so this is the only thing that catches it.
		"modbus with a connection": `{"gateway_id":"gw1","correlation_id":"0f8c2a4b6d1e3f50",` +
			`"source_id":"s","protocol":"modbus_tcp","opcua":{"endpoint":"opc.tcp://h:4840",` +
			`"security_policy":"None","security_mode":"None"}}`,
		"filter into our own namespace": `{"gateway_id":"gw1","correlation_id":"0f8c2a4b6d1e3f50",` +
			`"source_id":"s","protocol":"mqtt","mqtt":{"broker_url":"mqtts://h:8883",` +
			`"topic_filter":"raw/#"}}`,
	} {
		if _, err := Parse([]byte(body)); err == nil {
			t.Errorf("%s: Parse accepted it", name)
		}
	}
}

func TestParseAppliesTheSchemasDefaults(t *testing.T) {
	// observe_ms has a default in the schema, and the decoder is what applies
	// it. A request that left it out and arrived as zero would observe for no
	// time and report an empty broker.
	req, err := Parse([]byte(`{"gateway_id":"gw1","correlation_id":"0f8c2a4b6d1e3f50",` +
		`"source_id":"s","protocol":"mqtt","mqtt":{"broker_url":"mqtts://h:8883",` +
		`"topic_filter":"plant/#"}}`))
	if err != nil {
		t.Fatalf("a valid mqtt request: %v", err)
	}
	if req.Mqtt.ObserveMs != 3000 {
		t.Errorf("observe_ms = %d, want the schema's default of 3000", req.Mqtt.ObserveMs)
	}
}

// The budget exists so that a browse cannot outlive the asker's patience. It
// has to be longer than the longest observation a request may ask for, or a
// legitimate 15-second window would always be cut short.
func TestTheBudgetOutlastsTheLongestObservationWindow(t *testing.T) {
	const longestObserveWindow = 15 * time.Second
	if Budget <= longestObserveWindow {
		t.Fatalf("Budget is %v but a request may ask to observe for %v; the "+
			"gateway would cut short a window the schema allows",
			Budget, longestObserveWindow)
	}
}

// testable is a driver that can be asked whether a device answers.
type testable struct {
	browsing
	check func(context.Context) error
}

func (d *testable) Check(ctx context.Context, _ contracts.DiscoveryRequest) error {
	return d.check(ctx)
}

// "Test connection" answers yes, or no and why, and lists nothing.
func TestAConnectionTestIsNotABrowse(t *testing.T) {
	for _, tc := range []struct {
		name   string
		err    error
		status contracts.DiscoveryResponseStatus
	}{
		{"it answers", nil, contracts.DiscoveryResponseStatusOk},
		{"it does not", errors.New("connection refused"), contracts.DiscoveryResponseStatusFailed},
		{"it never will", Refuse("unencrypted"), contracts.DiscoveryResponseStatusRefused},
	} {
		t.Run(tc.name, func(t *testing.T) {
			d := &testable{check: func(context.Context) error { return tc.err }}
			d.protocol, d.nodes = "opcua", []driver.Node{{Address: "ns=2;s=A", Name: "A"}}
			req := request(contracts.DiscoveryRequestProtocolOpcua)
			req.Mode = contracts.DiscoveryRequestModeConnect
			res := Answer(context.Background(), req, registryWith(d), clock)

			eachAnswerIsPublishable(t, res)
			if res.Status != tc.status || len(res.Nodes) != 0 || len(d.sawRequests) != 0 {
				t.Errorf("status %q with %d nodes after %d browses, want %q and none",
					res.Status, len(res.Nodes), len(d.sawRequests), tc.status)
			}
			if tc.err != nil && !strings.Contains(*res.Error, tc.err.Error()) {
				t.Errorf("the reason was lost: %q", *res.Error)
			}
			if res.CorrelationId != req.CorrelationId {
				t.Error("nobody can tell what this answers")
			}
		})
	}
}

// Modbus has nothing to browse, and can be tested all the same.
func TestAModbusDeviceIsNamedOnlyToTestIt(t *testing.T) {
	modbus := request(contracts.DiscoveryRequestProtocolModbusTcp)
	if err := contracts.ValidateDiscoveryRequest(modbus); err != nil {
		t.Errorf("a browse, which is answered with a refusal: %v", err)
	}
	modbus.Mode = contracts.DiscoveryRequestModeConnect
	if err := contracts.ValidateDiscoveryRequest(modbus); err == nil {
		t.Error("a test that does not say where the device is was accepted")
	}
	modbus.ModbusTcp = &contracts.ModbusTcpConnection{Host: "10.0.0.5", Port: 502}
	if err := contracts.ValidateDiscoveryRequest(modbus); err != nil {
		t.Errorf("a connection test: %v", err)
	}
	modbus.Mode = contracts.DiscoveryRequestModeBrowse
	if err := contracts.ValidateDiscoveryRequest(modbus); err == nil {
		t.Error("a browse of a device that cannot be browsed was accepted")
	}
}
