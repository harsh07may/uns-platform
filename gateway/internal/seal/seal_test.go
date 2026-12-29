package seal

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func vectors(t *testing.T) (key Key, cases []struct{ Password, Sealed string }) {
	t.Helper()
	b, err := os.ReadFile("../../../testdata/seal-vectors.json")
	if err != nil {
		t.Fatal(err)
	}
	var v struct {
		Key   string
		Cases []struct{ Password, Sealed string }
	}
	if err := json.Unmarshal(b, &v); err != nil {
		t.Fatal(err)
	}
	if len(v.Cases) < 3 {
		t.Fatalf("only %d vectors", len(v.Cases))
	}
	key, err = Parse(v.Key)
	if err != nil {
		t.Fatal(err)
	}
	return key, v.Cases
}

// What the control API sealed, this opens.
func TestOpensWhatTheControlAPISealed(t *testing.T) {
	key, cases := vectors(t)
	for _, c := range cases {
		got, err := key.Password(&c.Sealed, nil)
		if err != nil || got != c.Password {
			t.Errorf("%s: got %q, %v, want %q", c.Sealed, got, err, c.Password)
		}
	}
}

func TestRefusesWhatItCannotTrust(t *testing.T) {
	key, cases := vectors(t)
	sealed := cases[0].Sealed
	other, err := Parse(strings.Repeat("ab", 32))
	if err != nil {
		t.Fatal(err)
	}
	last := byte('A')
	if sealed[len(sealed)-3] == last {
		last = 'B'
	}
	changed := sealed[:len(sealed)-3] + string(last) + sealed[len(sealed)-2:]
	for name, c := range map[string]struct {
		key    Key
		sealed string
		why    string
	}{
		"another key":    {other, sealed, "another key"},
		"changed":        {key, changed, "another key"},
		"no key":         {Key{}, sealed, "no key"},
		"not a password": {key, "v1.AAAA", "form"},
		"another scheme": {key, "v2." + sealed[3:], "form"},
	} {
		got, err := c.key.Password(&c.sealed, nil)
		if err == nil || got != "" || !strings.Contains(err.Error(), c.why) {
			t.Errorf("%s: got %q, %v, want an error about %q", name, got, err, c.why)
		}
	}
}

func TestTheStoredPasswordComesBeforeTheEnvironment(t *testing.T) {
	key, cases := vectors(t)
	t.Setenv("DEVICE_PASSWORD", "from the environment")
	env, unset := "DEVICE_PASSWORD", "NOT_SET_ANYWHERE"
	if got, _ := key.Password(&cases[0].Sealed, &env); got != cases[0].Password {
		t.Errorf("got %q, want the stored one", got)
	}
	if got, err := key.Password(nil, &env); err != nil || got != "from the environment" {
		t.Errorf("got %q, %v", got, err)
	}
	if got, err := key.Password(nil, nil); err != nil || got != "" {
		t.Errorf("neither: got %q, %v", got, err)
	}
	if _, err := key.Password(nil, &unset); err == nil || !strings.Contains(err.Error(), unset) {
		t.Errorf("a variable that is not set must be named, got %v", err)
	}
}

func TestLoad(t *testing.T) {
	dir := t.TempDir()
	if k, err := Load(filepath.Join(dir, "none")); err != nil || k != (Key{}) {
		t.Errorf("no file: %v", err)
	}
	path := filepath.Join(dir, "key")
	for text, ok := range map[string]bool{strings.Repeat("0f", 32) + "\n": true, "": false, "0f0f": false} {
		if err := os.WriteFile(path, []byte(text), 0o600); err != nil {
			t.Fatal(err)
		}
		if _, err := Load(path); (err == nil) != ok {
			t.Errorf("%q: %v", text, err)
		}
	}
}
