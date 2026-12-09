package modbus

import (
	"math"
	"testing"

	"uns/gateway/internal/contracts"
)

// The one failure this package cannot detect. Modbus fixes the byte order
// inside a register and says nothing about the order of registers, so a
// multi-register value read the wrong way round comes back as a different
// number with no error anywhere -- which is why word_order is configuration
// and why it is pinned here against literal numbers rather than against the
// code's own arithmetic.
func TestWordOrderChangesTheNumberAndBothLookLikeReadings(t *testing.T) {
	// 0x4049_0FDB is pi as a 32-bit float, and 1078530011 as an int32.
	// Swapped, the same two registers are 0x0FDB_4049: 266027081 as an int32
	// and a very small float. Neither is an error; both are readings.
	words := []uint16{0x4049, 0x0FDB}

	for _, tc := range []struct {
		typ   contracts.ModbusTagType
		order contracts.ModbusTagWordOrder
		want  any
	}{
		{contracts.ModbusTagTypeInt32, contracts.ModbusTagWordOrderBig, int32(1078530011)},
		{contracts.ModbusTagTypeInt32, contracts.ModbusTagWordOrderLittle, int32(266027081)},
		{contracts.ModbusTagTypeUint32, contracts.ModbusTagWordOrderBig, uint32(1078530011)},
		{contracts.ModbusTagTypeUint32, contracts.ModbusTagWordOrderLittle, uint32(266027081)},
		{contracts.ModbusTagTypeFloat32, contracts.ModbusTagWordOrderBig, float32(3.1415927)},
	} {
		got, _, err := Decode(tc.typ, tc.order, words)
		if err != nil {
			t.Fatalf("%s/%s: %v", tc.typ, tc.order, err)
		}
		if got != tc.want {
			t.Errorf("%s/%s = %v (%T), want %v (%T)",
				tc.typ, tc.order, got, got, tc.want, tc.want)
		}
	}

	// And the swapped float is a number too, not a NaN that would give the
	// mistake away.
	got, _, err := Decode(contracts.ModbusTagTypeFloat32, contracts.ModbusTagWordOrderLittle, words)
	if err != nil {
		t.Fatal(err)
	}
	f := float64(got.(float32))
	if math.IsNaN(f) || math.IsInf(f, 0) {
		t.Errorf("the swapped float is %v; the point of this test is that it is a plausible number", f)
	}
}

// A single-register value has no word order to get wrong, and ordering it
// anyway would be a no-op today and a reversal after any later tidy-up.
func TestSingleRegisterTypesIgnoreWordOrder(t *testing.T) {
	for _, typ := range []contracts.ModbusTagType{
		contracts.ModbusTagTypeInt16, contracts.ModbusTagTypeUint16,
	} {
		big, _, err := Decode(typ, contracts.ModbusTagWordOrderBig, []uint16{0xFFFE})
		if err != nil {
			t.Fatal(err)
		}
		little, _, err := Decode(typ, contracts.ModbusTagWordOrderLittle, []uint16{0xFFFE})
		if err != nil {
			t.Fatal(err)
		}
		if big != little {
			t.Errorf("%s: big gave %v and little gave %v", typ, big, little)
		}
	}
}

// Signedness is the other quiet wrong number: a register of 0xFFFE is -2 as an
// int16 and 65534 as a uint16, and a device's register map is the only thing
// that says which.
func TestSignedAndUnsignedAreDifferentNumbers(t *testing.T) {
	i, _, err := Decode(contracts.ModbusTagTypeInt16, contracts.ModbusTagWordOrderBig, []uint16{0xFFFE})
	if err != nil {
		t.Fatal(err)
	}
	if i != int16(-2) {
		t.Errorf("int16 0xFFFE = %v, want -2", i)
	}
	u, _, err := Decode(contracts.ModbusTagTypeUint16, contracts.ModbusTagWordOrderBig, []uint16{0xFFFE})
	if err != nil {
		t.Fatal(err)
	}
	if u != uint16(65534) {
		t.Errorf("uint16 0xFFFE = %v, want 65534", u)
	}
}

// A 64-bit integer must arrive as an integer. Passed through a float64 on the
// way out it changes above 2^53 -- 9007199254740993 becomes 9007199254740992 --
// and the historian has exact columns precisely so that it does not have to.
func TestLargeIntegersStayExact(t *testing.T) {
	var want uint64 = 9007199254740993 // 2^53 + 1
	words := []uint16{
		uint16(want >> 48), uint16(want >> 32), uint16(want >> 16), uint16(want),
	}

	got, typeName, err := Decode(contracts.ModbusTagTypeUint64, contracts.ModbusTagWordOrderBig, words)
	if err != nil {
		t.Fatal(err)
	}
	if got != want {
		t.Fatalf("uint64 = %v, want %d", got, want)
	}
	if typeName != "UInt64" {
		t.Errorf("type name = %q, want UInt64", typeName)
	}
	if _, isFloat := got.(float64); isFloat {
		t.Error("the value came back as a float64, which cannot hold it")
	}
	// The same bits as an int64 are a negative number only if the top bit is
	// set; here they are the same value, which is the point -- the two types
	// differ by interpretation, not by arithmetic done here.
	asInt, _, err := Decode(contracts.ModbusTagTypeInt64, contracts.ModbusTagWordOrderBig, words)
	if err != nil {
		t.Fatal(err)
	}
	if asInt != int64(want) {
		t.Errorf("int64 = %v, want %d", asInt, want)
	}
}

// Every 64-bit register order is a different number, so a four-word reversal
// that only swapped the outer pair would still look right for symmetric
// values.
func TestFourRegisterReversalIsATrueReversal(t *testing.T) {
	words := []uint16{0x0001, 0x0002, 0x0003, 0x0004}

	big, _, err := Decode(contracts.ModbusTagTypeUint64, contracts.ModbusTagWordOrderBig, words)
	if err != nil {
		t.Fatal(err)
	}
	if big != uint64(0x0001000200030004) {
		t.Errorf("big = %#016x, want 0x0001000200030004", big)
	}

	little, _, err := Decode(contracts.ModbusTagTypeUint64, contracts.ModbusTagWordOrderLittle, words)
	if err != nil {
		t.Fatal(err)
	}
	if little != uint64(0x0004000300020001) {
		t.Errorf("little = %#016x, want 0x0004000300020001", little)
	}
}

func TestFloat64RoundTrips(t *testing.T) {
	const want = -273.15
	bits := math.Float64bits(want)
	words := []uint16{
		uint16(bits >> 48), uint16(bits >> 32), uint16(bits >> 16), uint16(bits),
	}
	got, typeName, err := Decode(contracts.ModbusTagTypeFloat64, contracts.ModbusTagWordOrderBig, words)
	if err != nil {
		t.Fatal(err)
	}
	if got != want {
		t.Errorf("float64 = %v, want %v", got, want)
	}
	if typeName != "Double" {
		t.Errorf("type name = %q, want Double", typeName)
	}
}

// A register count that does not match the type is a programming error in the
// planner, and decoding whatever did arrive would publish a plausible number
// for a value that was never fully read.
func TestDecodeRefusesTheWrongNumberOfRegisters(t *testing.T) {
	for _, n := range []int{0, 1, 3, 5} {
		if _, _, err := Decode(contracts.ModbusTagTypeInt32,
			contracts.ModbusTagWordOrderBig, make([]uint16, n)); err == nil {
			t.Errorf("an int32 decoded from %d registers must be refused", n)
		}
	}
}

// bool belongs to the two bit areas. contracts.ValidateSource refuses it in a
// register area, and decoding it there as "any non-zero word" would make that
// configuration work by accident and the refusal pointless.
func TestBoolIsNotDecodedFromRegisters(t *testing.T) {
	if _, _, err := Decode(contracts.ModbusTagTypeBool,
		contracts.ModbusTagWordOrderBig, []uint16{1}); err == nil {
		t.Error("a bool read from registers must be refused")
	}
}

// Bits come back packed eight to a byte, least-significant bit first, and the
// first bit is the one at the request's own starting address. Getting the bit
// order backwards reads a neighbour's state.
func TestBitsAreUnpackedLeastSignificantFirst(t *testing.T) {
	// 0b0000_0101 then 0b0000_0010: bits 0, 2 and 9 are set.
	data := []byte{0x05, 0x02}
	want := map[int]bool{0: true, 1: false, 2: true, 3: false, 8: false, 9: true}
	for offset, expect := range want {
		got, typeName, err := DecodeBit(data, offset)
		if err != nil {
			t.Fatalf("bit %d: %v", offset, err)
		}
		if got != expect {
			t.Errorf("bit %d = %v, want %v", offset, got, expect)
		}
		if typeName != "Boolean" {
			t.Errorf("bit %d type = %q, want Boolean", offset, typeName)
		}
	}
}

// A bit past the end of what the device returned is not false. Returning
// false would publish "not running" for a point that was never read.
func TestABitPastTheResponseIsAnError(t *testing.T) {
	if _, _, err := DecodeBit([]byte{0xFF}, 8); err == nil {
		t.Error("bit 8 of a one-byte response must be an error, not false")
	}
	if _, _, err := DecodeBit(nil, 0); err == nil {
		t.Error("a bit of an empty response must be an error, not false")
	}
}

// Registers are big-endian on the wire -- that part of the byte order the
// specification does fix -- and an odd number of bytes is not a whole number
// of registers.
func TestWordsReadsRegistersBigEndian(t *testing.T) {
	w, err := Words([]byte{0x12, 0x34, 0xAB, 0xCD})
	if err != nil {
		t.Fatal(err)
	}
	if len(w) != 2 || w[0] != 0x1234 || w[1] != 0xABCD {
		t.Errorf("Words = %#04x, want [0x1234 0xabcd]", w)
	}
	if _, err := Words([]byte{0x12, 0x34, 0xAB}); err == nil {
		t.Error("three bytes is not a whole number of registers")
	}
}
