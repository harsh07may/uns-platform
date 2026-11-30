// Package raw turns an OPC UA sample into the topic and payload the gateway
// publishes: raw/<gateway-id>/<source-id>/<node-id>, carrying a raw envelope.
package raw

import (
	"encoding/json"
	"fmt"
	"math"
	"strings"
	"time"

	"github.com/gopcua/opcua/ua"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/source"
)

// Topic is where a sample from one node is published.
func Topic(gatewayID, sourceID, nodeID string) string {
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
	return c < 0x20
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

// Envelope encodes a sample as a raw envelope payload.
//
// Integral values are written as JSON integers and stay exact across the full
// 64-bit range. This is the point at which precision would be lost if the
// value were routed through a float: an Int64 lifetime counter at
// 9007199254740993 would be published as 9007199254740992, with no error
// anywhere. contracts.DecodeRawEnvelope reads them back by the declared type.
//
// A value the envelope cannot carry -- an array, a structure, a byte string, a
// non-finite float -- is published as a null with quality bad, so the gap is
// visible in history rather than silently absent.
func Envelope(s source.Sample, seq uint64) ([]byte, error) {
	declared, err := envelopeType(s.DataType)
	if err != nil {
		return nil, err
	}

	value, representable := encodeValue(s.DataType, s.Value)

	quality := contracts.RawEnvelopeQualityGood
	if !representable || !isGood(s.Status) {
		quality = contracts.RawEnvelopeQualityBad
	}

	// A server that reports no source timestamp still needs a usable event
	// time: it is part of the dedup key and orders the history.
	ts := s.SourceTime
	if ts.IsZero() {
		ts = s.GatewayTime
	}

	env := contracts.RawEnvelope{
		Value:   value,
		Type:    declared,
		Quality: quality,
		Ts:      ts.UTC(),
		GwTs:    s.GatewayTime.UTC(),
		Seq:     int(seq),
	}
	b, err := json.Marshal(env)
	if err != nil {
		return nil, fmt.Errorf("encode envelope for %s: %w", s.NodeID, err)
	}
	return b, nil
}

// envelopeType maps a sample's OPC UA type name onto the envelope's enum.
//
// A variant the envelope cannot carry has no name of its own in that enum --
// it holds the thirteen types the value union can express -- so such a sample
// is declared String and published as a null with quality bad. The declared
// type carries no interpretive weight when the value is null; what matters is
// that the sample is visible and the envelope still matches its contract.
func envelopeType(name string) (contracts.RawEnvelopeType, error) {
	switch name {
	case "Boolean":
		return contracts.RawEnvelopeTypeBoolean, nil
	case "SByte":
		return contracts.RawEnvelopeTypeSByte, nil
	case "Byte":
		return contracts.RawEnvelopeTypeByte, nil
	case "Int16":
		return contracts.RawEnvelopeTypeInt16, nil
	case "UInt16":
		return contracts.RawEnvelopeTypeUInt16, nil
	case "Int32":
		return contracts.RawEnvelopeTypeInt32, nil
	case "UInt32":
		return contracts.RawEnvelopeTypeUInt32, nil
	case "Int64":
		return contracts.RawEnvelopeTypeInt64, nil
	case "UInt64":
		return contracts.RawEnvelopeTypeUInt64, nil
	case "Float":
		return contracts.RawEnvelopeTypeFloat, nil
	case "Double":
		return contracts.RawEnvelopeTypeDouble, nil
	case "String":
		return contracts.RawEnvelopeTypeString, nil
	case "DateTime":
		return contracts.RawEnvelopeTypeDateTime, nil
	case "":
		// The source could not name the type, which is how it reports a
		// variant outside the union.
		return contracts.RawEnvelopeTypeString, nil
	default:
		return "", fmt.Errorf("unknown OPC UA type %q", name)
	}
}

// encodeValue converts a sample value to something the envelope can carry,
// reporting whether it could. Integral types keep their Go integer type, so
// encoding/json writes exact digits rather than a float's approximation.
func encodeValue(dataType string, v any) (any, bool) {
	switch value := v.(type) {
	case nil:
		return nil, false
	case bool:
		return value, true
	case int8:
		return int64(value), true
	case int16:
		return int64(value), true
	case int32:
		return int64(value), true
	case int64:
		return value, true
	case uint8:
		return uint64(value), true
	case uint16:
		return uint64(value), true
	case uint32:
		return uint64(value), true
	case uint64:
		return value, true
	case float32:
		return finite(float64(value))
	case float64:
		return finite(value)
	case string:
		return value, true
	case time.Time:
		return value.UTC().Format(time.RFC3339Nano), true
	case ua.StatusCode:
		// A status code is a diagnostic, not a tag value.
		return nil, false
	default:
		// Arrays, byte strings, structures, extension objects: no
		// representation in the value union.
		_ = dataType
		return nil, false
	}
}

// isGood reports whether an OPC UA status code means the value is usable.
//
// A status code carries its severity in the top two bits: 00 is Good, 01 is
// Uncertain and 10 is Bad. Both Uncertain and Bad become quality "bad" in the
// envelope, because a consumer that cannot tell them apart is better served by
// not trusting either. Quality "stale" is not set here: it belongs to the
// modelling engine, which marks a tag stale when its gateway goes offline.
func isGood(code ua.StatusCode) bool {
	const severityMask = 0xC000_0000
	return uint32(code)&severityMask == 0
}

// finite rejects NaN and the infinities, which are not valid JSON numbers: a
// sample carrying one has to become a bad-quality null rather than failing the
// whole batch it was encoded in.
func finite(f float64) (any, bool) {
	if math.IsNaN(f) || math.IsInf(f, 0) {
		return nil, false
	}
	return f, true
}
