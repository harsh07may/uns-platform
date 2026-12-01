// Package topic builds and reads the raw topics a gateway publishes to.
//
// This is a contract, not an implementation detail: the historian names the
// tag a row came from by reversing it, and the drills check it end to end. It
// lives outside internal/ so there is exactly one implementation in Go.
package topic

import (
	"fmt"
	"strings"
)

// Topic is where a sample from one node is published.
func For(gatewayID, sourceID, nodeID string) string {
	return "raw/" + gatewayID + "/" + sourceID + "/" + EncodeNodeID(nodeID)
}

// EncodeNodeID makes a node id safe to use as a single MQTT topic level.
//
// S7 string addressing produces node ids like ns=3;s="DB_Main"."Station/1",
// which carry characters that either add topic levels (/) or are MQTT
// wildcards (+, #). Those are percent-encoded, along with % itself so the
// encoding is reversible, and with the control bytes below 0x20, which are not
// valid in an MQTT topic at all.
//
// Everything else, non-ASCII included, is left alone: MQTT topics are UTF-8
// and a readable topic is worth more than a fully escaped one.
func EncodeNodeID(nodeID string) string {
	var b strings.Builder
	b.Grow(len(nodeID))
	for i := 0; i < len(nodeID); i++ {
		c := nodeID[i]
		if mustEscape(c) {
			b.WriteString(fmt.Sprintf("%%%02X", c))
			continue
		}
		b.WriteByte(c)
	}
	return b.String()
}

func mustEscape(c byte) bool {
	switch c {
	case '%', '/', '+', '#':
		return true
	}
	// MQTT 5 forbids only U+0000 in a topic name, so escaping the rest of the
	// C0 range and DEL is a readability choice rather than a conformance one:
	// a node id carrying one should show up as %7F in a topic a human reads,
	// not as an invisible byte.
	return c < 0x20 || c == 0x7F
}

// DecodeNodeID reverses EncodeNodeID, so the historian can name the tag a row
// came from.
func DecodeNodeID(s string) (string, error) {
	var b strings.Builder
	b.Grow(len(s))
	for i := 0; i < len(s); i++ {
		if s[i] != '%' {
			b.WriteByte(s[i])
			continue
		}
		if i+2 >= len(s) {
			return "", fmt.Errorf("truncated escape at offset %d in %q", i, s)
		}
		hi, err := unhex(s[i+1])
		if err != nil {
			return "", fmt.Errorf("bad escape at offset %d in %q: %w", i, s, err)
		}
		lo, err := unhex(s[i+2])
		if err != nil {
			return "", fmt.Errorf("bad escape at offset %d in %q: %w", i, s, err)
		}
		b.WriteByte(hi<<4 | lo)
		i += 2
	}
	return b.String(), nil
}

func unhex(c byte) (byte, error) {
	switch {
	case c >= '0' && c <= '9':
		return c - '0', nil
	case c >= 'A' && c <= 'F':
		return c - 'A' + 10, nil
	case c >= 'a' && c <= 'f':
		return c - 'a' + 10, nil
	}
	return 0, fmt.Errorf("%q is not a hex digit", c)
}
