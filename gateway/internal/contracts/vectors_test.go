package contracts_test

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"uns/gateway/internal/contracts"
)

// TestCommittedVectorsMatchThisValidator holds testdata/gateway-config-vectors.json
// to the validator it was generated from.
//
// The committed file is what the Rust implementation in
// engine/crates/contracts/src/shape.rs is held to. Without this test, changing
// a rule here and not regenerating would leave Rust agreeing with a file that
// no longer describes this validator -- the two would then disagree about real
// configurations while every test passed.
func TestCommittedVectorsMatchThisValidator(t *testing.T) {
	path := filepath.Join("..", "..", "..", "testdata", "gateway-config-vectors.json")
	b, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("read %s: %v", path, err)
	}
	var file struct {
		Cases []struct {
			Why      string          `json:"why"`
			Document json.RawMessage `json:"document"`
			Accepted bool            `json:"accepted"`
			GoError  string          `json:"go_error"`
		} `json:"cases"`
	}
	if err := json.Unmarshal(b, &file); err != nil {
		t.Fatalf("parse %s: %v", path, err)
	}
	if len(file.Cases) < 150 {
		t.Fatalf("only %d vectors in %s: run `make gen`", len(file.Cases), path)
	}

	accepted := 0
	for _, c := range file.Cases {
		got := acceptable(c.Document)
		if got != c.Accepted {
			t.Errorf("%s: the committed file says accepted=%v, this validator says %v "+
				"(run `make gen`)\n%s", c.Why, c.Accepted, got, c.Document)
		}
		if c.Accepted {
			accepted++
		}
	}
	if accepted == 0 {
		t.Error("no vector is accepted: the file cannot be holding anything to account")
	}
	if accepted == len(file.Cases) {
		t.Error("every vector is accepted: the file cannot be holding anything to account")
	}
}

// acceptable runs the same three layers, in the same order, as config.Parse.
func acceptable(doc []byte) bool {
	if err := contracts.ValidateBytes("gateway-config", doc); err != nil {
		return false
	}
	var c contracts.GatewayConfig
	if err := json.Unmarshal(doc, &c); err != nil {
		return false
	}
	return contracts.ValidateConfig(c) == nil
}
