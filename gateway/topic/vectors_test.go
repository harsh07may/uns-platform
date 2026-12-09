package topic

import (
	"encoding/json"
	"os"
	"testing"
)

const vectorsPath = "../../testdata/topic-vectors.json"

type encodeCase struct {
	Why     string `json:"why"`
	NodeID  string `json:"node_id"`
	Encoded string `json:"encoded"`
}

type topicCase struct {
	Gateway string `json:"gateway"`
	Source  string `json:"source"`
	NodeID  string `json:"node_id"`
	Topic   string `json:"topic"`
}

type vectors struct {
	Encode []encodeCase `json:"encode"`
	Topics []topicCase  `json:"topics"`
}

func readVectors(t *testing.T) vectors {
	t.Helper()
	body, err := os.ReadFile(vectorsPath)
	if err != nil {
		t.Fatalf("read %s: %v", vectorsPath, err)
	}
	var v vectors
	if err := json.Unmarshal(body, &v); err != nil {
		t.Fatalf("parse %s: %v", vectorsPath, err)
	}
	return v
}

// The committed vectors are what the Rust side is held to, and they are
// generated from this package. If they drift -- because EncodeNodeID changed
// and `make gen` was not run -- the other language is being held to an
// encoding this one no longer produces, and nothing else would say so.
func TestCommittedVectorsMatchThisEncoder(t *testing.T) {
	v := readVectors(t)
	if len(v.Encode) < 128 {
		t.Fatalf("%s holds %d encode cases; the ASCII sweep alone is 128",
			vectorsPath, len(v.Encode))
	}
	for _, c := range v.Encode {
		if got := EncodeNodeID(c.NodeID); got != c.Encoded {
			t.Errorf("%s: EncodeNodeID(%q) = %q, vectors say %q (run `make gen`)",
				c.Why, c.NodeID, got, c.Encoded)
		}
		back, err := DecodeNodeID(c.Encoded)
		if err != nil {
			t.Errorf("%s: DecodeNodeID(%q): %v", c.Why, c.Encoded, err)
			continue
		}
		if back != c.NodeID {
			t.Errorf("%s: DecodeNodeID(%q) = %q, want %q", c.Why, c.Encoded, back, c.NodeID)
		}
	}
	if len(v.Topics) == 0 {
		t.Fatalf("%s holds no topic cases", vectorsPath)
	}
	for _, c := range v.Topics {
		if got := For(c.Gateway, c.Source, c.NodeID); got != c.Topic {
			t.Errorf("For(%q, %q, %q) = %q, vectors say %q (run `make gen`)",
				c.Gateway, c.Source, c.NodeID, got, c.Topic)
		}
	}
}
