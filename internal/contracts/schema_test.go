package contracts

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/santhosh-tekuri/jsonschema/v6"
)

// schemaDir is the single source of truth for message contracts.
const schemaDir = "../../schemas"

// schemaNames lists every contract. A schema added here without fixtures fails the suite,
// which is deliberate: a contract with no examples is undocumented.
var schemaNames = []string{
	"raw-envelope",
	"uns-envelope",
	"health",
	"metrics",
	"gateway-config",
	"config-reported",
}

// newType returns a fresh pointer to the generated Go type for each schema, so the
// round-trip test can prove the generated types and the schemas agree.
var newType = map[string]func() any{
	"raw-envelope":    func() any { return new(RawEnvelope) },
	"uns-envelope":    func() any { return new(UnsEnvelope) },
	"health":          func() any { return new(Health) },
	"metrics":         func() any { return new(Metrics) },
	"gateway-config":  func() any { return new(GatewayConfig) },
	"config-reported": func() any { return new(ConfigReported) },
}

func compileSchema(t *testing.T, name string) *jsonschema.Schema {
	t.Helper()
	path := filepath.Join(schemaDir, name+".schema.json")
	c := jsonschema.NewCompiler()
	c.AssertFormat() // date-time is a constraint here, not an annotation
	sch, err := c.Compile(path)
	if err != nil {
		t.Fatalf("compile %s: %v", path, err)
	}
	return sch
}

// fixtures returns the .json files in schemas/examples/<kind>/<name>/.
func fixtures(t *testing.T, kind, name string) []string {
	t.Helper()
	dir := filepath.Join(schemaDir, "examples", kind, name)
	entries, err := os.ReadDir(dir)
	if err != nil {
		t.Fatalf("read %s: %v", dir, err)
	}
	var paths []string
	for _, e := range entries {
		if !e.IsDir() && strings.HasSuffix(e.Name(), ".json") {
			paths = append(paths, filepath.Join(dir, e.Name()))
		}
	}
	if len(paths) == 0 {
		t.Fatalf("no fixtures in %s", dir)
	}
	return paths
}

func loadInstance(t *testing.T, path string) any {
	t.Helper()
	f, err := os.Open(path)
	if err != nil {
		t.Fatalf("open %s: %v", path, err)
	}
	defer f.Close()
	inst, err := jsonschema.UnmarshalJSON(f)
	if err != nil {
		t.Fatalf("parse %s: %v", path, err)
	}
	return inst
}

func TestValidExamplesPass(t *testing.T) {
	for _, name := range schemaNames {
		t.Run(name, func(t *testing.T) {
			sch := compileSchema(t, name)
			for _, path := range fixtures(t, "valid", name) {
				if err := sch.Validate(loadInstance(t, path)); err != nil {
					t.Errorf("%s should validate but did not:\n%v", filepath.Base(path), err)
				}
			}
		})
	}
}

func TestInvalidExamplesFail(t *testing.T) {
	for _, name := range schemaNames {
		t.Run(name, func(t *testing.T) {
			sch := compileSchema(t, name)
			for _, path := range fixtures(t, "invalid", name) {
				if err := sch.Validate(loadInstance(t, path)); err == nil {
					t.Errorf("%s should have been rejected but validated", filepath.Base(path))
				}
			}
		})
	}
}

// TestRoundTrip proves the generated Go types carry every field the schemas define.
// A field the generator drops, renames or mistypes shows up here as a semantic difference,
// which is what keeps the two representations from drifting apart silently.
func TestRoundTrip(t *testing.T) {
	for _, name := range schemaNames {
		t.Run(name, func(t *testing.T) {
			mk, ok := newType[name]
			if !ok {
				t.Fatalf("no generated type registered for %s", name)
			}
			for _, path := range fixtures(t, "valid", name) {
				in, err := os.ReadFile(path)
				if err != nil {
					t.Fatalf("read %s: %v", path, err)
				}
				v := mk()
				if err := json.Unmarshal(in, v); err != nil {
					t.Errorf("%s: unmarshal into %T: %v", filepath.Base(path), v, err)
					continue
				}
				out, err := json.Marshal(v)
				if err != nil {
					t.Errorf("%s: marshal %T: %v", filepath.Base(path), v, err)
					continue
				}
				var want, got any
				if err := json.Unmarshal(in, &want); err != nil {
					t.Fatalf("%s: %v", path, err)
				}
				if err := json.Unmarshal(out, &got); err != nil {
					t.Fatalf("%s: re-parse: %v", path, err)
				}
				if !reflect.DeepEqual(want, got) {
					t.Errorf("%s: round-trip changed the document\n in: %s\nout: %s",
						filepath.Base(path), in, out)
				}
			}
		})
	}
}

// TestTimestampFormattingIsNormalised documents a deliberate limit of TestRoundTrip.
//
// `format: date-time` generates a time.Time, whose MarshalJSON emits RFC 3339 with trailing
// zeros trimmed from the fraction. So "10:15:02.120Z" comes back as "10:15:02.12Z" — the same
// instant, a different string. The valid fixtures are therefore written in the canonical form
// Go emits, which keeps TestRoundTrip measuring field fidelity rather than date formatting.
//
// This test pins the behaviour so nobody later mistakes it for a bug, and asserts the part
// that does matter: a non-canonical but valid RFC 3339 timestamp parses to the right instant
// and is not silently truncated.
func TestTimestampFormattingIsNormalised(t *testing.T) {
	const in = `{"revision":1,"status":"applied","ts":"2026-11-30T10:15:02.120Z"}`

	var got ConfigReported
	if err := json.Unmarshal([]byte(in), &got); err != nil {
		t.Fatalf("unmarshal: %v", err)
	}

	want := time.Date(2026, 11, 30, 10, 15, 2, 120_000_000, time.UTC)
	if !got.Ts.Equal(want) {
		t.Errorf("instant: got %v, want %v", got.Ts, want)
	}

	out, err := json.Marshal(got)
	if err != nil {
		t.Fatalf("marshal: %v", err)
	}
	if !strings.Contains(string(out), `"ts":"2026-11-30T10:15:02.12Z"`) {
		t.Errorf("expected the fraction trimmed to .12, got %s", out)
	}

	// The instant survives a full round-trip even though the text does not.
	var back ConfigReported
	if err := json.Unmarshal(out, &back); err != nil {
		t.Fatalf("re-unmarshal: %v", err)
	}
	if !back.Ts.Equal(want) {
		t.Errorf("instant after round-trip: got %v, want %v", back.Ts, want)
	}
}

// TestOptionalIntsArePointers guards the reason queue_size and sampling_interval_ms carry no
// JSON Schema `default`. With a `default` the generator emits a non-pointer int, which makes
// "absent" and 0 the same value in Go — and for queue_size that is a correctness bug, because
// absent must mean 100 while 0 is invalid. The config layer applies the defaults explicitly;
// this test fails if a `default` is ever reintroduced and the distinction is lost.
func TestOptionalIntsArePointers(t *testing.T) {
	var s Source
	if err := json.Unmarshal([]byte(`{
		"source_id":"plc1","endpoint":"opc.tcp://h:4840",
		"security_policy":"Basic256Sha256","security_mode":"SignAndEncrypt",
		"tags":["ns=3;s=X"]}`), &s); err != nil {
		t.Fatalf("unmarshal: %v", err)
	}
	if s.QueueSize != nil {
		t.Errorf("absent queue_size should be nil, got %v", *s.QueueSize)
	}
	if s.SamplingIntervalMs != nil {
		t.Errorf("absent sampling_interval_ms should be nil, got %v", *s.SamplingIntervalMs)
	}

	zero := 0
	s.SamplingIntervalMs = &zero
	out, err := json.Marshal(s)
	if err != nil {
		t.Fatalf("marshal: %v", err)
	}
	// An explicit 0 must survive: it means "fastest the server allows", not "unset".
	if !strings.Contains(string(out), `"sampling_interval_ms":0`) {
		t.Errorf("explicit zero sampling_interval_ms was dropped: %s", out)
	}
}

// TestLargeIntegersLosePrecision is a characterisation test: it asserts behaviour that is
// currently WRONG, so the limitation is executable instead of a comment in a schema file.
//
// `value` is a union type in both envelopes, which go-jsonschema represents as interface{}.
// encoding/json decodes a JSON number into interface{} as float64, so any integer magnitude
// above 2^53 is silently rounded. The raw envelope's `type` enum includes Int64 and UInt64,
// so this is reachable with real tag values — a 64-bit device serial, a hash, or a UInt64
// status word, which is the realistic case and the worst one.
//
// Fixing it needs json.Number in the decode path (Tasks 6 and 9) and a storage decision in
// Task 2, because `samples.num` is DOUBLE PRECISION. Until then this test keeps the problem
// visible and will fail the moment someone fixes the decode path without revisiting it —
// which is the signal we want. When the fix lands, invert these assertions.
func TestLargeIntegersLosePrecision(t *testing.T) {
	cases := []struct {
		name     string
		jsonNum  string
		wantText string // what a round-trip actually produces today
	}{
		{"2^53 is the last exact integer", "9007199254740992", "9007199254740992"},
		{"2^53+1 rounds down by one", "9007199254740993", "9007199254740992"},
		{"UInt64 max is off by 385", "18446744073709551615", "18446744073709552000"},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			in := []byte(`{"value":` + tc.jsonNum +
				`,"type":"Int64","quality":"good","ts":"2026-11-30T10:15:02Z",` +
				`"gw_ts":"2026-11-30T10:15:02Z","seq":1}`)

			var env RawEnvelope
			if err := json.Unmarshal(in, &env); err != nil {
				t.Fatalf("unmarshal: %v", err)
			}
			if _, ok := env.Value.(float64); !ok {
				t.Fatalf("expected Value to decode as float64, got %T — "+
					"if this now holds an exact integer type, the decode fix has landed "+
					"and this test should be inverted", env.Value)
			}

			out, err := json.Marshal(env)
			if err != nil {
				t.Fatalf("marshal: %v", err)
			}
			if !strings.Contains(string(out), `"value":`+tc.wantText) {
				t.Errorf("round-trip produced something other than the known-wrong value\n"+
					" in: %s\nout: %s\nexpected to contain \"value\":%s",
					tc.jsonNum, out, tc.wantText)
			}

			// The schema itself accepts the value: this is a Go representation problem,
			// not a contract problem, which is why no fixture can express it.
			if err := compileSchema(t, "raw-envelope").Validate(loadInstanceBytes(t, in)); err != nil {
				t.Errorf("schema should accept a large integer, but rejected it: %v", err)
			}
		})
	}
}

func loadInstanceBytes(t *testing.T, b []byte) any {
	t.Helper()
	inst, err := jsonschema.UnmarshalJSON(strings.NewReader(string(b)))
	if err != nil {
		t.Fatalf("parse: %v", err)
	}
	return inst
}
