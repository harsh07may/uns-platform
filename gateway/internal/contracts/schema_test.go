package contracts

import (
	"bytes"
	"encoding/json"
	"fmt"
	"math/big"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/santhosh-tekuri/jsonschema/v6"
)

const schemasDir = "../../../schemas"

// schemaNames lists every schema by its base name, derived from schemas/*.schema.json.
func schemaNames(t *testing.T) []string {
	t.Helper()
	paths, err := filepath.Glob(filepath.Join(schemasDir, "*.schema.json"))
	if err != nil {
		t.Fatalf("glob schemas: %v", err)
	}
	if len(paths) == 0 {
		t.Fatalf("no schemas found in %s", schemasDir)
	}
	names := make([]string, 0, len(paths))
	for _, p := range paths {
		names = append(names, strings.TrimSuffix(filepath.Base(p), ".schema.json"))
	}
	return names
}

func compile(t *testing.T, name string) *jsonschema.Schema {
	t.Helper()
	c := jsonschema.NewCompiler()
	// draft 2020-12 treats `format` as an annotation unless assertion is on.
	// These are wire contracts: a `ts` that is not a date-time is invalid.
	c.AssertFormat()
	// Resolve sibling $ref targets from the schemas directory.
	entries, err := filepath.Glob(filepath.Join(schemasDir, "*.schema.json"))
	if err != nil {
		t.Fatalf("glob: %v", err)
	}
	for _, p := range entries {
		f, err := os.Open(p)
		if err != nil {
			t.Fatalf("open %s: %v", p, err)
		}
		doc, err := jsonschema.UnmarshalJSON(f)
		f.Close()
		if err != nil {
			t.Fatalf("parse %s: %v", p, err)
		}
		if err := c.AddResource(filepath.Base(p), doc); err != nil {
			t.Fatalf("add resource %s: %v", p, err)
		}
	}
	s, err := c.Compile(name + ".schema.json")
	if err != nil {
		t.Fatalf("compile %s: %v", name, err)
	}
	return s
}

// fixtures returns the fixture files for a schema under valid/ or invalid/.
// It fails when the directory is missing or empty, so the suite can never pass
// vacuously by iterating zero files.
func fixtures(t *testing.T, kind, name string) []string {
	t.Helper()
	dir := filepath.Join(schemasDir, "examples", kind, name)
	paths, err := filepath.Glob(filepath.Join(dir, "*.json"))
	if err != nil {
		t.Fatalf("glob %s: %v", dir, err)
	}
	if len(paths) == 0 {
		t.Fatalf("no %s fixtures for %q in %s", kind, name, dir)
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
	for _, name := range schemaNames(t) {
		t.Run(name, func(t *testing.T) {
			s := compile(t, name)
			for _, p := range fixtures(t, "valid", name) {
				if err := s.Validate(loadInstance(t, p)); err != nil {
					t.Errorf("%s should validate against %s: %v", filepath.Base(p), name, err)
				}
			}
		})
	}
}

func TestInvalidExamplesFail(t *testing.T) {
	for _, name := range schemaNames(t) {
		t.Run(name, func(t *testing.T) {
			s := compile(t, name)
			for _, p := range fixtures(t, "invalid", name) {
				if err := s.Validate(loadInstance(t, p)); err == nil {
					t.Errorf("%s should NOT validate against %s, but it did", filepath.Base(p), name)
				}
			}
		})
	}
}

// notGenerated lists schemas with no generated Go type, and so nothing for the
// round trip to decode into. "model" is the only one, deliberately: it
// describes configuration the engine alone reads, with its own hand-written
// Rust types, and the gateway never sees a model. It is excluded from codegen
// by the Makefile's NOT_GENERATED, which is why it is also absent from
// internal/contracts/schemas/. Its examples are still swept by
// TestValidExamplesPass and TestInvalidExamplesFail below, and the schema is
// held against the types it describes by the engine's
// modelling/tests/model_schema.rs. Keep the three in step.
var notGenerated = map[string]bool{"model": true}

// A stale exclusion is worse than none: it would name a schema that no longer
// exists while a real one went uncovered, and skipping a round trip is silent.
// So each entry has to name a schema that is really there, and really has an
// agreement test standing in for the round trip.
func TestEachSchemaExcludedFromTheRoundTripExistsAndIsCoveredElsewhere(t *testing.T) {
	for name := range notGenerated {
		schema := filepath.Join(schemasDir, name+".schema.json")
		if _, err := os.Stat(schema); err != nil {
			t.Errorf("notGenerated names %q, but %s is not there (%v), so the "+
				"exclusion skips nothing and may be hiding a schema that has "+
				"no round trip", name, schema, err)
			continue
		}

		agreement := filepath.Join(schemasDir, "..", "engine", "crates", "modelling",
			"tests", name+"_schema.rs")
		text, err := os.ReadFile(agreement)
		if err != nil {
			t.Errorf("%s.schema.json is excluded from the round trip, so %s is "+
				"what covers it instead: %v", name, agreement, err)
			continue
		}
		if !strings.Contains(string(text), name+".schema.json") {
			t.Errorf("%s exists but never reads %s.schema.json, so nothing "+
				"holds that schema against the types it describes", agreement, name)
		}
	}
}

// decoders maps each schema to the supported way of decoding it into its
// generated type. Envelopes go through the exact-number decoders so that
// integral tag values above 2^53 survive the trip; see value.go.
func decoders() map[string]func([]byte) (any, error) {
	return map[string]func([]byte) (any, error){
		"raw-envelope":   func(b []byte) (any, error) { return DecodeRawEnvelope(b) },
		"uns-envelope":   func(b []byte) (any, error) { return DecodeUnsEnvelope(b) },
		"health":         func(b []byte) (any, error) { v := &Health{}; return v, json.Unmarshal(b, v) },
		"metrics":        func(b []byte) (any, error) { v := &Metrics{}; return v, json.Unmarshal(b, v) },
		"gateway-config": func(b []byte) (any, error) { v := &GatewayConfig{}; return v, json.Unmarshal(b, v) },
		"destination-test-request": func(b []byte) (any, error) {
			v := &DestinationTestRequest{}
			return v, json.Unmarshal(b, v)
		},
		"destination-test-response": func(b []byte) (any, error) {
			v := &DestinationTestResponse{}
			return v, json.Unmarshal(b, v)
		},
		"alarm-notice":    func(b []byte) (any, error) { v := &AlarmNotice{}; return v, json.Unmarshal(b, v) },
		"egress-config":   func(b []byte) (any, error) { v := &EgressConfig{}; return v, json.Unmarshal(b, v) },
		"config-reported": func(b []byte) (any, error) { v := &ConfigReported{}; return v, json.Unmarshal(b, v) },
		"discovery-request": func(b []byte) (any, error) {
			v := &DiscoveryRequest{}
			return v, json.Unmarshal(b, v)
		},
		"discovery-response": func(b []byte) (any, error) {
			v := &DiscoveryResponse{}
			return v, json.Unmarshal(b, v)
		},
	}
}

func TestValidExamplesRoundTrip(t *testing.T) {
	dec := decoders()
	for _, name := range schemaNames(t) {
		if notGenerated[name] {
			continue
		}
		d, ok := dec[name]
		if !ok {
			t.Fatalf("no decoder registered for schema %q", name)
		}
		t.Run(name, func(t *testing.T) {
			schema := loadInstance(t, filepath.Join(schemasDir, name+".schema.json"))
			for _, p := range fixtures(t, "valid", name) {
				in, err := os.ReadFile(p)
				if err != nil {
					t.Fatalf("read %s: %v", p, err)
				}
				v, err := d(in)
				if err != nil {
					t.Errorf("%s: decode into generated type: %v", filepath.Base(p), err)
					continue
				}
				out, err := json.Marshal(v)
				if err != nil {
					t.Errorf("%s: re-serialise: %v", filepath.Base(p), err)
					continue
				}
				if diff := jsonDiffSchema(schema, in, out); diff != "" {
					t.Errorf("%s: round trip changed the document: %s", filepath.Base(p), diff)
				}
			}
		})
	}
}

// TestInt64ValueKeepsPrecision pins the exactness of large integral tag values.
// 2^53+1 is the smallest positive integer a float64 cannot represent: decoded
// through float64 it becomes 9007199254740992, one less than the PLC reported.
func TestInt64ValueKeepsPrecision(t *testing.T) {
	const exact = int64(9007199254740993) // 2^53 + 1
	payload := []byte(`{"value":9007199254740993,"type":"Int64","quality":"good",` +
		`"ts":"2026-11-26T10:00:00Z","gw_ts":"2026-11-26T10:00:00.001Z","seq":1}`)

	env, err := DecodeRawEnvelope(payload)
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

	out, err := json.Marshal(env)
	if err != nil {
		t.Fatalf("marshal: %v", err)
	}
	if diff := jsonDiff(payload, out); diff != "" {
		t.Errorf("round trip changed the document: %s", diff)
	}
}

// TestUint64ValueKeepsPrecision covers the unsigned range above MaxInt64,
// which a 64-bit device serial can occupy.
func TestUint64ValueKeepsPrecision(t *testing.T) {
	const exact = uint64(18446744073709551615) // 2^64 - 1
	payload := []byte(`{"value":18446744073709551615,"type":"UInt64","quality":"good",` +
		`"ts":"2026-11-26T10:00:00Z","gw_ts":"2026-11-26T10:00:00.001Z","seq":1}`)

	env, err := DecodeRawEnvelope(payload)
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

// TestPlainUnmarshalLosesPrecision documents why DecodeRawEnvelope exists.
// encoding/json decodes a JSON number into interface{} as float64, so the
// generated RawEnvelope type cannot be decoded with json.Unmarshal without
// silently corrupting Int64 and UInt64 tag values.
func TestPlainUnmarshalLosesPrecision(t *testing.T) {
	payload := []byte(`{"value":9007199254740993,"type":"Int64","quality":"good",` +
		`"ts":"2026-11-26T10:00:00Z","gw_ts":"2026-11-26T10:00:00.001Z","seq":1}`)

	var env RawEnvelope
	if err := json.Unmarshal(payload, &env); err != nil {
		t.Fatalf("unmarshal: %v", err)
	}
	f, ok := env.Value.(float64)
	if !ok {
		t.Fatalf("plain json.Unmarshal gave %T, expected it to give float64", env.Value)
	}
	if int64(f) == int64(9007199254740993) {
		t.Fatal("float64 unexpectedly held 2^53+1; this test no longer documents the hazard")
	}
}

// TestDoubleValueStaysFloat checks that a declared floating-point type is not
// turned into an integer just because its value has no fractional part.
func TestDoubleValueStaysFloat(t *testing.T) {
	payload := []byte(`{"value":3,"type":"Double","quality":"good",` +
		`"ts":"2026-11-26T10:00:00Z","gw_ts":"2026-11-26T10:00:00.001Z","seq":1}`)

	env, err := DecodeRawEnvelope(payload)
	if err != nil {
		t.Fatalf("decode: %v", err)
	}
	if _, ok := env.Value.(float64); !ok {
		t.Errorf("value decoded as %T, want float64", env.Value)
	}
}

// --- JSON comparison -------------------------------------------------------

// jsonDiff reports why two JSON documents differ, or "" when they are equal.
// Numbers compare by exact decimal value, so 1.0 equals 1 but 2^53+1 does not
// equal 2^53.
func jsonDiff(a, b []byte) string {
	return jsonDiffSchema(nil, a, b)
}

// jsonDiffSchema compares two JSON documents the way a round trip through a
// generated type should be judged. Beyond exact number comparison it consults
// the schema for declared defaults: a field that is absent on one side and
// carries its declared default on the other holds the same information, and
// the two generated types disagree about which form to emit. Go's omitempty
// drops an explicit zero; typify writes the default out. Neither loses
// anything, so neither is a diff.
func jsonDiffSchema(schema any, a, b []byte) string {
	va, err := decodeExact(a)
	if err != nil {
		return fmt.Sprintf("left is not JSON: %v", err)
	}
	vb, err := decodeExact(b)
	if err != nil {
		return fmt.Sprintf("right is not JSON: %v", err)
	}
	c := &comparer{root: schema}
	return c.cmp(schema, "", va, vb)
}

func decodeExact(b []byte) (any, error) {
	d := json.NewDecoder(bytes.NewReader(b))
	d.UseNumber()
	var v any
	if err := d.Decode(&v); err != nil {
		return nil, err
	}
	return v, nil
}

type comparer struct{ root any }

// deref follows a local $ref so that subschemas behind "#/$defs/..." resolve.
func (c *comparer) deref(sub any) map[string]any {
	m, ok := sub.(map[string]any)
	if !ok {
		return nil
	}
	ref, ok := m["$ref"].(string)
	if !ok {
		return m
	}
	cur := c.root
	for _, seg := range strings.Split(strings.TrimPrefix(ref, "#/"), "/") {
		cm, ok := cur.(map[string]any)
		if !ok {
			return m
		}
		cur = cm[seg]
	}
	if target, ok := cur.(map[string]any); ok {
		return target
	}
	return m
}

func (c *comparer) property(sub any, key string) any {
	m := c.deref(sub)
	if m == nil {
		return nil
	}
	props, ok := m["properties"].(map[string]any)
	if !ok {
		return nil
	}
	return props[key]
}

func (c *comparer) items(sub any) any {
	m := c.deref(sub)
	if m == nil {
		return nil
	}
	return m["items"]
}

// isDeclaredDefault reports whether v is exactly the default the schema
// declares at this position.
func (c *comparer) isDeclaredDefault(sub any, v any) bool {
	m := c.deref(sub)
	if m == nil {
		return false
	}
	def, ok := m["default"]
	if !ok {
		return false
	}
	encoded, err := json.Marshal(def)
	if err != nil {
		return false
	}
	parsed, err := decodeExact(encoded)
	if err != nil {
		return false
	}
	return c.cmp(nil, "", parsed, v) == ""
}

func (c *comparer) cmp(sub any, path string, a, b any) string {
	switch av := a.(type) {
	case map[string]any:
		bv, ok := b.(map[string]any)
		if !ok {
			return fmt.Sprintf("%s: object vs %T", path, b)
		}
		for k, v := range av {
			child := c.property(sub, k)
			other, present := bv[k]
			if !present {
				if c.isDeclaredDefault(child, v) {
					continue
				}
				return fmt.Sprintf("%s.%s: missing on the right", path, k)
			}
			if d := c.cmp(child, path+"."+k, v, other); d != "" {
				return d
			}
		}
		for k, v := range bv {
			if _, present := av[k]; present {
				continue
			}
			if c.isDeclaredDefault(c.property(sub, k), v) {
				continue
			}
			return fmt.Sprintf("%s.%s: extra on the right", path, k)
		}
		return ""
	case []any:
		bv, ok := b.([]any)
		if !ok {
			return fmt.Sprintf("%s: array vs %T", path, b)
		}
		if len(av) != len(bv) {
			return fmt.Sprintf("%s: length %d vs %d", path, len(av), len(bv))
		}
		child := c.items(sub)
		for i := range av {
			if d := c.cmp(child, fmt.Sprintf("%s[%d]", path, i), av[i], bv[i]); d != "" {
				return d
			}
		}
		return ""
	case json.Number:
		bv, ok := b.(json.Number)
		if !ok {
			return fmt.Sprintf("%s: number vs %T", path, b)
		}
		ra, oka := new(big.Rat).SetString(av.String())
		rb, okb := new(big.Rat).SetString(bv.String())
		if !oka || !okb {
			return fmt.Sprintf("%s: unparseable number %q vs %q", path, av, bv)
		}
		if ra.Cmp(rb) != 0 {
			return fmt.Sprintf("%s: %s vs %s", path, av, bv)
		}
		return ""
	case nil:
		if b != nil {
			return fmt.Sprintf("%s: null vs %T", path, b)
		}
		return ""
	default:
		if a != b {
			return fmt.Sprintf("%s: %v vs %v (%T)", path, a, b, a)
		}
		return ""
	}
}

// TestSchemaDefaultsAreApplied covers a configuration that leaves the
// defaulted source fields out: it must validate, and decoding must materialise
// the defaults the schema declares, because Task 6 reads those two fields
// directly when it subscribes.
//
// The valid fixtures state these fields explicitly so that round-tripping them
// stays an exact comparison; this test is what covers omitting them.
func TestSchemaDefaultsAreApplied(t *testing.T) {
	payload := []byte(`{"revision":1,"gateway_id":"gw1","sources":[` +
		`{"source_id":"plc1","protocol":"opcua","opcua":{` +
		`"endpoint":"opc.tcp://testserver:4840",` +
		`"security_policy":"None","security_mode":"None","tags":["ns=2;s=Temp"]}}]}`)

	s := compile(t, "gateway-config")
	var inst any
	if err := json.Unmarshal(payload, &inst); err != nil {
		t.Fatalf("parse payload: %v", err)
	}
	if err := s.Validate(inst); err != nil {
		t.Fatalf("a config omitting the defaulted fields should validate: %v", err)
	}

	var cfg GatewayConfig
	if err := json.Unmarshal(payload, &cfg); err != nil {
		t.Fatalf("decode: %v", err)
	}
	if len(cfg.Sources) != 1 {
		t.Fatalf("got %d sources, want 1", len(cfg.Sources))
	}
	if got := cfg.Sources[0].Opcua.QueueSize; got != 100 {
		t.Errorf("queue_size = %d, want the schema default 100", got)
	}
	if got := cfg.Sources[0].Opcua.SamplingIntervalMs; got != 0 {
		t.Errorf("sampling_interval_ms = %d, want the schema default 0", got)
	}
}

// A validation error is reported over MQTT and committed in the test vectors,
// so it must read the same whichever directory the process runs in.
func TestValidationErrorsDoNotNameTheWorkingDirectory(t *testing.T) {
	wd, err := os.Getwd()
	if err != nil {
		t.Fatal(err)
	}
	err = ValidateBytes("gateway-config", []byte(`{"gateway_id":"gw1"}`))
	if err == nil {
		t.Fatal("a configuration with no revision or sources was accepted")
	}
	if msg := err.Error(); strings.Contains(msg, "file://") || strings.Contains(msg, wd) {
		t.Errorf("the error names a path on this machine: %s", msg)
	}
}
