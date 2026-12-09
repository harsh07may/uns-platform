package raw

import (
	"encoding/json"
	"math"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/driver"
)

var (
	sourceTime  = time.Date(2026, 11, 26, 10, 0, 0, 0, time.UTC)
	gatewayTime = time.Date(2026, 11, 26, 10, 0, 0, int(time.Millisecond), time.UTC)
)

func sample(dataType string, value any) driver.Sample {
	return driver.Sample{
		SourceID:    "plc1",
		Address:     "ns=2;s=Machine.Running",
		DataType:    dataType,
		Value:       value,
		Quality:     driver.Good,
		SourceTime:  sourceTime,
		GatewayTime: gatewayTime,
	}
}

func envelope(t *testing.T, s driver.Sample, seq uint64) []byte {
	t.Helper()
	b, err := Envelope(s, seq)
	if err != nil {
		t.Fatalf("Envelope: %v", err)
	}
	return b
}

// --- topic encoding --------------------------------------------------------

// S7 string node IDs carry characters that are either reserved in MQTT topics
// or would add topic levels. The topic has to stay valid, uniquely addressable
// and reversible, or the historian cannot name the tag a row came from.
func TestTopicEncodesReservedCharacters(t *testing.T) {
	path := filepath.Join("..", "..", "..", "testdata", "scenarios", "odd-node-ids.json")
	b, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("read %s: %v", path, err)
	}
	var scenario struct {
		Tags []struct {
			NodeID string `json:"node_id"`
		} `json:"tags"`
	}
	if err := json.Unmarshal(b, &scenario); err != nil {
		t.Fatalf("parse %s: %v", path, err)
	}
	if len(scenario.Tags) == 0 {
		t.Fatalf("%s declares no tags", path)
	}

	for _, tag := range scenario.Tags {
		t.Run(tag.NodeID, func(t *testing.T) {
			topic := Topic("gw1", "plc1", tag.NodeID)

			if strings.Contains(topic, "+") {
				t.Errorf("topic %q contains a single-level wildcard", topic)
			}
			if strings.Contains(topic, "#") {
				t.Errorf("topic %q contains a multi-level wildcard", topic)
			}
			if levels := strings.Split(topic, "/"); len(levels) != 4 {
				t.Errorf("topic %q has %d levels, want exactly 4", topic, len(levels))
			}
			if !strings.HasPrefix(topic, "raw/gw1/plc1/") {
				t.Errorf("topic %q does not start with raw/gw1/plc1/", topic)
			}

			encoded := strings.TrimPrefix(topic, "raw/gw1/plc1/")
			got, err := DecodeNodeID(encoded)
			if err != nil {
				t.Fatalf("DecodeNodeID(%q): %v", encoded, err)
			}
			if got != tag.NodeID {
				t.Errorf("round trip gave %q, want %q", got, tag.NodeID)
			}
		})
	}
}

func TestEncodeNodeIDRoundTrips(t *testing.T) {
	for _, nodeID := range []string{
		"ns=2;s=Machine.Running",
		`ns=3;s="DB_Main"."Station/1"`,
		"ns=3;s=a+b",
		"ns=3;s=hash#tag",
		"ns=3;s=space tag",
		"ns=3;s=ünïcode",
		"ns=3;s=100%",
		"ns=3;s=percent%2Falready",
		"ns=4;i=1234",
		"ns=3;s=tab\there",
		"ns=3;s=",
	} {
		t.Run(nodeID, func(t *testing.T) {
			encoded := EncodeNodeID(nodeID)
			for _, bad := range []string{"/", "+", "#"} {
				if strings.Contains(encoded, bad) {
					t.Errorf("encoded %q still contains %q", encoded, bad)
				}
			}
			got, err := DecodeNodeID(encoded)
			if err != nil {
				t.Fatalf("DecodeNodeID(%q): %v", encoded, err)
			}
			if got != nodeID {
				t.Errorf("round trip gave %q, want %q", got, nodeID)
			}
		})
	}
}

// Encoding must be injective, or two tags would share a topic and their
// histories would merge.
func TestEncodeNodeIDIsInjective(t *testing.T) {
	inputs := []string{
		"ns=3;s=a/b",
		"ns=3;s=a%2Fb",
		"ns=3;s=a+b",
		"ns=3;s=a%2Bb",
		"ns=3;s=a#b",
		"ns=3;s=a%23b",
		"ns=3;s=a%b",
	}
	seen := make(map[string]string, len(inputs))
	for _, in := range inputs {
		enc := EncodeNodeID(in)
		if other, dup := seen[enc]; dup {
			t.Errorf("%q and %q both encode to %q", other, in, enc)
		}
		seen[enc] = in
	}
}

func TestDecodeNodeIDRejectsBadEscapes(t *testing.T) {
	for _, in := range []string{"%", "%2", "%zz", "abc%"} {
		if _, err := DecodeNodeID(in); err == nil {
			t.Errorf("DecodeNodeID(%q) should fail", in)
		}
	}
}

// --- envelope --------------------------------------------------------------

func TestEnvelopeQualityMapping(t *testing.T) {
	for _, tc := range []struct {
		name string
		q    driver.Quality
		want string
	}{
		{"good", driver.Good, "good"},
		{"bad", driver.Bad, "bad"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			s := sample("Boolean", true)
			s.Quality = tc.q

			var got struct {
				Quality string `json:"quality"`
			}
			if err := json.Unmarshal(envelope(t, s, 1), &got); err != nil {
				t.Fatalf("decode: %v", err)
			}
			if got.Quality != tc.want {
				t.Errorf("quality %v gave %q, want %q", tc.q, got.Quality, tc.want)
			}
		})
	}
}

// This package is protocol-neutral and must stay so. It used to import the
// OPC UA library for one thing -- reading a status code to decide whether a
// value was usable -- and that single import was most of what made the
// gateway's publishing path OPC UA's rather than the platform's.
func TestPackageNamesNoProtocol(t *testing.T) {
	src, err := os.ReadFile("raw.go")
	if err != nil {
		t.Fatalf("read raw.go: %v", err)
	}
	for _, line := range strings.Split(string(src), "\n") {
		code, _, _ := strings.Cut(line, "//")
		for _, banned := range []string{"gopcua", "ua.", "modbus", "mqtt"} {
			if strings.Contains(code, banned) {
				t.Errorf("raw.go names %q in code: %s", banned, strings.TrimSpace(line))
			}
		}
	}
}

// A server that reports no source timestamp still has to produce a usable
// event time, or the row's dedup key and its history ordering are both wrong.
func TestEnvelopeFallsBackToGatewayTime(t *testing.T) {
	s := sample("Boolean", true)
	s.SourceTime = time.Time{}

	env, err := contracts.DecodeRawEnvelope(envelope(t, s, 1))
	if err != nil {
		t.Fatalf("decode: %v", err)
	}
	if !env.Ts.Equal(gatewayTime) {
		t.Errorf("ts = %s, want the gateway time %s", env.Ts, gatewayTime)
	}
	if !env.GwTs.Equal(gatewayTime) {
		t.Errorf("gw_ts = %s, want %s", env.GwTs, gatewayTime)
	}
}

func TestEnvelopeUsesSourceTimeWhenPresent(t *testing.T) {
	env, err := contracts.DecodeRawEnvelope(envelope(t, sample("Boolean", true), 1))
	if err != nil {
		t.Fatalf("decode: %v", err)
	}
	if !env.Ts.Equal(sourceTime) {
		t.Errorf("ts = %s, want the source time %s", env.Ts, sourceTime)
	}
}

// Arrays, structures and byte strings have no place in the raw envelope's
// value union. They must be reported as a bad-quality null rather than
// dropped, so the gap is visible in history.
func TestEnvelopeUnsupportedTypeIsBad(t *testing.T) {
	for _, tc := range []struct {
		name  string
		value any
	}{
		{"int array", []int32{1, 2, 3}},
		{"string array", []string{"a", "b"}},
		{"byte string", []byte{0x01, 0x02}},
		{"struct", struct{ A int }{A: 1}},
		{"map", map[string]int{"a": 1}},
		// A typed nil pointer, which is what an empty protocol-specific
		// wrapper arrives as. It is not nil to a type switch, so it reaches
		// the default branch rather than the nil check.
		{"typed nil pointer", (*struct{ A int })(nil)},
		{"channel", make(chan int)},
	} {
		t.Run(tc.name, func(t *testing.T) {
			b := envelope(t, sample("Int32", tc.value), 1)

			var got struct {
				Value   any    `json:"value"`
				Quality string `json:"quality"`
			}
			if err := json.Unmarshal(b, &got); err != nil {
				t.Fatalf("decode: %v", err)
			}
			if got.Value != nil {
				t.Errorf("value = %v, want null", got.Value)
			}
			if got.Quality != "bad" {
				t.Errorf("quality = %q, want bad", got.Quality)
			}
			if err := contracts.ValidateBytes("raw-envelope", b); err != nil {
				t.Errorf("envelope does not match the schema: %v", err)
			}
		})
	}
}

// A non-finite float cannot be written as JSON at all, so it has to become a
// bad-quality null rather than failing the whole batch.
func TestEnvelopeNonFiniteFloatIsBad(t *testing.T) {
	for _, tc := range []struct {
		name  string
		value float64
	}{
		{"NaN", math.NaN()},
		{"+Inf", math.Inf(1)},
		{"-Inf", math.Inf(-1)},
	} {
		t.Run(tc.name, func(t *testing.T) {
			b := envelope(t, sample("Double", tc.value), 1)

			var got struct {
				Value   any    `json:"value"`
				Quality string `json:"quality"`
			}
			if err := json.Unmarshal(b, &got); err != nil {
				t.Fatalf("decode: %v", err)
			}
			if got.Value != nil {
				t.Errorf("value = %v, want null", got.Value)
			}
			if got.Quality != "bad" {
				t.Errorf("quality = %q, want bad", got.Quality)
			}
		})
	}
}

func TestEnvelopeDateTimeBecomesRFC3339(t *testing.T) {
	when := time.Date(2026, 11, 26, 9, 59, 59, 0, time.UTC)
	b := envelope(t, sample("DateTime", when), 1)

	var got struct {
		Value any `json:"value"`
	}
	if err := json.Unmarshal(b, &got); err != nil {
		t.Fatalf("decode: %v", err)
	}
	s, ok := got.Value.(string)
	if !ok {
		t.Fatalf("value is %T, want a string", got.Value)
	}
	parsed, err := time.Parse(time.RFC3339Nano, s)
	if err != nil {
		t.Fatalf("value %q is not RFC 3339: %v", s, err)
	}
	if !parsed.Equal(when) {
		t.Errorf("value = %s, want %s", parsed, when)
	}
}

// Every envelope the gateway publishes has to match the contract, or the
// historian rejects it as a decode error and the data is lost.
func TestEnvelopeValidatesAgainstSchema(t *testing.T) {
	for _, tc := range []struct {
		dataType string
		value    any
	}{
		{"Boolean", true},
		{"SByte", int8(-128)},
		{"Byte", uint8(255)},
		{"Int16", int16(-32768)},
		{"UInt16", uint16(65535)},
		{"Int32", int32(-2147483648)},
		{"UInt32", uint32(4294967295)},
		{"Int64", int64(9007199254740993)},
		{"UInt64", uint64(18446744073709551615)},
		{"Float", float32(0.1)},
		{"Double", 3.14159},
		{"String", "Running"},
		{"DateTime", sourceTime},
	} {
		t.Run(tc.dataType, func(t *testing.T) {
			b := envelope(t, sample(tc.dataType, tc.value), 7)
			if err := contracts.ValidateBytes("raw-envelope", b); err != nil {
				t.Errorf("envelope %s does not match the schema: %v\n%s", tc.dataType, err, b)
			}
		})
	}
}

func TestEnvelopeRejectsUnknownDataType(t *testing.T) {
	if _, err := Envelope(sample("Int128", 1), 1); err == nil {
		t.Error("an unknown data type must be reported, not published")
	}
}

func TestEnvelopeCarriesSeq(t *testing.T) {
	env, err := contracts.DecodeRawEnvelope(envelope(t, sample("Boolean", true), 42))
	if err != nil {
		t.Fatalf("decode: %v", err)
	}
	if env.Seq != 42 {
		t.Errorf("seq = %d, want 42", env.Seq)
	}
}

// --- exactness -------------------------------------------------------------

// 2^53+1 is the smallest positive integer a float64 cannot represent. A PLC
// lifetime counter reaches this range, and routing it through a float would
// change it silently: the published envelope would say 9007199254740992.
//
// This is the end of the chain the contract promises: the value is encoded
// here and read back through the supported decoder, exactly.
func TestEnvelopeKeepsInt64Exact(t *testing.T) {
	const exact = int64(9007199254740993)
	b := envelope(t, sample("Int64", exact), 1)

	// On the wire, as digits, not as a float.
	if !strings.Contains(string(b), "9007199254740993") {
		t.Errorf("envelope does not carry the exact digits: %s", b)
	}

	env, err := contracts.DecodeRawEnvelope(b)
	if err != nil {
		t.Fatalf("decode: %v", err)
	}
	got, ok := env.Value.(int64)
	if !ok {
		t.Fatalf("value decoded as %T, want int64", env.Value)
	}
	if got != exact {
		t.Errorf("value = %d, want %d", got, exact)
	}
}

// The unsigned range above MaxInt64, which a 64-bit device serial can occupy.
func TestEnvelopeKeepsUint64Exact(t *testing.T) {
	const exact = uint64(18446744073709551615)
	b := envelope(t, sample("UInt64", exact), 1)

	if !strings.Contains(string(b), "18446744073709551615") {
		t.Errorf("envelope does not carry the exact digits: %s", b)
	}

	env, err := contracts.DecodeRawEnvelope(b)
	if err != nil {
		t.Fatalf("decode: %v", err)
	}
	got, ok := env.Value.(uint64)
	if !ok {
		t.Fatalf("value decoded as %T, want uint64", env.Value)
	}
	if got != exact {
		t.Errorf("value = %d, want %d", got, exact)
	}
}

// Every integral OPC UA type must survive at its extremes, since those are
// where a float conversion first shows.
func TestEnvelopeKeepsEveryIntegralTypeExact(t *testing.T) {
	for _, tc := range []struct {
		dataType string
		value    any
		digits   string
	}{
		{"SByte", int8(-128), "-128"},
		{"Byte", uint8(255), "255"},
		{"Int16", int16(-32768), "-32768"},
		{"UInt16", uint16(65535), "65535"},
		{"Int32", int32(-2147483648), "-2147483648"},
		{"UInt32", uint32(4294967295), "4294967295"},
		{"Int64", int64(math.MinInt64), "-9223372036854775808"},
		{"Int64", int64(math.MaxInt64), "9223372036854775807"},
		{"UInt64", uint64(math.MaxUint64), "18446744073709551615"},
	} {
		t.Run(tc.dataType+"/"+tc.digits, func(t *testing.T) {
			b := envelope(t, sample(tc.dataType, tc.value), 1)
			if !strings.Contains(string(b), tc.digits) {
				t.Errorf("envelope lost the exact value %s: %s", tc.digits, b)
			}
			if err := contracts.ValidateBytes("raw-envelope", b); err != nil {
				t.Errorf("envelope does not match the schema: %v", err)
			}
		})
	}
}

// A declared floating-point type must stay a float even when its value has no
// fractional part, so the historian stores it in the right column.
func TestEnvelopeDoubleStaysFloat(t *testing.T) {
	b := envelope(t, sample("Double", float64(3)), 1)

	env, err := contracts.DecodeRawEnvelope(b)
	if err != nil {
		t.Fatalf("decode: %v", err)
	}
	if _, ok := env.Value.(float64); !ok {
		t.Errorf("value decoded as %T, want float64", env.Value)
	}
}
