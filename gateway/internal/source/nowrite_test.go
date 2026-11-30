package source

import (
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/gopcua/opcua/ua"
)

// TestNoWriteCalls enforces that the gateway is read-only.
//
// A gateway that can write to a PLC is a safety problem, not a feature: it sits
// between an operator's historian and live process control. The constraint is
// easy to break by accident, because gopcua's client offers Write and Call
// beside the reads, so it is checked mechanically across the whole module
// rather than left to review.
//
// The check is written against gopcua's own API rather than against any
// `.Write(` it can find: strings.Builder and os.File have Write methods too,
// and a grep that flagged those would be turned off within a week. Files that
// import the gopcua client package are held to the stricter rule, since that
// is where a dangerous Write or Call could actually be issued.
func TestNoWriteCalls(t *testing.T) {
	const clientImport = `"github.com/gopcua/opcua"`

	// Unambiguous: these name OPC UA services that mutate a server, and have
	// no innocent meaning anywhere in this module.
	alwaysForbidden := []string{
		"AddNodes",
		"DeleteNodes",
		"AddReferences",
		"DeleteReferences",
		"HistoryUpdate",
		"ua.WriteRequest",
		"ua.CallRequest",
		"RegisterNodes",
	}

	// Only meaningful where a gopcua client is in scope.
	forbiddenWithClient := []string{".Write(", ".Call("}

	root := filepath.Join("..", "..")
	var scanned int

	err := filepath.WalkDir(root, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.IsDir() {
			return nil
		}
		name := d.Name()
		if !strings.HasSuffix(name, ".go") || strings.HasSuffix(name, "_test.go") {
			return nil
		}
		// contracts.go is generated from the schemas and contains no OPC UA
		// calls, but it is long; skipping it keeps the check about hand-written
		// code.
		if name == "contracts.go" {
			return nil
		}

		b, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		scanned++
		content := string(b)
		hasClient := strings.Contains(content, clientImport)

		for i, line := range strings.Split(content, "\n") {
			code, _, _ := strings.Cut(line, "//")
			for _, bad := range alwaysForbidden {
				if strings.Contains(code, bad) {
					t.Errorf("%s:%d uses %q: the gateway must not mutate an OPC UA server\n\t%s",
						path, i+1, bad, strings.TrimSpace(line))
				}
			}
			if !hasClient {
				continue
			}
			for _, bad := range forbiddenWithClient {
				if strings.Contains(code, bad) {
					t.Errorf("%s:%d uses %q in a file that imports the gopcua client: "+
						"the gateway must not write to or call a PLC\n\t%s",
						path, i+1, bad, strings.TrimSpace(line))
				}
			}
		}
		return nil
	})
	if err != nil {
		t.Fatalf("walk %s: %v", root, err)
	}

	// Without this the check would pass silently if the walk found nothing.
	if scanned < 5 {
		t.Fatalf("scanned only %d Go files under %s; the check is not looking where it should",
			scanned, root)
	}
	t.Logf("checked %d Go files", scanned)
}

func TestTypeNameCoversTheEnvelopeEnum(t *testing.T) {
	// Every name TypeName can return must be a type the envelope's enum
	// admits, or a sample would be published with a type the historian
	// rejects.
	want := map[string]bool{
		"Boolean": true, "SByte": true, "Byte": true,
		"Int16": true, "UInt16": true, "Int32": true, "UInt32": true,
		"Int64": true, "UInt64": true, "Float": true, "Double": true,
		"String": true, "DateTime": true,
	}
	for id := 0; id < 32; id++ {
		name := TypeName(ua.TypeID(id))
		if name == "" {
			continue // not representable; the envelope reports a bad null
		}
		if !want[name] {
			t.Errorf("TypeName(%d) = %q, which is not in the envelope's type enum", id, name)
		}
	}
}
