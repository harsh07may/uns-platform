package main

import (
	"context"
	"encoding/json"
	"strings"
	"sync"
	"testing"
	"time"

	"uns/gateway/internal/bootstrap"
	"uns/gateway/internal/contracts"
	"uns/gateway/internal/driver"
	"uns/gateway/internal/health"
	"uns/gateway/internal/modbus"
	"uns/gateway/internal/mqttin"
	"uns/gateway/internal/source"
)

// configFor builds a configuration whose single source points at a port
// nothing answers on.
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

// plant is a driver whose devices are in the test's hands. It answers for
// OPC UA, and a source's endpoint names its device.
type plant struct {
	mu      sync.Mutex
	off     map[string]bool // devices that do not answer
	starts  map[string]int
	running map[string]int
	overlap bool // two runs of one source at once
}

func (p *plant) Protocol() string { return "opcua" }

func (p *plant) Run(ctx context.Context, src contracts.Source, _ chan<- driver.Sample, state driver.StateFunc) error {
	id := string(src.SourceId)
	p.mu.Lock()
	p.starts[id]++
	p.running[id]++
	p.overlap = p.overlap || p.running[id] > 1
	up := !p.off[src.Opcua.Endpoint]
	p.mu.Unlock()
	if up {
		state(id, true, "", time.Now())
	} else {
		state(id, false, "source "+id+": connection refused", time.Now())
	}
	<-ctx.Done()
	// A session takes a moment to close.
	time.Sleep(20 * time.Millisecond)
	p.mu.Lock()
	p.running[id]--
	p.mu.Unlock()
	return nil
}

func (p *plant) started(id string) int {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.starts[id]
}

func (p *plant) isRunning(id string) bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.running[id] > 0
}

func newPlant(t *testing.T, off ...string) (*supervisor, *plant) {
	t.Helper()
	p := &plant{off: map[string]bool{}, starts: map[string]int{}, running: map[string]int{}}
	for _, device := range off {
		p.off["opc.tcp://"+device] = true
	}
	s := newTestSupervisor(t)
	s.drivers["opcua"] = p
	t.Cleanup(s.Close)
	return s, p
}

// reading is a configuration with one source per "source=device".
func reading(revision int, sources ...string) *contracts.GatewayConfig {
	cfg := &contracts.GatewayConfig{Revision: revision, GatewayId: "gw1", Sources: []contracts.Source{}}
	for _, s := range sources {
		id, device, _ := strings.Cut(s, "=")
		src := configFor(revision).Sources[0]
		src.SourceId = id
		src.Opcua.Endpoint = "opc.tcp://" + device
		cfg.Sources = append(cfg.Sources, src)
	}
	return cfg
}

func eventually(t *testing.T, what string, cond func() bool) {
	t.Helper()
	for deadline := time.Now().Add(5 * time.Second); !cond(); time.Sleep(5 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatalf("timed out waiting for %s", what)
		}
	}
}

func mustApply(t *testing.T, s *supervisor, cfg *contracts.GatewayConfig) {
	t.Helper()
	if err := s.Apply(context.Background(), cfg); err != nil {
		t.Fatalf("apply revision %d: %v", cfg.Revision, err)
	}
}

// A runtime reads many devices, and one of them being switched off is an
// ordinary day. It used to refuse the whole configuration, so nobody could add
// a device while another one was down.
func TestADeviceThatIsOffDoesNotHoldBackTheOthers(t *testing.T) {
	s, p := newPlant(t, "dead")
	began := time.Now()
	mustApply(t, s, reading(1, "press=alive", "oven=dead"))
	if took := time.Since(began); took > time.Second {
		t.Errorf("applying took %s: it waited for a device", took)
	}
	if s.Revision() != 1 {
		t.Errorf("Revision() = %d, want 1", s.Revision())
	}
	eventually(t, "both to be tried", func() bool { return p.isRunning("press") && p.isRunning("oven") })
	eventually(t, "the press to be up", func() bool { return s.states.snapshot()["press"].Connected })

	// It is reported down, not left out: left out, nothing would say so.
	oven, known := s.states.snapshot()["oven"]
	if !known || oven.Connected {
		t.Errorf("oven: known=%v connected=%v, want it reported down", known, oven.Connected)
	}
}

// Adding a device must not interrupt the ones already being read.
func TestOnlyWhatChangedIsRestarted(t *testing.T) {
	s, p := newPlant(t)
	mustApply(t, s, reading(1, "press=a"))
	eventually(t, "the press", func() bool { return p.isRunning("press") })

	mustApply(t, s, reading(2, "press=a", "oven=b"))
	eventually(t, "the oven", func() bool { return p.isRunning("oven") })
	if n := p.started("press"); n != 1 {
		t.Errorf("the press was started %d times, want 1: its settings did not change", n)
	}

	mustApply(t, s, reading(3, "press=c", "oven=b"))
	eventually(t, "the press at its new address", func() bool { return p.started("press") == 2 })
	if n := p.started("oven"); n != 1 {
		t.Errorf("the oven was started %d times, want 1", n)
	}
	if p.overlap {
		t.Error("the press ran twice at once: its readings would have been published twice")
	}
	if s.Revision() != 3 {
		t.Errorf("Revision() = %d, want 3", s.Revision())
	}
}

// A source given a new address is not connected until it says so.
func TestAChangedSourceIsDownUntilItConnects(t *testing.T) {
	s, _ := newPlant(t, "dead")
	mustApply(t, s, reading(1, "press=alive"))
	eventually(t, "the press to be up", func() bool { return s.states.snapshot()["press"].Connected })
	mustApply(t, s, reading(2, "press=dead"))
	if s.states.snapshot()["press"].Connected {
		t.Error("the press is reported up at an address that does not answer")
	}
}

// The last device can be taken away like any other.
// "Not connected" sends a person to look for the cause. The runtime knows it.
func TestAReasonIsKeptUntilThereIsABetterOne(t *testing.T) {
	s := newSourceStates()
	began := time.Date(2026, 12, 29, 9, 0, 0, 0, time.UTC)
	at := func(minutes int) time.Time { return began.Add(time.Duration(minutes) * time.Minute) }
	for i, step := range []struct {
		connected    bool
		reason, want string
		since        time.Time
	}{
		{false, "", "", at(0)},
		{false, "source press: no such host", "no such host", at(0)},
		{false, "", "no such host", at(0)},
		{false, "connection refused", "connection refused", at(0)},
		{true, "", "", at(4)},
		{false, "", "", at(5)},
		{false, strings.Repeat("é", 400), strings.Repeat("é", 300), at(5)},
	} {
		s.set("press", step.connected, step.reason, at(i))
		got := s.snapshot()["press"]
		if got.Connected != step.connected || got.Error != step.want || !got.Since.Equal(step.since) {
			t.Fatalf("step %d: got %+v, want error %q since %s", i, got, step.want, step.since)
		}
	}
}

// "Data stopped" is told from this. A device that lost its connection and got
// it back has not sent anything new by that alone.
func TestHealthSaysWhenADeviceLastSentSomething(t *testing.T) {
	s := newSourceStates()
	began := time.Date(2026, 12, 29, 9, 0, 0, 0, time.UTC)
	s.set("press", true, "", began)
	s.set("quiet", true, "", began)
	s.saw("press", began.Add(time.Minute))
	s.saw("removed", began)
	s.set("press", false, "no route to host", began.Add(2*time.Minute))
	s.set("press", true, "", began.Add(3*time.Minute))

	payload, err := health.OnlinePayload("edge", health.NewMetrics(), s.snapshot(), 1)
	if err != nil {
		t.Fatal(err)
	}
	var got contracts.Health
	if err := json.Unmarshal(payload, &got); err != nil {
		t.Fatal(err)
	}
	if last := got.Sources["press"].LastValue; last == nil || !last.Equal(began.Add(time.Minute)) {
		t.Errorf("press last sent at %v, want %s", last, began.Add(time.Minute))
	}
	if last := got.Sources["quiet"].LastValue; last != nil {
		t.Errorf("quiet has sent nothing and says %s", last)
	}
	if len(got.Sources) != 2 {
		t.Errorf("a removed device is back: %v", got.Sources)
	}
}

// A device that is switched off says so through the whole supervisor.
func TestADeviceThatIsOffSaysWhy(t *testing.T) {
	s, _ := newPlant(t, "press")
	if err := s.Apply(t.Context(), reading(1, "press=press")); err != nil {
		t.Fatal(err)
	}
	for deadline := time.Now().Add(2 * time.Second); s.states.snapshot()["press"].Error != "connection refused"; time.Sleep(time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatalf("got %+v", s.states.snapshot()["press"])
		}
	}
}

func TestRemovingEverySourceStopsThem(t *testing.T) {
	s, p := newPlant(t)
	mustApply(t, s, reading(1, "press=a", "oven=b"))
	eventually(t, "both", func() bool { return p.isRunning("press") && p.isRunning("oven") })
	mustApply(t, s, reading(2))
	if p.isRunning("press") || p.isRunning("oven") {
		t.Error("a source that was removed is still being read")
	}
	if s.Revision() != 2 {
		t.Errorf("Revision() = %d, want 2", s.Revision())
	}
}

// A configuration this gateway cannot run disturbs nothing.
func TestARefusedConfigurationLeavesTheRunningOneAlone(t *testing.T) {
	s, p := newPlant(t)
	mustApply(t, s, reading(3, "press=a"))
	eventually(t, "the press", func() bool { return p.isRunning("press") })

	delete(s.drivers, "modbus_tcp")
	bad := reading(4, "press=b")
	bad.Sources = append(bad.Sources, modbusConfig(4).Sources[0])
	if err := s.Apply(context.Background(), bad); err == nil {
		t.Fatal("a source whose protocol has no driver must not be applied")
	}
	if s.Revision() != 3 || p.started("press") != 1 || !p.isRunning("press") {
		t.Errorf("revision %d, press started %d times, running %v; want revision 3 and the press left alone",
			s.Revision(), p.started("press"), p.isRunning("press"))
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
