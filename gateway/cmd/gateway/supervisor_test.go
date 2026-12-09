package main

import (
	"context"
	"strings"
	"testing"
	"time"

	"uns/gateway/internal/bootstrap"
	"uns/gateway/internal/contracts"
	"uns/gateway/internal/modbus"
	"uns/gateway/internal/mqttin"
	"uns/gateway/internal/source"
)

// configFor builds a configuration whose single source points at a port
// nothing answers on, so its sources can never come up.
func configFor(revision int) *contracts.GatewayConfig {
	return &contracts.GatewayConfig{
		Revision:  revision,
		GatewayId: "gw1",
		Sources: []contracts.Source{{
			SourceId: "plc1",
			Protocol: contracts.SourceProtocolOpcua,
			Opcua: &contracts.OpcuaSettings{
				Endpoint:       "opc.tcp://127.0.0.1:1",
				SecurityPolicy: contracts.OpcuaSettingsSecurityPolicyNone,
				SecurityMode:   contracts.OpcuaSettingsSecurityModeNone,
				Tags:           []string{"ns=2;s=Missing"},
			},
		}},
	}
}

func newTestSupervisor(t *testing.T) *supervisor {
	t.Helper()
	samples := make(chan source.Sample, 1024)
	t.Cleanup(func() {
		// Drain whatever the sources managed to produce.
		for {
			select {
			case <-samples:
			default:
				return
			}
		}
	})
	return newSupervisor(
		bootstrap.Settings{GatewayID: "gw1", AllowInsecure: true},
		samples,
		newSourceStates(),
	)
}

// A configuration whose sources never come up must leave no configuration in
// effect.
//
// It used to leave itself in effect: start set running before waiting for the
// sources and never cleared it when the wait failed. The gateway then had a
// revision in effect with nothing running, and HandleDesired ignores any
// desired revision at or below the one in effect -- so the retained deploy
// message, which carries exactly that revision, was dropped on every
// reconnect. A gateway that restarted while its PLC was unreachable for more
// than connectWait collected nothing until somebody published a higher
// revision, and rolling back to an earlier one was impossible for the same
// reason.
func TestFailedApplyLeavesNoConfigurationInEffect(t *testing.T) {
	sup := newTestSupervisor(t)
	t.Cleanup(sup.Close)

	ctx, cancel := context.WithTimeout(context.Background(), 3*connectWait)
	defer cancel()

	if err := sup.Apply(ctx, configFor(7)); err == nil {
		t.Fatal("Apply should fail when no source can connect")
	}

	if got := sup.Running(); got != nil {
		t.Errorf("Running() is revision %d after a failed apply, want nil: the "+
			"gateway would ignore the retained deploy of that same revision",
			got.Revision)
	}
	if got := sup.Revision(); got != 0 {
		t.Errorf("Revision() = %d after a failed apply, want 0", got)
	}
}

// A failed apply must not disturb the configuration that was working.
func TestFailedApplyKeepsThePreviousRevisionInEffect(t *testing.T) {
	sup := newTestSupervisor(t)
	t.Cleanup(sup.Close)

	ctx, cancel := context.WithTimeout(context.Background(), 6*connectWait)
	defer cancel()

	// A configuration with no sources at all comes up trivially, which is
	// enough to establish "something is running".
	good := &contracts.GatewayConfig{Revision: 3, GatewayId: "gw1"}
	if err := sup.Apply(ctx, good); err != nil {
		t.Fatalf("a configuration with no sources should apply: %v", err)
	}

	if err := sup.Apply(ctx, configFor(4)); err == nil {
		t.Fatal("Apply should fail when no source can connect")
	}
	if got := sup.Revision(); got != 3 {
		t.Errorf("Revision() = %d after a failed apply, want 3: the working "+
			"revision must stay in effect", got)
	}
}

// The cached configuration must keep trying when its sources do not come up.
//
// This is the start-up case: a gateway restarting during a broker outage reads
// its last-good configuration from disk because nothing can tell it anything.
// Apply would roll that back after connectWait and leave the gateway idle with
// a configuration it knew was good -- collecting nothing while its PLC was
// perhaps still booting, and unable to be told anything because the broker was
// the thing that was down.
func TestCachedConfigurationKeepsTryingWhenSourcesAreDown(t *testing.T) {
	sup := newTestSupervisor(t)
	t.Cleanup(sup.Close)

	ctx, cancel := context.WithTimeout(context.Background(), 3*connectWait)
	defer cancel()

	cfg := configFor(9)
	err := sup.StartCached(ctx, cfg)
	if err == nil {
		t.Fatal("StartCached should report that the sources did not connect")
	}

	running := sup.Running()
	if running == nil {
		t.Fatal("the cached configuration must stay in effect so its sources " +
			"keep retrying")
	}
	if running.Revision != 9 {
		t.Errorf("Revision() = %d, want 9", running.Revision)
	}

	// The source is known and reporting itself down, which is what an
	// operator needs to see, rather than the source being absent entirely.
	states := sup.states.snapshot()
	if len(states) == 0 {
		t.Error("no source state reported; the sources were not left running")
	}
	for id, st := range states {
		if st.Connected {
			t.Errorf("source %s reports connected against a dead endpoint", id)
		}
	}
}

// A desired configuration arriving while init is still running must not be
// dropped.
//
// handle is called from paho's router as soon as the subscription made in
// OnConnectionUp delivers the retained message; init runs in main only after
// the publisher's connections are built and the cached configuration has been
// applied, which can be twenty seconds later. The two therefore overlap in
// every run. While the channel that signals readiness was created lazily by
// whichever of them got there first, both could allocate one: init closed its
// own and handle waited thirty seconds on an orphan before giving up on the
// only configuration message the gateway would receive until the next deploy.
//
// Run with -race, this fails on the unsynchronised field writes as well.
func TestDesiredConfigArrivingDuringInitIsNotDropped(t *testing.T) {
	for attempt := 0; attempt < 50; attempt++ {
		d := newDeployHandler()
		sup := newTestSupervisor(t)
		states := newSourceStates()

		handled := make(chan struct{})
		go func() {
			// Not a desired topic, so handle returns as soon as it is past the
			// readiness gate: what is under test is the gate itself.
			d.handle("some/other/topic", []byte("{}"))
			close(handled)
		}()

		d.init(context.Background(), nil,
			bootstrap.Settings{GatewayID: "gw1"}, sup, states)

		select {
		case <-handled:
		case <-time.After(5 * time.Second):
			t.Fatalf("attempt %d: handle was still waiting to be released; a "+
				"retained desired configuration would have been dropped", attempt)
		}
		sup.Close()
	}
}

// modbusConfig is a valid Modbus source. Tests about dispatch narrow the
// supervisor's registry rather than relying on a protocol being unimplemented:
// that window closes the day its driver lands, and a test that depended on it
// would then pass for the wrong reason or have to be deleted.
func modbusConfig(revision int) *contracts.GatewayConfig {
	return &contracts.GatewayConfig{
		Revision:  revision,
		GatewayId: "gw1",
		Sources: []contracts.Source{{
			SourceId: "press1",
			Protocol: contracts.SourceProtocolModbusTcp,
			ModbusTcp: &contracts.ModbusTcpSettings{
				Host: "10.0.0.5", Port: 502, UnitId: 1,
				PollIntervalMs: 1000, TimeoutMs: 1000, MaxRegistersPerRead: 125,
				Tags: []contracts.ModbusTag{{
					Name: "cycle", Area: contracts.ModbusTagAreaCoil,
					Address: 0, Type: contracts.ModbusTagTypeBool,
				}},
			},
		}},
	}
}

// withoutDriver returns a supervisor that cannot run one protocol, which is
// the state of any gateway between a protocol landing in the contract and its
// driver being written.
func withoutDriver(t *testing.T, protocol string) *supervisor {
	t.Helper()
	s := newTestSupervisor(t)
	if _, ok := s.drivers[protocol]; !ok {
		t.Fatalf("the registry has no %q driver to remove; this test is testing nothing", protocol)
	}
	delete(s.drivers, protocol)
	return s
}

// A configuration naming a protocol with no driver must be refused, not
// half-applied. Skipping the source and starting the rest would have the
// gateway report the revision applied while the device it was deployed for
// went uncollected -- and nothing on the console would say so, because a
// source that was never started reports no health at all.
func TestAConfigurationNamingAProtocolWithNoDriverIsRefused(t *testing.T) {
	s := withoutDriver(t, "modbus_tcp")
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	err := s.Apply(ctx, modbusConfig(1))
	if err == nil {
		t.Fatal("a source whose protocol has no driver must not be applied")
	}
	if !strings.Contains(err.Error(), "modbus_tcp") {
		t.Errorf("the error must name the protocol, got: %v", err)
	}
	if !strings.Contains(err.Error(), "press1") {
		t.Errorf("the error must name the source, got: %v", err)
	}
	if !strings.Contains(err.Error(), "opcua") {
		t.Errorf("the error must say what this gateway does speak, got: %v", err)
	}
	if s.Running() != nil {
		t.Error("nothing may be in effect after a refused configuration")
	}

	// The cached-configuration path takes the same refusal. It is the one path
	// that deliberately leaves sources running when they do not connect, so it
	// is the one that could leave an unrunnable configuration in effect.
	if err := s.StartCached(ctx, modbusConfig(2)); err == nil {
		t.Error("a cached configuration with no driver must be refused too")
	}
	if s.Running() != nil {
		t.Error("nothing may be in effect after a refused cached configuration")
	}
}

// A mixed configuration is refused whole. The OPC UA source in it is
// perfectly runnable, which is exactly why this is worth pinning: starting it
// and skipping the other is the tempting, wrong behaviour.
func TestAConfigurationIsRefusedWholeNotPerSource(t *testing.T) {
	s := withoutDriver(t, "modbus_tcp")
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	mixed := configFor(1)
	mixed.Sources = append(mixed.Sources, modbusConfig(1).Sources[0])

	if err := s.Apply(ctx, mixed); err == nil {
		t.Fatal("a configuration with one undriveable source must be refused whole")
	}
	if s.Running() != nil {
		t.Error("nothing may be in effect")
	}
	if up := s.states.snapshot(); len(up) != 0 {
		t.Errorf("no source may have been started, got health for %v", up)
	}
}

// The registry and the schema's protocol enum are pinned together here.
//
// They are allowed to differ -- the enum says what a configuration may name,
// the registry says what this binary can do, and a protocol lands in the
// contract before its driver exists -- but the difference has to be a decision
// rather than an oversight. A protocol added to the schema and forgotten here
// fails this test instead of being refused at deploy time on a customer's
// gateway.
func TestEveryProtocolInTheContractIsEitherDrivenOrKnowinglyNot(t *testing.T) {
	s := newTestSupervisor(t)

	// Update this when a driver lands. Empty means every protocol the
	// contract names can actually be collected from.
	undriven := map[string]string{}

	for _, p := range []contracts.SourceProtocol{
		contracts.SourceProtocolOpcua,
		contracts.SourceProtocolModbusTcp,
		contracts.SourceProtocolMqtt,
	} {
		d, err := s.drivers.For(string(p))
		if why, expected := undriven[string(p)]; expected {
			if err == nil {
				t.Errorf("%s is listed as undriven (%s) but a driver is registered; "+
					"remove it from the list", p, why)
			}
			continue
		}
		if err != nil {
			t.Errorf("%s is in the contract with no driver and is not listed as undriven: %v", p, err)
			continue
		}
		if d.Protocol() != string(p) {
			t.Errorf("the driver registered for %s answers %q", p, d.Protocol())
		}
	}
}

// The registry is keyed by the driver's own answer rather than by a string
// written beside it, and each driver carries the gateway-wide settings that
// apply to its protocol.
func TestTheRegistryIsKeyedByTheDriversOwnProtocol(t *testing.T) {
	s := newTestSupervisor(t)

	d, err := s.drivers.For("opcua")
	if err != nil {
		t.Fatalf("the opcua driver must be registered: %v", err)
	}
	if d.Protocol() != "opcua" {
		t.Errorf("registered under opcua but answers %q", d.Protocol())
	}

	// GW_ALLOW_INSECURE is a gateway-wide setting bound into the driver, not
	// something a configuration can ask for.
	opcua, ok := d.(source.Driver)
	if !ok {
		t.Fatalf("opcua is served by %T", d)
	}
	if opcua.AllowInsecure != s.settings.AllowInsecure {
		t.Errorf("driver AllowInsecure=%v, gateway setting=%v",
			opcua.AllowInsecure, s.settings.AllowInsecure)
	}

	// Modbus TCP has no authentication or encryption to allow or refuse, so
	// its driver holds no settings at all. A field appearing on it would mean
	// the protocol had grown something this comment denies.
	m, err := s.drivers.For("modbus_tcp")
	if err != nil {
		t.Fatalf("the modbus_tcp driver must be registered: %v", err)
	}
	if _, ok := m.(modbus.Driver); !ok {
		t.Errorf("modbus_tcp is served by %T", m)
	}

	// The foreign-broker driver takes the same gateway-wide switch as OPC UA,
	// because mqtt:// puts the credentials on the wire exactly as None does.
	q, err := s.drivers.For("mqtt")
	if err != nil {
		t.Fatalf("the mqtt driver must be registered: %v", err)
	}
	in, ok := q.(mqttin.Driver)
	if !ok {
		t.Fatalf("mqtt is served by %T", q)
	}
	if in.AllowInsecure != s.settings.AllowInsecure {
		t.Errorf("driver AllowInsecure=%v, gateway setting=%v",
			in.AllowInsecure, s.settings.AllowInsecure)
	}
}
