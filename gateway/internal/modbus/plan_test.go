package modbus

import (
	"context"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/driver"
)

func TestContiguousTagsBecomeOneRequest(t *testing.T) {
	m := &contracts.ModbusTcpSettings{
		Host: "x", Port: 502, UnitId: 1, PollIntervalMs: 1000,
		TimeoutMs: 1000, MaxRegistersPerRead: MaxRegistersPerRead,
		Tags: []contracts.ModbusTag{
			tag("c", contracts.ModbusTagAreaHoldingRegister, 4, contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
			tag("a", contracts.ModbusTagAreaHoldingRegister, 0, contracts.ModbusTagTypeInt32, contracts.ModbusTagWordOrderBig),
			tag("b", contracts.ModbusTagAreaHoldingRegister, 2, contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
		},
	}
	blocks, err := plan(m)
	if err != nil {
		t.Fatal(err)
	}
	if len(blocks) != 1 {
		t.Fatalf("%d requests for three tags inside five registers, want 1", len(blocks))
	}
	b := blocks[0]
	if b.start != 0 || b.quantity != 5 {
		t.Errorf("block covers %d..%d, want 0..4", b.start, b.start+b.quantity-1)
	}
	// Tags are ordered by address regardless of the order they were
	// configured in, and each knows where it sits inside the response. An
	// offset off by one reads the neighbouring register, which is a number.
	want := map[string]int{"a": 0, "b": 2, "c": 4}
	for _, pt := range b.tags {
		if pt.offset != want[pt.tag.Name] {
			t.Errorf("tag %s at offset %d, want %d", pt.tag.Name, pt.offset, want[pt.tag.Name])
		}
	}
}

// Each tag must decode from its own registers. A shared offset, or an offset
// measured from the wrong place, gives every tag in the block a neighbour's
// value -- and every one of those is a plausible reading.
func TestEachTagInAMergedBlockGetsItsOwnRegisters(t *testing.T) {
	d := newFakeDevice(t)
	d.setRegisters(0, 0x0000, 0x0001, 0x0002, 0x0003, 0x0004)

	c := run(t, sourceFor(settings(d,
		tag("at0", contracts.ModbusTagAreaHoldingRegister, 0,
			contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
		tag("at2", contracts.ModbusTagAreaHoldingRegister, 2,
			contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
		tag("at4", contracts.ModbusTagAreaHoldingRegister, 4,
			contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
	)))

	waitFor(t, 5*time.Second, "all three tags", func() bool {
		for _, n := range []string{"at0", "at2", "at4"} {
			if _, ok := c.latest(n); !ok {
				return false
			}
		}
		return true
	})
	for name, want := range map[string]uint16{"at0": 0, "at2": 2, "at4": 4} {
		s, _ := c.latest(name)
		if s.Value != want {
			t.Errorf("%s = %v, want %d", name, s.Value, want)
		}
	}

	// One request, not three: the whole point of merging.
	for _, r := range d.snapshotRequests() {
		if r.quantity != 5 || r.address != 0 {
			t.Errorf("request for %d registers at %d, want 5 at 0", r.quantity, r.address)
			break
		}
	}
}

// A span wider than the configured block size has to be split, because a
// request beyond it is refused by the device every time.
func TestASpanWiderThanTheBlockSizeIsSplit(t *testing.T) {
	m := &contracts.ModbusTcpSettings{
		Host: "x", Port: 502, UnitId: 1, PollIntervalMs: 1000,
		TimeoutMs: 1000, MaxRegistersPerRead: 10,
		Tags: []contracts.ModbusTag{
			tag("a", contracts.ModbusTagAreaHoldingRegister, 0, contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
			tag("b", contracts.ModbusTagAreaHoldingRegister, 9, contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
			tag("c", contracts.ModbusTagAreaHoldingRegister, 10, contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
		},
	}
	blocks, err := plan(m)
	if err != nil {
		t.Fatal(err)
	}
	if len(blocks) != 2 {
		t.Fatalf("%d requests, want 2: 0..9 fits ten registers and 10 does not", len(blocks))
	}
	if blocks[0].quantity != 10 {
		t.Errorf("first block is %d registers, want exactly the limit of 10", blocks[0].quantity)
	}
	for _, b := range blocks {
		if b.quantity > m.MaxRegistersPerRead {
			t.Errorf("a block of %d registers exceeds the configured limit of %d",
				b.quantity, m.MaxRegistersPerRead)
		}
	}
	// A multi-register type at the boundary must not be split across two
	// requests either: half a value is not a value.
	m.Tags = []contracts.ModbusTag{
		tag("wide", contracts.ModbusTagAreaHoldingRegister, 9, contracts.ModbusTagTypeFloat64, contracts.ModbusTagWordOrderBig),
	}
	blocks, err = plan(m)
	if err != nil {
		t.Fatal(err)
	}
	if len(blocks) != 1 || blocks[0].quantity != 4 || blocks[0].start != 9 {
		t.Errorf("a four-register tag became %d blocks starting at %d of %d registers",
			len(blocks), blocks[0].start, blocks[0].quantity)
	}
}

// The four address spaces are separate: a request carries one function code,
// so it reads one space. Merging across them would read the register space at
// a coil's address and publish whatever lives there.
func TestAreasAreNeverMerged(t *testing.T) {
	m := &contracts.ModbusTcpSettings{
		Host: "x", Port: 502, UnitId: 1, PollIntervalMs: 1000,
		TimeoutMs: 1000, MaxRegistersPerRead: MaxRegistersPerRead,
		Tags: []contracts.ModbusTag{
			tag("coil0", contracts.ModbusTagAreaCoil, 0, contracts.ModbusTagTypeBool, contracts.ModbusTagWordOrderBig),
			tag("hold0", contracts.ModbusTagAreaHoldingRegister, 0, contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
			tag("in0", contracts.ModbusTagAreaInputRegister, 0, contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
			tag("di0", contracts.ModbusTagAreaDiscreteInput, 0, contracts.ModbusTagTypeBool, contracts.ModbusTagWordOrderBig),
		},
	}
	blocks, err := plan(m)
	if err != nil {
		t.Fatal(err)
	}
	if len(blocks) != 4 {
		t.Fatalf("%d requests for four tags in four different spaces, want 4", len(blocks))
	}
	seen := map[byte]bool{}
	for _, b := range blocks {
		if len(b.tags) != 1 {
			t.Errorf("a block holds %d tags from different address spaces", len(b.tags))
		}
		if seen[b.fc] {
			t.Errorf("function %#02x used by two blocks", b.fc)
		}
		seen[b.fc] = true
	}
	for _, fc := range []byte{0x01, 0x02, 0x03, 0x04} {
		if !seen[fc] {
			t.Errorf("no request uses function %#02x", fc)
		}
	}
}

// Bit areas are addressed one bit at a time, and the protocol's limit for them
// is 2000 bits rather than 125 registers. Measuring a coil block in registers
// would refuse 1875 perfectly legal coils.
func TestBitBlocksAreMeasuredInBitsNotRegisters(t *testing.T) {
	tags := make([]contracts.ModbusTag, 0, 200)
	for i := 0; i < 200; i++ {
		tags = append(tags, tag("c"+portString(i), contracts.ModbusTagAreaCoil, i,
			contracts.ModbusTagTypeBool, contracts.ModbusTagWordOrderBig))
	}
	m := &contracts.ModbusTcpSettings{
		Host: "x", Port: 502, UnitId: 1, PollIntervalMs: 1000,
		TimeoutMs: 1000, MaxRegistersPerRead: 125, Tags: tags,
	}
	blocks, err := plan(m)
	if err != nil {
		t.Fatal(err)
	}
	if len(blocks) != 1 {
		t.Fatalf("%d requests for 200 contiguous coils, want 1: the bit limit is %d",
			len(blocks), maxBitsPerRead)
	}
	if blocks[0].quantity != 200 {
		t.Errorf("the coil block asks for %d bits, want 200", blocks[0].quantity)
	}
}

// A coil read far from the block start must take the right bit, and a bit
// offset measured in bytes rather than bits reads the wrong coil.
func TestCoilsAcrossSeveralBytesTakeTheRightBit(t *testing.T) {
	d := newFakeDevice(t)
	d.setBit(0, true)
	d.setBit(9, true)
	d.setBit(17, false)

	c := run(t, sourceFor(settings(d,
		tag("first", contracts.ModbusTagAreaCoil, 0, contracts.ModbusTagTypeBool, contracts.ModbusTagWordOrderBig),
		tag("ninth", contracts.ModbusTagAreaCoil, 9, contracts.ModbusTagTypeBool, contracts.ModbusTagWordOrderBig),
		tag("seventeenth", contracts.ModbusTagAreaCoil, 17, contracts.ModbusTagTypeBool, contracts.ModbusTagWordOrderBig),
	)))

	waitFor(t, 5*time.Second, "all three coils", func() bool {
		for _, n := range []string{"first", "ninth", "seventeenth"} {
			if _, ok := c.latest(n); !ok {
				return false
			}
		}
		return true
	})
	for name, want := range map[string]bool{"first": true, "ninth": true, "seventeenth": false} {
		s, _ := c.latest(name)
		if s.Value != want {
			t.Errorf("%s = %v, want %v", name, s.Value, want)
		}
	}
}

// Every tag in one response shares one timestamp, because they were read in
// one request and so at one moment. Stamping each as it is decoded spreads one
// response over a few microseconds of invented event time, which the modelling
// engine's windows then take literally.
func TestTagsReadTogetherShareOneTimestamp(t *testing.T) {
	d := newFakeDevice(t)
	d.setRegisters(0, 1, 2)

	c := run(t, sourceFor(settings(d,
		tag("a", contracts.ModbusTagAreaHoldingRegister, 0, contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
		tag("b", contracts.ModbusTagAreaHoldingRegister, 1, contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
	)))

	waitFor(t, 5*time.Second, "both tags", func() bool { return c.count() >= 2 })
	all := c.snapshot()
	first, second := all[0], all[1]
	if !first.SourceTime.Equal(second.SourceTime) {
		t.Errorf("tags read in one request were stamped %s and %s",
			first.SourceTime, second.SourceTime)
	}
	if first.SourceTime.IsZero() {
		t.Error("the source time is zero")
	}
	if first.GatewayTime.IsZero() {
		t.Error("the gateway time is zero")
	}
}

// A type the planner has no width for cannot be read at all, and guessing one
// register would read the low half of a value and publish it as the whole
// number.
func TestPlanRefusesATypeWithNoKnownWidth(t *testing.T) {
	m := &contracts.ModbusTcpSettings{
		Host: "x", Port: 502, UnitId: 1, PollIntervalMs: 1000,
		TimeoutMs: 1000, MaxRegistersPerRead: 125,
		Tags: []contracts.ModbusTag{
			tag("t", contracts.ModbusTagAreaHoldingRegister, 0,
				contracts.ModbusTagType("int128"), contracts.ModbusTagWordOrderBig),
		},
	}
	if _, err := plan(m); err == nil {
		t.Error("a type with no register width must be refused by the planner")
	}
}

// split narrows a block to its first tag and hands back the rest. A block
// already holding one tag returns nothing, which is how the poll loop tells
// "this range is refused" from "this one address is refused".
func TestSplitNarrowsTheBlockAndReturnsTheRest(t *testing.T) {
	m := &contracts.ModbusTcpSettings{
		Host: "x", Port: 502, UnitId: 1, PollIntervalMs: 1000,
		TimeoutMs: 1000, MaxRegistersPerRead: 125,
		Tags: []contracts.ModbusTag{
			tag("a", contracts.ModbusTagAreaHoldingRegister, 0, contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
			tag("b", contracts.ModbusTagAreaHoldingRegister, 5, contracts.ModbusTagTypeInt32, contracts.ModbusTagWordOrderBig),
			tag("c", contracts.ModbusTagAreaHoldingRegister, 9, contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig),
		},
	}
	blocks, err := plan(m)
	if err != nil {
		t.Fatal(err)
	}
	if len(blocks) != 1 {
		t.Fatalf("%d blocks, want 1", len(blocks))
	}
	b := blocks[0]

	extra := b.split()
	if len(extra) != 2 {
		t.Fatalf("split returned %d blocks, want 2", len(extra))
	}
	if len(b.tags) != 1 || b.tags[0].tag.Name != "a" || b.start != 0 || b.quantity != 1 {
		t.Errorf("after the split the block covers %d..%d for %d tags, want just tag a at 0",
			b.start, b.start+b.quantity-1, len(b.tags))
	}
	// Each replacement reads exactly its own tag, at its own address, with
	// its own width, and from offset zero of its own response.
	for _, nb := range extra {
		if len(nb.tags) != 1 {
			t.Fatalf("a replacement block holds %d tags", len(nb.tags))
		}
		pt := nb.tags[0]
		if nb.start != pt.tag.Address {
			t.Errorf("tag %s is read from %d, want %d", pt.tag.Name, nb.start, pt.tag.Address)
		}
		if nb.quantity != contracts.WordsFor(pt.tag.Type) {
			t.Errorf("tag %s asks for %d registers, want %d",
				pt.tag.Name, nb.quantity, contracts.WordsFor(pt.tag.Type))
		}
		if pt.offset != 0 {
			t.Errorf("tag %s sits at offset %d of its own block", pt.tag.Name, pt.offset)
		}
		if nb.fc != b.fc || nb.area != b.area {
			t.Errorf("tag %s moved to area %s/function %#02x", pt.tag.Name, nb.area, nb.fc)
		}
	}

	if again := b.split(); again != nil {
		t.Errorf("a one-tag block must not split again, got %d blocks", len(again))
	}

	// A coil block asks for one bit, which is bool's width: a bit area carries
	// only bool, and contracts.ValidateSource is what makes that true.
	coil := single(contracts.ModbusTagAreaCoil, fcReadCoils,
		tag("c", contracts.ModbusTagAreaCoil, 12, contracts.ModbusTagTypeBool, contracts.ModbusTagWordOrderBig),
		contracts.WordsFor(contracts.ModbusTagTypeBool))
	if coil.quantity != 1 || coil.start != 12 {
		t.Errorf("a single coil block asks for %d bits at %d, want 1 at 12",
			coil.quantity, coil.start)
	}
}

// emit must not block forever once the gateway is shutting down, or a full
// buffer at shutdown would hold the driver open past its context.
func TestEmitGivesUpWhenTheContextIsDone(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	cancel()

	full := make(chan driver.Sample) // unbuffered and nobody reading
	done := make(chan struct{})
	go func() {
		emit(ctx, full, driver.Sample{Address: "x"})
		close(done)
	}()
	select {
	case <-done:
	case <-time.After(2 * time.Second):
		t.Error("emit did not return on a cancelled context")
	}
}
