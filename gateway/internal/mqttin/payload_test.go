package mqttin_test

import (
	"math"
	"strings"
	"testing"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/mqttin"
)

func settings(payload contracts.MqttSettingsPayload, typ *contracts.MqttSettingsType, pointer string) *contracts.MqttSettings {
	m := &contracts.MqttSettings{
		Broker:      "mqtts://foreign.example:8883",
		TopicFilter: "site/+/temperature",
		Payload:     payload,
		Type:        typ,
	}
	if pointer != "" {
		m.Pointer = &pointer
	}
	return m
}

func typ(t contracts.MqttSettingsType) *contracts.MqttSettingsType { return &t }

func TestEachDeclaredTypeReadsItsOwnJSON(t *testing.T) {
	for _, tc := range []struct {
		name string
		typ  contracts.MqttSettingsType
		body string
		want any
	}{
		{"a double", contracts.MqttSettingsTypeDouble, `21.5`, 21.5},
		{"an integer declared double", contracts.MqttSettingsTypeDouble, `21`, float64(21)},
		{"an int64", contracts.MqttSettingsTypeInt64, `42`, int64(42)},
		{"a negative int64", contracts.MqttSettingsTypeInt64, `-42`, int64(-42)},
		{"a boolean", contracts.MqttSettingsTypeBoolean, `true`, true},
		{"a string", contracts.MqttSettingsTypeString, `"running"`, "running"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			v, name, err := mqttin.Decode([]byte(tc.body), settings(contracts.MqttSettingsPayloadJsonValue, typ(tc.typ), ""))
			if err != nil {
				t.Fatalf("decode: %v", err)
			}
			if v != tc.want {
				t.Fatalf("got %v (%T), want %v (%T)", v, v, tc.want, tc.want)
			}
			if name != string(tc.typ) {
				t.Fatalf("type name %q, want %q", name, tc.typ)
			}
		})
	}
}

// The reason the decoder uses json.Number. Routed through a float64 this
// counter comes back one less, with no error anywhere -- which is exactly the
// failure the raw envelope's integer handling exists to prevent, arriving one
// layer earlier.
func TestACounterAbove2To53SurvivesExactly(t *testing.T) {
	const body = `9007199254740993`
	var want int64 = 9007199254740993
	if int64(float64(want)) == want {
		t.Fatal("the premise: this value has no exact double")
	}

	v, _, err := mqttin.Decode([]byte(body), settings(contracts.MqttSettingsPayloadJsonValue, typ(contracts.MqttSettingsTypeInt64), ""))
	if err != nil {
		t.Fatalf("decode: %v", err)
	}
	if v != want {
		t.Fatalf("decoded %v, want %d -- the value went through a float", v, want)
	}
}

func TestAMessageThatDisagreesWithItsDeclaredTypeIsRefused(t *testing.T) {
	for _, tc := range []struct {
		name string
		typ  contracts.MqttSettingsType
		body string
	}{
		{"a boolean declared double", contracts.MqttSettingsTypeDouble, `true`},
		{"a string declared double", contracts.MqttSettingsTypeDouble, `"21.5"`},
		{"a number declared boolean", contracts.MqttSettingsTypeBoolean, `1`},
		{"a string declared boolean", contracts.MqttSettingsTypeBoolean, `"true"`},
		{"a number declared string", contracts.MqttSettingsTypeString, `42`},
		{"a fraction declared int64", contracts.MqttSettingsTypeInt64, `1.5`},
		{"an exponent declared int64", contracts.MqttSettingsTypeInt64, `1e3`},
		{"a number too large for int64", contracts.MqttSettingsTypeInt64, `9223372036854775808`},
		{"a null", contracts.MqttSettingsTypeDouble, `null`},
		{"an object", contracts.MqttSettingsTypeDouble, `{"value":21.5}`},
		{"an array", contracts.MqttSettingsTypeDouble, `[21.5]`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			v, _, err := mqttin.Decode([]byte(tc.body), settings(contracts.MqttSettingsPayloadJsonValue, typ(tc.typ), ""))
			if err == nil {
				t.Fatalf("decoded %v; a value whose JSON type disagrees with the "+
					"declared type must not be published as that type", v)
			}
		})
	}
}

func TestABodyThatIsNotOneJSONDocumentIsRefused(t *testing.T) {
	for _, body := range []string{``, `{`, `21.5 21.6`, `not json`} {
		if _, _, err := mqttin.Decode([]byte(body), settings(contracts.MqttSettingsPayloadJsonValue, typ(contracts.MqttSettingsTypeDouble), "")); err == nil {
			t.Errorf("%q decoded without error", body)
		}
	}
}

func TestAPointerTakesTheFieldItNames(t *testing.T) {
	body := `{"meta":{"id":"t1"},"readings":[{"value":21.5},{"value":22.5}],` +
		`"a/b":1,"c~d":2,"e~1f":3}`
	for _, tc := range []struct {
		pointer string
		typ     contracts.MqttSettingsType
		want    any
	}{
		{"/readings/0/value", contracts.MqttSettingsTypeDouble, 21.5},
		{"/readings/1/value", contracts.MqttSettingsTypeDouble, 22.5},
		{"/meta/id", contracts.MqttSettingsTypeString, "t1"},
		// RFC 6901 escapes: ~1 is a slash, ~0 is a tilde.
		{"/a~1b", contracts.MqttSettingsTypeInt64, int64(1)},
		{"/c~0d", contracts.MqttSettingsTypeInt64, int64(2)},
		// ~0 must be unescaped after ~1, not before: the other order turns
		// this key's literal "~1" into a slash and the field is never found.
		{"/e~01f", contracts.MqttSettingsTypeInt64, int64(3)},
	} {
		t.Run(tc.pointer, func(t *testing.T) {
			v, _, err := mqttin.Decode([]byte(body), settings(contracts.MqttSettingsPayloadJsonPointer, typ(tc.typ), tc.pointer))
			if err != nil {
				t.Fatalf("decode: %v", err)
			}
			if v != tc.want {
				t.Fatalf("got %v, want %v", v, tc.want)
			}
		})
	}
}

func TestAPointerThatDoesNotResolveIsRefused(t *testing.T) {
	body := `{"readings":[{"value":21.5}],"name":"t1"}`
	for _, tc := range []struct {
		pointer string
		// What the error has to name, so the person reading the log is told
		// their pointer missed rather than told the broker sent a null.
		says string
	}{
		{"/missing", "/missing"},
		// One past the end, not far past it: an off-by-one in the bounds
		// check is an index into an array of that exact length, which panics
		// in a driver goroutine and takes the gateway with it.
		{"/readings/1/value", "/readings/1"},
		{"/readings/9/value", "/readings/9"},
		{"/readings/x/value", "/readings/x"},
		{"/name/deeper", "/name/deeper"},
		{"/readings/0/value/deeper", "/readings/0/value/deeper"},
	} {
		t.Run(tc.pointer, func(t *testing.T) {
			_, _, err := mqttin.Decode([]byte(body), settings(contracts.MqttSettingsPayloadJsonPointer, typ(contracts.MqttSettingsTypeDouble), tc.pointer))
			if err == nil {
				t.Fatal("resolved a pointer that is not in the message")
			}
			if !strings.Contains(err.Error(), tc.says) {
				t.Fatalf("error %q does not say where the pointer stopped (%s)", err, tc.says)
			}
		})
	}
}

func TestRawStringTakesTheBodyAsItIs(t *testing.T) {
	v, name, err := mqttin.Decode([]byte(`{"not":"json to us"}`), settings(contracts.MqttSettingsPayloadRawString, nil, ""))
	if err != nil {
		t.Fatalf("decode: %v", err)
	}
	if v != `{"not":"json to us"}` {
		t.Fatalf("got %q", v)
	}
	if name != "String" {
		t.Fatalf("type name %q, want String", name)
	}
}

func TestABodyThatIsNotUTF8IsNotAString(t *testing.T) {
	if _, _, err := mqttin.Decode([]byte{0xff, 0xfe, 0x00}, settings(contracts.MqttSettingsPayloadRawString, nil, "")); err == nil {
		t.Fatal("published arbitrary bytes as a string")
	}
}

// Without a declared type there is nothing to check a message against.
// contracts.ValidateSource refuses such a source; this is the decoder refusing
// to guess if one reaches it anyway.
func TestAJSONPayloadWithoutADeclaredTypeIsRefused(t *testing.T) {
	if _, _, err := mqttin.Decode([]byte(`21.5`), settings(contracts.MqttSettingsPayloadJsonValue, nil, "")); err == nil {
		t.Fatal("decoded a JSON payload with no declared type")
	}
}

func TestANonFiniteDoubleIsNotSmuggledThrough(t *testing.T) {
	// JSON has no NaN or Infinity, so these are refused as malformed rather
	// than reaching the envelope, which would publish them as null/bad.
	for _, body := range []string{`NaN`, `Infinity`, `-Infinity`} {
		if v, _, err := mqttin.Decode([]byte(body), settings(contracts.MqttSettingsPayloadJsonValue, typ(contracts.MqttSettingsTypeDouble), "")); err == nil {
			t.Errorf("%s decoded as %v", body, v)
		}
	}
	// A finite double at the edge of the range still gets through.
	v, _, err := mqttin.Decode([]byte(`1.7976931348623157e308`), settings(contracts.MqttSettingsPayloadJsonValue, typ(contracts.MqttSettingsTypeDouble), ""))
	if err != nil || v != math.MaxFloat64 {
		t.Fatalf("got %v, %v; want the largest finite double", v, err)
	}
}
