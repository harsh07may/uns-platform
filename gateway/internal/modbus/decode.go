package modbus

import (
	"encoding/binary"
	"fmt"
	"math"

	"uns/gateway/internal/contracts"
)

// Decode turns the registers at a tag's address into a value of its type.
//
// words are the 16-bit registers read for this tag, in the order the device
// sent them -- lowest address first. Modbus fixes the byte order inside a
// register (big-endian, like the rest of the frame) and says nothing at all
// about the order of registers in a multi-register value, so devices differ
// and there is nothing on the wire to tell them apart. A wrong word order
// returns a number, not an error: 1078530011 decoded the other way round is
// 1512306605, and both look like readings. That is the one failure this
// package cannot detect and the configuration must state.
//
// The returned value's Go type is what raw.Envelope needs: bool, int16,
// uint16, int32, uint32, int64, uint64, float32 or float64. Integers stay
// integers -- an int64 passed through a float64 on the way out changes above
// 2^53, silently, and the historian has exact columns for precisely this.
func Decode(t contracts.ModbusTagType, order contracts.ModbusTagWordOrder, words []uint16) (any, string, error) {
	want := contracts.WordsFor(t)
	if want == 0 {
		return nil, "", fmt.Errorf("modbus: no register width for type %q", t)
	}
	if len(words) != want {
		return nil, "", fmt.Errorf(
			"modbus: type %s needs %d registers and was given %d", t, want, len(words))
	}

	// Word order applies only to a value spanning more than one register.
	// Applying it to a single word would be a no-op anyway, but ordering a
	// one-element slice is the kind of code that invites a later "simplify"
	// to reverse the wrong thing.
	ordered := words
	if want > 1 && order == contracts.ModbusTagWordOrderLittle {
		ordered = make([]uint16, want)
		for i := range words {
			ordered[want-1-i] = words[i]
		}
	}

	switch t {
	case contracts.ModbusTagTypeInt16:
		return int16(ordered[0]), "Int16", nil
	case contracts.ModbusTagTypeUint16:
		return ordered[0], "UInt16", nil
	case contracts.ModbusTagTypeInt32:
		return int32(pack32(ordered)), "Int32", nil
	case contracts.ModbusTagTypeUint32:
		return pack32(ordered), "UInt32", nil
	case contracts.ModbusTagTypeFloat32:
		return math.Float32frombits(pack32(ordered)), "Float", nil
	case contracts.ModbusTagTypeInt64:
		return int64(pack64(ordered)), "Int64", nil
	case contracts.ModbusTagTypeUint64:
		return pack64(ordered), "UInt64", nil
	case contracts.ModbusTagTypeFloat64:
		return math.Float64frombits(pack64(ordered)), "Double", nil
	case contracts.ModbusTagTypeBool:
		// Reached only if a bool is configured in a register area, which
		// contracts.ValidateSource refuses. Decoding it as "any non-zero word
		// is true" would make that configuration work by accident and the
		// refusal pointless.
		return nil, "", fmt.Errorf(
			"modbus: bool is read from a coil or discrete input, not from registers")
	}
	return nil, "", fmt.Errorf("modbus: cannot decode type %q", t)
}

// pack32 and pack64 take registers most-significant first. Reordering for
// word_order has already happened, so these two are the only place the
// register-to-integer layout is written down.
func pack32(w []uint16) uint32 {
	return uint32(w[0])<<16 | uint32(w[1])
}

func pack64(w []uint16) uint64 {
	return uint64(w[0])<<48 | uint64(w[1])<<32 | uint64(w[2])<<16 | uint64(w[3])
}

// DecodeBit reads one bit out of a bit-area response.
//
// The bits come back packed eight to a byte, least-significant bit first, and
// the first bit is the one at the request's starting address. offset is how
// far the wanted bit is past that address.
func DecodeBit(data []byte, offset int) (bool, string, error) {
	if offset < 0 {
		return false, "", fmt.Errorf("modbus: bit offset %d", offset)
	}
	i := offset / 8
	if i >= len(data) {
		return false, "", fmt.Errorf(
			"modbus: bit %d is past the %d bytes the device returned", offset, len(data))
	}
	return data[i]&(1<<uint(offset%8)) != 0, "Boolean", nil
}

// Words splits register bytes into 16-bit registers. Each register is
// big-endian on the wire, always: that part of the byte order the
// specification does fix.
func Words(data []byte) ([]uint16, error) {
	if len(data)%2 != 0 {
		return nil, fmt.Errorf("modbus: %d register bytes is not a whole number of registers", len(data))
	}
	out := make([]uint16, len(data)/2)
	for i := range out {
		out[i] = binary.BigEndian.Uint16(data[i*2 : i*2+2])
	}
	return out, nil
}
