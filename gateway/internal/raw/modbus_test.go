package raw_test

import (
	"encoding/json"
	"math"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/driver"
	"uns/gateway/internal/modbus"
	"uns/gateway/internal/raw"
)

// The seam between a new driver and the publishing path.
//
// internal/raw names no protocol, so a second driver either fits it or does
// not, and "does not" shows up as an envelope that fails its own schema -- or,
// worse, as a value quietly republished as a null with quality bad. Every
// Modbus type is taken from registers through the decoder and out as an
// envelope here, and each envelope is validated against
// raw-envelope.schema.json and read back.
func TestEveryModbusTypeSurvivesTheRawEnvelope(t *testing.T) {
	now := time.Now().UTC()

	for _, tc := range []struct {
		typ   contracts.ModbusTagType
		words []uint16
		want  any
	}{
		{contracts.ModbusTagTypeInt16, []uint16{0xFFFE}, int16(-2)},
		{contracts.ModbusTagTypeUint16, []uint16{0xFFFE}, uint16(65534)},
		{contracts.ModbusTagTypeInt32, []uint16{0xFFFF, 0xFFFE}, int32(-2)},
		{contracts.ModbusTagTypeUint32, []uint16{0x0001, 0x0000}, uint32(65536)},
		{contracts.ModbusTagTypeFloat32, []uint16{0x4049, 0x0FDB}, float32(3.1415927)},
		// 2^53 + 1: the value a float64 cannot hold, which is the whole
		// reason the envelope writes integers as integers.
		{contracts.ModbusTagTypeInt64, []uint16{0x0020, 0x0000, 0x0000, 0x0001}, int64(9007199254740993)},
		{contracts.ModbusTagTypeUint64, []uint16{0x0020, 0x0000, 0x0000, 0x0001}, uint64(9007199254740993)},
		{contracts.ModbusTagTypeFloat64, []uint16{0xC071, 0x1266, 0x6666, 0x6666}, -273.15},
	} {
		t.Run(string(tc.typ), func(t *testing.T) {
			v, typeName, err := modbus.Decode(tc.typ, contracts.ModbusTagWordOrderBig, tc.words)
			if err != nil {
				t.Fatalf("decode: %v", err)
			}
			if v != tc.want {
				t.Fatalf("decoded %v (%T), want %v (%T)", v, v, tc.want, tc.want)
			}

			b, err := raw.Envelope(driver.Sample{
				SourceID: "press1", Address: "tonnage", DataType: typeName,
				Value: v, Quality: driver.Good, SourceTime: now, GatewayTime: now,
			}, 1)
			if err != nil {
				t.Fatalf("envelope: %v", err)
			}
			if err := contracts.ValidateBytes("raw-envelope", b); err != nil {
				t.Fatalf("the envelope does not match its own schema: %v\n%s", err, b)
			}

			var env map[string]any
			if err := json.Unmarshal(b, &env); err != nil {
				t.Fatalf("decode envelope: %v", err)
			}
			if env["quality"] != "good" {
				t.Errorf("quality = %v; a value the envelope cannot carry is "+
					"published as a null with quality bad, which is what this "+
					"would be", env["quality"])
			}
			if env["value"] == nil {
				t.Fatal("the value was dropped")
			}
			if env["type"] != typeName {
				t.Errorf("type = %v, want %q", env["type"], typeName)
			}
		})
	}
}

// A 64-bit integer must come out of the envelope as the number that went in.
// This is the one case where "it round-trips" is not a formality: the value is
// chosen so that any float64 on the path changes it.
func TestALargeModbusIntegerIsPublishedExactly(t *testing.T) {
	var want uint64 = 9007199254740993
	words := []uint16{uint16(want >> 48), uint16(want >> 32), uint16(want >> 16), uint16(want)}

	v, typeName, err := modbus.Decode(contracts.ModbusTagTypeUint64,
		contracts.ModbusTagWordOrderBig, words)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Now().UTC()
	b, err := raw.Envelope(driver.Sample{
		SourceID: "press1", Address: "shots_total", DataType: typeName,
		Value: v, Quality: driver.Good, SourceTime: now, GatewayTime: now,
	}, 1)
	if err != nil {
		t.Fatal(err)
	}
	// Read back through the contract's own decoder, by the declared type,
	// which is what the historian does.
	env, err := contracts.DecodeRawEnvelope(b)
	if err != nil {
		t.Fatalf("decode: %v", err)
	}
	got, ok := env.Value.(uint64)
	if !ok {
		t.Fatalf("the value came back as %T, which cannot hold %d", env.Value, want)
	}
	if got != want {
		t.Errorf("published %d and read back %d; a float64 on the path loses the last bit",
			want, got)
	}
	// And the number is genuinely past what a float64 can represent, so this
	// test cannot pass by coincidence.
	if uint64(float64(want)) == want {
		t.Error("the chosen value survives a float64, so it proves nothing")
	}
}

// A tag the device refuses carries no value, and the envelope has to publish
// that as a null with quality bad rather than as a zero. A zero reading is
// indistinguishable from a real one.
func TestARefusedModbusTagIsANullNotAZero(t *testing.T) {
	now := time.Now().UTC()
	b, err := raw.Envelope(driver.Sample{
		SourceID: "press1", Address: "missing", DataType: "UInt16",
		Value: nil, Quality: driver.Bad, SourceTime: now, GatewayTime: now,
	}, 9)
	if err != nil {
		t.Fatalf("envelope: %v", err)
	}
	if err := contracts.ValidateBytes("raw-envelope", b); err != nil {
		t.Fatalf("the envelope does not match its own schema: %v\n%s", err, b)
	}
	var env map[string]any
	if err := json.Unmarshal(b, &env); err != nil {
		t.Fatal(err)
	}
	if env["quality"] != "bad" {
		t.Errorf("quality = %v, want bad", env["quality"])
	}
	if env["value"] != nil {
		t.Errorf("value = %v, want null; a zero is indistinguishable from a reading", env["value"])
	}
}

// A non-finite float is not a number the envelope can carry, and a device can
// produce one: 0x7FC00000 in two registers is a NaN, and plenty of devices use
// exactly that for "no reading".
func TestAModbusNaNIsPublishedAsBadRatherThanAsANumber(t *testing.T) {
	v, typeName, err := modbus.Decode(contracts.ModbusTagTypeFloat32,
		contracts.ModbusTagWordOrderBig, []uint16{0x7FC0, 0x0000})
	if err != nil {
		t.Fatal(err)
	}
	if !math.IsNaN(float64(v.(float32))) {
		t.Fatalf("decoded %v, want NaN; this test's premise is wrong", v)
	}

	now := time.Now().UTC()
	b, err := raw.Envelope(driver.Sample{
		SourceID: "press1", Address: "oil_temp_c", DataType: typeName,
		Value: v, Quality: driver.Good, SourceTime: now, GatewayTime: now,
	}, 1)
	if err != nil {
		t.Fatalf("envelope: %v", err)
	}
	if err := contracts.ValidateBytes("raw-envelope", b); err != nil {
		t.Fatalf("the envelope does not match its own schema: %v\n%s", err, b)
	}
	var env map[string]any
	if err := json.Unmarshal(b, &env); err != nil {
		t.Fatal(err)
	}
	if env["quality"] != "bad" || env["value"] != nil {
		t.Errorf("a NaN was published as value=%v quality=%v; JSON has no NaN, "+
			"so it has to arrive as a null with quality bad",
			env["value"], env["quality"])
	}
}
