package modbus

import (
	"context"
	"strings"
	"sync"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/driver"
)

// settings builds a settings object with the schema's defaults applied, the
// way a parsed configuration would. The driver refuses zeroes here on
// purpose, so a test that forgot one would fail with that message rather than
// behaving oddly.
func settings(d *fakeDevice, tags ...contracts.ModbusTag) *contracts.ModbusTcpSettings {
	return &contracts.ModbusTcpSettings{
		Host:                "127.0.0.1",
		Port:                d.port(),
		UnitId:              1,
		PollIntervalMs:      10,
		TimeoutMs:           200,
		MaxRegistersPerRead: MaxRegistersPerRead,
		Tags:                tags,
	}
}

func sourceFor(m *contracts.ModbusTcpSettings) contracts.Source {
	return contracts.Source{
		SourceId:  "press1",
		Protocol:  contracts.SourceProtocolModbusTcp,
		ModbusTcp: m,
	}
}

func tag(name string, area contracts.ModbusTagArea, address int,
	typ contracts.ModbusTagType, order contracts.ModbusTagWordOrder) contracts.ModbusTag {
	return contracts.ModbusTag{
		Name: name, Area: area, Address: address, Type: typ, WordOrder: order,
	}
}

// collector gathers what a driver publishes and what it says about its own
// connection.
type collector struct {
	mu        sync.Mutex
	samples   []driver.Sample
	states    []bool
	connected bool
	reason    string
}

func (c *collector) state(_ string, connected bool, reason string, _ time.Time) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.states = append(c.states, connected)
	c.connected, c.reason = connected, reason
}

func (c *collector) why() string {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.reason
}

func (c *collector) snapshot() []driver.Sample {
	c.mu.Lock()
	defer c.mu.Unlock()
	return append([]driver.Sample(nil), c.samples...)
}

func (c *collector) isConnected() bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.connected
}

func (c *collector) count() int { return len(c.snapshot()) }

// latest is the most recent sample for a tag, or false when there is none.
func (c *collector) latest(name string) (driver.Sample, bool) {
	all := c.snapshot()
	for i := len(all) - 1; i >= 0; i-- {
		if all[i].Address == name {
			return all[i], true
		}
	}
	return driver.Sample{}, false
}

// run starts the driver and collects from it until the test ends.
func run(t *testing.T, cfg contracts.Source) *collector {
	t.Helper()
	c := &collector{}
	samples := make(chan driver.Sample, 4096)
	ctx, cancel := context.WithCancel(context.Background())

	done := make(chan error, 1)
	go func() { done <- Driver{}.Run(ctx, cfg, samples, c.state) }()
	go func() {
		for s := range samples {
			c.mu.Lock()
			c.samples = append(c.samples, s)
			c.mu.Unlock()
		}
	}()

	t.Cleanup(func() {
		cancel()
		select {
		case err := <-done:
			if err != nil {
				t.Errorf("the driver returned an error on shutdown: %v", err)
			}
		case <-time.After(5 * time.Second):
			t.Error("the driver did not stop within 5 s of its context being cancelled")
		}
	})
	return c
}

func TestItPollsAndPublishesEveryTag(t *testing.T) {
	d := newFakeDevice(t)
	d.setRegisters(10, 0x0000, 0x0064) // 100 as a big-endian int32
	d.setBit(3, true)

	c := run(t, sourceFor(settings(d,
		tag("tonnage", contracts.ModbusTagAreaHoldingRegister, 10,
			contracts.ModbusTagTypeInt32, contracts.ModbusTagWordOrderBig),
		tag("running", contracts.ModbusTagAreaCoil, 3,
			contracts.ModbusTagTypeBool, contracts.ModbusTagWordOrderBig),
	)))

	waitFor(t, 5*time.Second, "both tags to arrive", func() bool {
		_, a := c.latest("tonnage")
		_, b := c.latest("running")
		return a && b
	})

	s, _ := c.latest("tonnage")
	if s.Value != int32(100) {
		t.Errorf("tonnage = %v (%T), want int32 100", s.Value, s.Value)
	}
	if s.DataType != "Int32" {
		t.Errorf("tonnage type = %q, want Int32", s.DataType)
	}
	if s.Quality != driver.Good {
		t.Errorf("tonnage quality = %v, want good", s.Quality)
	}
	if s.SourceID != "press1" {
		t.Errorf("source = %q, want press1", s.SourceID)
	}
	// The address carried downstream is the tag's name, which is what the
	// schema says appears in the raw topic: a register number would make a
	// model break the day a device's map is rearranged.
	if s.Address != "tonnage" {
		t.Errorf("address = %q, want the tag's name", s.Address)
	}

	b, _ := c.latest("running")
	if b.Value != true {
		t.Errorf("running = %v, want true", b.Value)
	}
	if b.DataType != "Boolean" {
		t.Errorf("running type = %q, want Boolean", b.DataType)
	}

	if !c.isConnected() {
		t.Error("a device that is answering must be reported connected")
	}
}

// The must-fail that matters most. A device that goes away must be reported
// down and must stop producing values. Re-publishing the last value, or
// publishing it as bad, would both be the gateway inventing a reading for a
// device it cannot reach -- and a wrong number that keeps arriving is worse
// than no number, because every consumer treats it as current.
func TestADeviceThatIsNotThereSaysWhy(t *testing.T) {
	d := newFakeDevice(t)
	cfg := settings(d, tag("count", contracts.ModbusTagAreaHoldingRegister, 0,
		contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig))
	cfg.Host, cfg.Port = "127.0.0.1", 1
	c := run(t, sourceFor(cfg))
	waitFor(t, 5*time.Second, "the reason", func() bool { return strings.Contains(c.why(), "connection refused") })
}

func TestADeviceGoingAwayIsNotReportedAsData(t *testing.T) {
	d := newFakeDevice(t)
	d.setRegisters(0, 0x0007)
	d.closeAfter = 1

	c := run(t, sourceFor(settings(d,
		tag("count", contracts.ModbusTagAreaHoldingRegister, 0,
			contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
	)))

	waitFor(t, 5*time.Second, "the first reading", func() bool { return c.count() >= 1 })
	waitFor(t, 5*time.Second, "the source to be reported down", func() bool {
		return !c.isConnected()
	})

	waitFor(t, 5*time.Second, "a reason for it", func() bool { return c.why() != "" })

	// Whatever arrived before the device went is fine and must be good. What
	// matters is that nothing arrives while it is gone.
	before := c.count()
	time.Sleep(300 * time.Millisecond)
	if after := c.count(); after != before {
		t.Errorf("%d samples arrived while the device was unreachable; "+
			"a gone device produces no readings, not stale ones", after-before)
	}

	for _, s := range c.snapshot() {
		if s.Quality != driver.Good {
			t.Errorf("sample %v was published with quality %v; a disconnection is "+
				"reported through health, not as a bad reading", s.Address, s.Quality)
		}
	}

	// And it must have said it was connected before it said it was not, so
	// the modelling engine sees a transition it can mark tags stale from.
	c.mu.Lock()
	states := append([]bool(nil), c.states...)
	c.mu.Unlock()
	sawUp := false
	for _, up := range states {
		if up {
			sawUp = true
		}
		if sawUp && !up {
			return
		}
	}
	t.Errorf("health went %v; a device that answered and then went must report both", states)
}

// A device that comes back must be collected from again, without the gateway
// being told anything. A PLC restarting is normal operation.
func TestItReconnectsWhenTheDeviceComesBack(t *testing.T) {
	d := newFakeDevice(t)
	d.setRegisters(0, 0x0001)
	d.closeAfter = 1

	c := run(t, sourceFor(settings(d,
		tag("count", contracts.ModbusTagAreaHoldingRegister, 0,
			contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
	)))

	waitFor(t, 5*time.Second, "the first reading", func() bool { return c.count() >= 1 })
	waitFor(t, 5*time.Second, "the source to be reported down", func() bool {
		return !c.isConnected()
	})

	// Stop dropping the connection and change the value, so a second reading
	// cannot be the first one arriving late.
	d.mu.Lock()
	d.closeAfter = 0
	d.mu.Unlock()
	d.setRegisters(0, 0x0002)

	waitFor(t, 10*time.Second, "the device to be collected from again", func() bool {
		s, ok := c.latest("count")
		return ok && s.Value == uint16(2)
	})
	if !c.isConnected() {
		t.Error("a device answering again must be reported connected again")
	}
}

// A device that refuses a merged range is the usual consequence of a hole in
// its address map. Taking every tag in the block down with it would lose the
// ones the device would happily serve, so the block is split and the tags are
// read one at a time from then on.
func TestARefusedRangeIsSplitRatherThanAbandoned(t *testing.T) {
	d := newFakeDevice(t)
	d.setRegisters(0, 0x00AA)
	d.setRegisters(50, 0x00BB)
	// Address 20 is unmapped: any request whose range covers it is refused,
	// which is how a real device with a gap behaves.
	d.exceptFor = func(_ byte, address, quantity int) byte {
		if address <= 20 && 20 < address+quantity {
			return 0x02 // illegal data address
		}
		return 0
	}

	c := run(t, sourceFor(settings(d,
		tag("low", contracts.ModbusTagAreaHoldingRegister, 0,
			contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
		tag("high", contracts.ModbusTagAreaHoldingRegister, 50,
			contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
	)))

	waitFor(t, 5*time.Second, "both tags to arrive despite the hole between them", func() bool {
		lo, a := c.latest("low")
		hi, b := c.latest("high")
		return a && b && lo.Value == uint16(0xAA) && hi.Value == uint16(0xBB)
	})

	if !c.isConnected() {
		t.Error("an exception is the device answering; it must not be read as a disconnection")
	}

	// The split must be permanent: once the device has refused the range, the
	// driver must stop asking for it every poll.
	waitFor(t, 5*time.Second, "several polls", func() bool { return c.count() > 12 })
	wide := 0
	for _, r := range d.snapshotRequests() {
		if r.address <= 20 && 20 < r.address+r.quantity {
			wide++
		}
	}
	if wide > 2 {
		t.Errorf("the refused range was requested %d times; the split must be permanent", wide)
	}
}

// A single address the device refuses is the device being there and saying no,
// which is bad data rather than no data. Publishing nothing would leave the
// tag looking merely stale, which is a different fault with a different fix.
func TestASingleRefusedAddressIsPublishedAsBad(t *testing.T) {
	d := newFakeDevice(t)
	d.exceptFor = func(byte, int, int) byte { return 0x02 }

	c := run(t, sourceFor(settings(d,
		tag("missing", contracts.ModbusTagAreaHoldingRegister, 7,
			contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
	)))

	waitFor(t, 5*time.Second, "the refused tag to be published as bad", func() bool {
		s, ok := c.latest("missing")
		return ok && s.Quality == driver.Bad
	})
	s, _ := c.latest("missing")
	if s.Value != nil {
		t.Errorf("a refused tag carries no value, got %v", s.Value)
	}
	if s.DataType != "UInt16" {
		t.Errorf("a refused tag keeps its configured type, got %q", s.DataType)
	}
	if !c.isConnected() {
		t.Error("the device is answering, so it must be reported connected")
	}
}

// Settings reach a driver from a decoded configuration, where the generated
// UnmarshalJSON has applied the schema's defaults. A struct built in Go code
// carries zeroes, and a zero poll interval or a zero block size is broken in a
// way that would be hard to see from the outside.
func TestZeroSettingsAreRefusedRatherThanInterpreted(t *testing.T) {
	d := newFakeDevice(t)
	for _, tc := range []struct {
		field string
		edit  func(*contracts.ModbusTcpSettings)
	}{
		{"port", func(m *contracts.ModbusTcpSettings) { m.Port = 0 }},
		{"poll_interval_ms", func(m *contracts.ModbusTcpSettings) { m.PollIntervalMs = 0 }},
		{"timeout_ms", func(m *contracts.ModbusTcpSettings) { m.TimeoutMs = 0 }},
		{"max_registers_per_read", func(m *contracts.ModbusTcpSettings) { m.MaxRegistersPerRead = 0 }},
	} {
		t.Run(tc.field, func(t *testing.T) {
			m := settings(d, tag("t", contracts.ModbusTagAreaHoldingRegister, 0,
				contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig))
			tc.edit(m)

			err := Driver{}.Run(context.Background(), sourceFor(m),
				make(chan driver.Sample, 1), func(string, bool, string, time.Time) {})
			if err == nil {
				t.Fatalf("a zero %s must be refused", tc.field)
			}
			if !strings.Contains(err.Error(), tc.field) {
				t.Errorf("the error must name the field, got: %v", err)
			}
		})
	}
}

// A source handed to the wrong driver is a programming error in the
// supervisor, and reading cfg.ModbusTcp without checking would panic on a nil.
func TestTheDriverRefusesASourceOfAnotherProtocol(t *testing.T) {
	err := Driver{}.Run(context.Background(), contracts.Source{
		SourceId: "plc1",
		Protocol: contracts.SourceProtocolOpcua,
		Opcua: &contracts.OpcuaSettings{
			Endpoint: "opc.tcp://x:4840", Tags: []string{"ns=2;s=A"},
		},
	}, make(chan driver.Sample, 1), func(string, bool, string, time.Time) {})
	if err == nil {
		t.Fatal("an opcua source must not be run by the modbus driver")
	}
	var d Driver
	if d.Protocol() != "modbus_tcp" {
		t.Errorf("Protocol() = %q, want modbus_tcp", d.Protocol())
	}
}

// readBlock's bounds check guards against the planner and the reader
// disagreeing about how many registers a block covers. plan() cannot produce
// such a block today, which is exactly why this reaches past it and builds one
// by hand: without the check, a tag whose registers were not all read would
// decode from whatever the slice happened to hold -- or panic, which at least
// says so.
func TestATagThatRunsPastItsResponseIsNotDecoded(t *testing.T) {
	d := newFakeDevice(t)
	d.setRegisters(0, 0x1111, 0x2222)
	k := dialFake(t, d)

	// A block that reads two registers but whose tag claims four.
	bad := &block{
		area:  contracts.ModbusTagAreaHoldingRegister,
		fc:    fcReadHoldingRegisters,
		start: 0, quantity: 2,
		tags: []plannedTag{{
			tag: tag("wide", contracts.ModbusTagAreaHoldingRegister, 0,
				contracts.ModbusTagTypeUint64, contracts.ModbusTagWordOrderBig),
			offset: 0,
			words:  4,
		}},
	}

	out := make(chan driver.Sample, 4)
	err := readBlock(context.Background(), k, bad, "press1", out)
	if err == nil {
		t.Fatal("a tag needing four registers of a two-register response must be refused")
	}
	if !strings.Contains(err.Error(), "wide") {
		t.Errorf("the error must name the tag, got: %v", err)
	}
	if len(out) != 0 {
		t.Errorf("%d samples were published from a response that did not hold them", len(out))
	}

	// Same again with the tag sitting past the end rather than overrunning it.
	bad.tags[0].offset = 2
	bad.tags[0].words = 1
	bad.tags[0].tag.Type = contracts.ModbusTagTypeUint16
	if err := readBlock(context.Background(), k, bad, "press1", out); err == nil {
		t.Error("a tag at register 2 of a two-register response must be refused")
	}
	if len(out) != 0 {
		t.Errorf("%d samples were published for a register that was not read", len(out))
	}
}

// Modbus reports nothing on its own, so the poll interval is the only thing
// deciding how current a value can be -- and the only thing standing between
// a gateway and a device it polls flat out. An ignored interval is invisible
// in the data: every value is correct, just read thousands of times a second,
// until the device stops answering anyone.
func TestThePollIntervalIsHonoured(t *testing.T) {
	d := newFakeDevice(t)
	d.setRegisters(0, 1)

	const interval = 120 * time.Millisecond
	const window = 900 * time.Millisecond

	m := settings(d, tag("count", contracts.ModbusTagAreaHoldingRegister, 0,
		contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig))
	m.PollIntervalMs = int(interval / time.Millisecond)

	c := run(t, sourceFor(m))
	waitFor(t, 5*time.Second, "the first reading", func() bool { return c.count() >= 1 })

	start := len(d.snapshotRequests())
	time.Sleep(window)
	polls := len(d.snapshotRequests()) - start

	// One request per interval, give or take scheduling: the bound is loose
	// because CI machines are not metronomes, and tight enough that a driver
	// which ignored the interval would be reading hundreds of times here.
	ideal := int(window / interval)
	if polls > ideal*3 {
		t.Errorf("%d polls in %s at a %s interval; about %d were expected. "+
			"An ignored interval reads the device as fast as it will answer",
			polls, window, interval, ideal)
	}
	if polls == 0 {
		t.Errorf("no polls in %s at a %s interval; the driver stopped reading", window, interval)
	}

	// And a shorter interval really does read more often, so the figure above
	// is not simply the speed of the fake device.
	fast := newFakeDevice(t)
	fast.setRegisters(0, 1)
	fm := settings(fast, tag("count", contracts.ModbusTagAreaHoldingRegister, 0,
		contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig))
	fm.PollIntervalMs = 10

	fc := run(t, sourceFor(fm))
	waitFor(t, 5*time.Second, "the first fast reading", func() bool { return fc.count() >= 1 })
	fastStart := len(fast.snapshotRequests())
	time.Sleep(window)
	fastPolls := len(fast.snapshotRequests()) - fastStart

	if fastPolls <= polls {
		t.Errorf("a 10 ms interval polled %d times and a %s interval polled %d; "+
			"the interval is not being applied", fastPolls, interval, polls)
	}
}
