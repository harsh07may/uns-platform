package config

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"uns/gateway/internal/bootstrap"
	"uns/gateway/internal/contracts"
)

func settings(t *testing.T) bootstrap.Settings {
	t.Helper()
	return bootstrap.Settings{
		GatewayID:   "gw1",
		MQTTURL:     "mqtts://localhost:8883",
		CAFile:      "/certs/ca.crt",
		CertFile:    "/certs/gw1.crt",
		KeyFile:     "/certs/gw1.key",
		DataDir:     t.TempDir(),
		MetricsAddr: ":9101",
	}
}

// secureConfig is a configuration that must validate cleanly, so a test can
// change exactly the one thing it is about.
func secureConfig() []byte {
	return []byte(`{
		"revision": 3,
		"gateway_id": "gw1",
		"sources": [{
			"source_id": "plc1",
			"protocol": "opcua",
			"opcua": {
				"endpoint": "opc.tcp://plc1.example:4840",
				"security_policy": "Basic256Sha256",
				"security_mode": "SignAndEncrypt",
				"tags": ["ns=2;s=Temp"]
			}
		}]
	}`)
}

// withJSON applies edits to the secure configuration and returns the result.
func withJSON(t *testing.T, edit func(map[string]any)) []byte {
	t.Helper()
	var doc map[string]any
	if err := json.Unmarshal(secureConfig(), &doc); err != nil {
		t.Fatalf("decode base config: %v", err)
	}
	edit(doc)
	out, err := json.Marshal(doc)
	if err != nil {
		t.Fatalf("encode edited config: %v", err)
	}
	return out
}

// opcuaOf reaches the first source's OPC UA settings. The settings a source
// carries now live under the protocol that owns them, so a test changing one
// has to say which protocol it means.
func opcuaOf(t *testing.T, doc map[string]any) map[string]any {
	t.Helper()
	src := doc["sources"].([]any)[0].(map[string]any)
	o, ok := src["opcua"].(map[string]any)
	if !ok {
		t.Fatalf("source has no opcua settings: %v", src)
	}
	return o
}

func mustParse(t *testing.T, b []byte) *contracts.GatewayConfig {
	t.Helper()
	c, err := Parse(b)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	return c
}

func TestParseAcceptsAValidConfig(t *testing.T) {
	c := mustParse(t, secureConfig())
	if c.Revision != 3 || c.GatewayId != "gw1" || len(c.Sources) != 1 {
		t.Errorf("parsed %+v, want revision 3, gateway gw1, one source", c)
	}
}

// Unknown fields and duplicate tags are what the generated type does not catch
// on its own, so Parse has to run the schema as well as decode.
func TestParseRejectsUnknownField(t *testing.T) {
	b := withJSON(t, func(doc map[string]any) { doc["gatway_id"] = "gw1" })

	if _, err := Parse(b); err == nil {
		t.Fatal("a misspelled field must be rejected, not ignored")
	}
}

func TestParseRejectsDuplicateTags(t *testing.T) {
	b := withJSON(t, func(doc map[string]any) {
		opcuaOf(t, doc)["tags"] = []any{"ns=2;s=Temp", "ns=2;s=Temp"}
	})

	if _, err := Parse(b); err == nil {
		t.Fatal("duplicate tags must be rejected; they would subscribe twice")
	}
}

func TestParseRejectsMalformedJSON(t *testing.T) {
	if _, err := Parse([]byte(`{"revision":`)); err == nil {
		t.Fatal("malformed JSON must be rejected")
	}
}

func TestValidateAcceptsAValidConfig(t *testing.T) {
	if err := Validate(mustParse(t, secureConfig()), settings(t)); err != nil {
		t.Errorf("Validate: %v", err)
	}
}

// A gateway must refuse a configuration meant for a different gateway, or a
// misrouted deploy would silently retarget it.
func TestValidateRejectsForeignGatewayID(t *testing.T) {
	b := withJSON(t, func(doc map[string]any) { doc["gateway_id"] = "gw2" })

	err := Validate(mustParse(t, b), settings(t))
	if err == nil {
		t.Fatal("a config for gw2 must not be applied by gw1")
	}
	if !strings.Contains(err.Error(), "gw2") {
		t.Errorf("error should name the foreign id, got: %v", err)
	}
}

// A duplicated source_id is a shape rule, not an environment one, so Parse
// refuses it: two sources with one id would publish to the same raw topic with
// two independent sequence counters, and the historian would see a stream that
// goes backwards.
func TestParseRejectsDuplicateSourceIDs(t *testing.T) {
	b := withJSON(t, func(doc map[string]any) {
		src := doc["sources"].([]any)[0].(map[string]any)
		second := map[string]any{}
		for k, v := range src {
			second[k] = v
		}
		// A shallow copy shares the settings map, so give the second source its
		// own; otherwise this edit would change both and the pair would be
		// identical for a reason the test does not intend.
		second["opcua"] = map[string]any{
			"endpoint":        "opc.tcp://plc2.example:4840",
			"security_policy": "Basic256Sha256",
			"security_mode":   "SignAndEncrypt",
			"tags":            []any{"ns=2;s=Temp"},
		}
		doc["sources"] = []any{src, second}
	})

	_, err := Parse(b)
	if err == nil {
		t.Fatal("two sources with the same source_id must be rejected")
	}
	if !strings.Contains(err.Error(), "plc1") {
		t.Errorf("error should name the duplicated id, got: %v", err)
	}
}

// Security None is a test and development affordance. Without the explicit
// opt-in it must be refused, so a config cannot quietly turn off encryption.
func TestValidateRejectsInsecureUnlessAllowed(t *testing.T) {
	b := withJSON(t, func(doc map[string]any) {
		o := opcuaOf(t, doc)
		o["security_policy"] = "None"
		o["security_mode"] = "None"
	})
	c := mustParse(t, b)

	s := settings(t)
	if err := Validate(c, s); err == nil {
		t.Fatal("security None must be refused without GW_ALLOW_INSECURE")
	}

	s.AllowInsecure = true
	if err := Validate(c, s); err != nil {
		t.Errorf("security None must be accepted with GW_ALLOW_INSECURE: %v", err)
	}

	// Accepted for this one device, whatever the gateway's switch says.
	s.AllowInsecure = false
	c.Sources[0].Opcua.AllowUnencrypted = true
	if err := Validate(c, s); err != nil {
		t.Errorf("security None must be accepted for a device somebody accepted it for: %v", err)
	}
	broker := contracts.Source{SourceId: "b", Protocol: contracts.SourceProtocolMqtt,
		Mqtt: &contracts.MqttSettings{Broker: "mqtt://b:1883", TopicFilter: "x/#"}}
	c.Sources = append(c.Sources, broker)
	if err := Validate(c, s); err == nil {
		t.Error("accepting it for one device must not accept it for another")
	}
	c.Sources[1].Mqtt.AllowUnencrypted = true
	if err := Validate(c, s); err != nil {
		t.Errorf("an mqtt:// broker somebody accepted: %v", err)
	}
}

// A password this gateway cannot open is a revision it cannot run, and is
// reported as one instead of failing at every attempt to connect.
func TestValidateOpensTheStoredPassword(t *testing.T) {
	sealed := "v1.AAAA"
	c := mustParse(t, secureConfig())
	c.Sources[0].Opcua.PasswordSealed = &sealed
	if err := Validate(c, settings(t)); err == nil || !strings.Contains(err.Error(), "password") {
		t.Errorf("got %v, want the password named", err)
	}
}

// Half-insecure is still insecure: a policy and a mode that disagree must not
// slip through either branch of the check.
func TestValidateRejectsMixedSecurity(t *testing.T) {
	for _, tc := range []struct{ policy, mode string }{
		{"Basic256Sha256", "None"},
		{"None", "SignAndEncrypt"},
	} {
		t.Run(tc.policy+"/"+tc.mode, func(t *testing.T) {
			b := withJSON(t, func(doc map[string]any) {
				o := opcuaOf(t, doc)
				o["security_policy"] = tc.policy
				o["security_mode"] = tc.mode
			})

			if err := Validate(mustParse(t, b), settings(t)); err == nil {
				t.Errorf("policy %s with mode %s must be refused without the opt-in",
					tc.policy, tc.mode)
			}
		})
	}
}

// The password itself never appears in configuration, so a configuration that
// names an unset variable would fail at connect time. Catching it here means
// the revision is reported rejected instead of the source flapping.
func TestValidateRequiresPasswordEnvSet(t *testing.T) {
	b := withJSON(t, func(doc map[string]any) {
		o := opcuaOf(t, doc)
		o["username"] = "uns_reader"
		o["password_env"] = "PLC1_PW"
	})
	c := mustParse(t, b)

	err := Validate(c, settings(t))
	if err == nil {
		t.Fatal("an unset password_env must be rejected")
	}
	if !strings.Contains(err.Error(), "PLC1_PW") {
		t.Errorf("error should name the variable, got: %v", err)
	}

	t.Setenv("PLC1_PW", "secret")
	if err := Validate(c, settings(t)); err != nil {
		t.Errorf("with PLC1_PW set the config should validate: %v", err)
	}
}

func TestLoadLastGoodNoneReturnsNil(t *testing.T) {
	c, err := LoadLastGood(t.TempDir())
	if err != nil {
		t.Fatalf("LoadLastGood with no cache should not error: %v", err)
	}
	if c != nil {
		t.Errorf("LoadLastGood = %+v, want nil", c)
	}
}

// The cache is written through a temp file and renamed, so a crash mid-write
// cannot leave a half-written configuration where the gateway reads one. A
// stale temp file from such a crash must be ignored.
func TestSaveLastGoodIsAtomic(t *testing.T) {
	dir := t.TempDir()
	want := mustParse(t, secureConfig())

	stale := filepath.Join(dir, "config.last-good.json.tmp")
	if err := os.WriteFile(stale, []byte(`{"revision": 99, "truncated`), 0o600); err != nil {
		t.Fatalf("plant a stale temp file: %v", err)
	}

	if c, err := LoadLastGood(dir); err != nil || c != nil {
		t.Fatalf("a stale temp file must be ignored, got (%+v, %v)", c, err)
	}

	if err := SaveLastGood(dir, want); err != nil {
		t.Fatalf("SaveLastGood: %v", err)
	}

	got, err := LoadLastGood(dir)
	if err != nil {
		t.Fatalf("LoadLastGood: %v", err)
	}
	if got == nil {
		t.Fatal("LoadLastGood returned nil after a save")
	}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("loaded %+v, want %+v", got, want)
	}

	// The saved file must itself be a configuration the gateway would accept,
	// not just something that decodes.
	saved, err := os.ReadFile(filepath.Join(dir, "config.last-good.json"))
	if err != nil {
		t.Fatalf("read the saved cache: %v", err)
	}
	if _, err := Parse(saved); err != nil {
		t.Errorf("the saved cache does not pass Parse: %v", err)
	}
}

func TestSaveLastGoodOverwritesAnEarlierRevision(t *testing.T) {
	dir := t.TempDir()
	first := mustParse(t, secureConfig())
	if err := SaveLastGood(dir, first); err != nil {
		t.Fatalf("save first: %v", err)
	}

	second := mustParse(t, withJSON(t, func(doc map[string]any) { doc["revision"] = 4 }))
	if err := SaveLastGood(dir, second); err != nil {
		t.Fatalf("save second: %v", err)
	}

	got, err := LoadLastGood(dir)
	if err != nil {
		t.Fatalf("LoadLastGood: %v", err)
	}
	if got.Revision != 4 {
		t.Errorf("revision = %d, want the later 4", got.Revision)
	}
}

// A cache that was corrupted on disk must be reported, not silently treated as
// "no configuration", which would leave the gateway idle and quiet about it.
func TestLoadLastGoodRejectsCorruptCache(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "config.last-good.json")
	if err := os.WriteFile(path, []byte(`{"revision": 1, "truncated`), 0o600); err != nil {
		t.Fatalf("write corrupt cache: %v", err)
	}

	if _, err := LoadLastGood(dir); err == nil {
		t.Error("a corrupt cache must be reported as an error")
	}
}
