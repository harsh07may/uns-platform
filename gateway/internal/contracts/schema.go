package contracts

// Schema validation against the JSON Schemas the types were generated from.
//
// The generated UnmarshalJSON methods check required fields, enums, patterns
// and numeric bounds, but not every constraint the schemas express: a desired
// configuration with a misspelled field or a duplicated tag would decode
// cleanly. Validating against the schema itself closes that gap, which matters
// most for configuration arriving over MQTT from outside the gateway.
//
// This file is hand-written. contracts.go and schemas/ beside it are produced
// by `make gen`.

import (
	"bytes"
	"embed"
	"fmt"
	"path"
	"sync"

	"github.com/santhosh-tekuri/jsonschema/v6"
)

//go:embed schemas/*.schema.json
var schemaFS embed.FS

// Schemas are registered under an absolute URL of their own. Given a bare file
// name, the compiler resolves it against the working directory, and that path
// then appears in every validation error: in what the gateway reports, and in
// the committed test vectors, which differed on every machine.
const schemaBase = "embedded:///"

var (
	compileOnce sync.Once
	compiled    map[string]*jsonschema.Schema
	compileErr  error
)

// compileAll compiles every embedded schema once, with all of them registered
// so that a $ref between them resolves.
func compileAll() (map[string]*jsonschema.Schema, error) {
	entries, err := schemaFS.ReadDir("schemas")
	if err != nil {
		return nil, fmt.Errorf("read embedded schemas: %w", err)
	}

	c := jsonschema.NewCompiler()
	// draft 2020-12 treats `format` as an annotation unless assertion is on.
	// These are wire contracts: a `ts` that is not a date-time is invalid.
	c.AssertFormat()

	names := make([]string, 0, len(entries))
	for _, e := range entries {
		base := e.Name()
		f, err := schemaFS.Open(path.Join("schemas", base))
		if err != nil {
			return nil, fmt.Errorf("open embedded %s: %w", base, err)
		}
		doc, err := jsonschema.UnmarshalJSON(f)
		closeErr := f.Close()
		if err != nil {
			return nil, fmt.Errorf("parse embedded %s: %w", base, err)
		}
		if closeErr != nil {
			return nil, fmt.Errorf("close embedded %s: %w", base, closeErr)
		}
		if err := c.AddResource(schemaBase+base, doc); err != nil {
			return nil, fmt.Errorf("add embedded %s: %w", base, err)
		}
		names = append(names, base)
	}

	out := make(map[string]*jsonschema.Schema, len(names))
	for _, base := range names {
		s, err := c.Compile(schemaBase + base)
		if err != nil {
			return nil, fmt.Errorf("compile %s: %w", base, err)
		}
		out[base] = s
	}
	return out, nil
}

// Schema returns the compiled schema of the given name, such as
// "gateway-config" or "raw-envelope".
func Schema(name string) (*jsonschema.Schema, error) {
	compileOnce.Do(func() { compiled, compileErr = compileAll() })
	if compileErr != nil {
		return nil, compileErr
	}
	s, ok := compiled[name+".schema.json"]
	if !ok {
		return nil, fmt.Errorf("no embedded schema named %q", name)
	}
	return s, nil
}

// ValidateBytes checks a JSON document against the named schema.
func ValidateBytes(name string, b []byte) error {
	s, err := Schema(name)
	if err != nil {
		return err
	}
	inst, err := jsonschema.UnmarshalJSON(bytes.NewReader(b))
	if err != nil {
		return fmt.Errorf("not valid JSON: %w", err)
	}
	if err := s.Validate(inst); err != nil {
		return fmt.Errorf("does not match the %s schema: %w", name, err)
	}
	return nil
}
