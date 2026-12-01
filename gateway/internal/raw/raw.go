// Package raw turns an OPC UA sample into the topic and payload the gateway
// publishes: raw/<gateway-id>/<source-id>/<node-id>, carrying a raw envelope.
package raw

import (
	"encoding/json"
	"fmt"
	"math"
	"time"

	"github.com/gopcua/opcua/ua"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/source"
	"uns/gateway/topic"
)

// Topic is where a sample from one node is published. The encoding lives in
// package topic, which is outside internal/ because consumers reverse it.
func Topic(gatewayID, sourceID, nodeID string) string {
	return topic.For(gatewayID, sourceID, nodeID)
}

// EncodeNodeID and DecodeNodeID are re-exported so callers in this package
// need not import both.
func EncodeNodeID(nodeID string) string { return topic.EncodeNodeID(nodeID) }

// DecodeNodeID reverses EncodeNodeID.
func DecodeNodeID(s string) (string, error) { return topic.DecodeNodeID(s) }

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
