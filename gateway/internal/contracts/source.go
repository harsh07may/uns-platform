package contracts

import (
	"fmt"
	"strings"
)

// ValidateSource enforces the rules the schema deliberately does not express.
//
// Two of them, and the first is the reason this file exists at all.
//
// **Exactly one settings object, matching `protocol`.** The natural JSON
// Schema spelling is `oneOf` or `if`/`then`. Neither may be used in a schema
// this repository generates from: go-jsonschema silently drops every `oneOf`
// branch and emits `interface{}` for `if`/`then`, while the runtime validator
// honours both. A document would pass validation and then be decoded into a
// struct missing the fields its branch carried, with no error raised anywhere
// -- a gateway told to poll a Modbus device would come up with no registers
// and no complaint. So the schema uses nested per-variant objects with a
// sibling discriminator, and the pairing rule is checked here, by hand, where
// a mismatch is an error a person can read. CLAUDE.md records the evidence.
//
// **An MQTT filter that cannot reach this platform's own namespaces.** The
// MQTT driver subscribes to a foreign broker, but nothing stops someone
// pointing it at this one. A filter of `#`, or `raw/#`, would have the gateway
// republish every message it collects back into `raw/` -- including its own
// output, which it would then collect again. One retained message becomes an
// unbounded loop through the historian.
func ValidateSource(s Source) error {
	if err := exactlyOneSettingsBlock(s); err != nil {
		return err
	}
	if s.Mqtt != nil {
		if err := validateMqtt(*s.Mqtt); err != nil {
			return fmt.Errorf("source %s: %w", s.SourceId, err)
		}
	}
	if s.ModbusTcp != nil {
		if err := validateModbus(*s.ModbusTcp); err != nil {
			return fmt.Errorf("source %s: %w", s.SourceId, err)
		}
	}
	return nil
}

func exactlyOneSettingsBlock(s Source) error {
	present := make([]string, 0, 3)
	if s.Opcua != nil {
		present = append(present, "opcua")
	}
	if s.ModbusTcp != nil {
		present = append(present, "modbus_tcp")
	}
	if s.Mqtt != nil {
		present = append(present, "mqtt")
	}

	want := string(s.Protocol)
	switch len(present) {
	case 0:
		return fmt.Errorf(
			"source %s: protocol is %q but there is no %q settings object",
			s.SourceId, want, want)
	case 1:
		if present[0] != want {
			return fmt.Errorf(
				"source %s: protocol is %q but the settings object is %q; "+
					"the two must name the same driver",
				s.SourceId, want, present[0])
		}
		return nil
	default:
		return fmt.Errorf(
			"source %s: %d settings objects (%s) but a source speaks one protocol",
			s.SourceId, len(present), strings.Join(present, ", "))
	}
}

// reservedPrefixes are this platform's own namespaces on its own broker.
//
// `raw/` is the loop: a gateway collecting from it republishes into it.
// `_meta/` and `config/` are quieter but no better -- a gateway's own health
// and desired configuration would be rewritten as device data and stored as
// history, and a `config/` message collected and republished is a
// configuration appearing on a topic nothing authorised.
var reservedPrefixes = []string{"raw/", "_meta/", "config/"}

// matchesReserved reports whether an MQTT topic filter could match any topic
// under a reserved prefix.
//
// Filter matching, not string matching. `#` alone matches everything, `+/x`
// matches `raw/x`, and `raw` with no slash matches only the topic `raw`, which
// is not under the prefix at all. Comparing prefixes as text gets every one of
// those wrong, so the filter's own wildcards are walked instead.
func matchesReserved(filter string) (string, bool) {
	for _, prefix := range reservedPrefixes {
		if filterCanMatch(filter, strings.TrimSuffix(prefix, "/")) {
			return prefix, true
		}
	}
	return "", false
}

// filterCanMatch reports whether filter could match some topic whose first
// level is first.
func filterCanMatch(filter, first string) bool {
	if filter == "" {
		return false
	}
	levels := strings.Split(filter, "/")
	switch levels[0] {
	case "#":
		// `#` matches the whole tree from here, including deeper levels.
		return true
	case "+":
		// `+` matches any single level, so it matches this one. It must still
		// be able to reach something below it.
		return len(levels) > 1
	case first:
		// It must reach *below* this level to be inside the namespace. A
		// filter of exactly "raw" matches the single topic "raw", which is
		// not under "raw/" and is nothing this platform publishes to.
		return len(levels) > 1
	default:
		return false
	}
}

func validateMqtt(m MqttSettings) error {
	if prefix, bad := matchesReserved(m.TopicFilter); bad {
		return fmt.Errorf(
			"topic_filter %q can match this platform's own %s namespace; "+
				"a gateway collecting from there republishes the platform's "+
				"traffic as device data, and from raw/ it collects its own output",
			m.TopicFilter, prefix)
	}
	if m.Payload == MqttSettingsPayloadJsonPointer && (m.Pointer == nil || *m.Pointer == "") {
		return fmt.Errorf("payload is json_pointer but no pointer is given")
	}
	if m.Payload != MqttSettingsPayloadJsonPointer && m.Pointer != nil && *m.Pointer != "" {
		return fmt.Errorf("pointer is set but payload is %q, which does not use one", m.Payload)
	}

	// `type` has no default on purpose. A foreign broker's messages are
	// whatever that broker's owner decided, and a defaulted Double would have
	// the gateway decide for them -- then publish every string payload as a
	// null with quality bad and call the configuration valid.
	if m.Payload == MqttSettingsPayloadRawString {
		if m.Type != nil && *m.Type != MqttSettingsTypeString {
			return fmt.Errorf(
				"payload is raw_string but type is %q; raw_string takes the body as "+
					"a string and has no JSON type to convert from", *m.Type)
		}
		return nil
	}
	if m.Type == nil {
		return fmt.Errorf(
			"payload is %q but no type is given; the declared type is what a "+
				"message is checked against, so there is nothing to check without it",
			m.Payload)
	}
	return nil
}

// WordsFor is how many 16-bit registers a Modbus type occupies, or 0 for a
// type it does not know. The zero is load-bearing: validateModbus refuses it,
// so a type added to the schema and not added here is refused at
// configuration time rather than read as one register and returned as a
// plausible wrong number.
func WordsFor(t ModbusTagType) int {
	switch t {
	case ModbusTagTypeBool, ModbusTagTypeInt16, ModbusTagTypeUint16:
		return 1
	case ModbusTagTypeInt32, ModbusTagTypeUint32, ModbusTagTypeFloat32:
		return 2
	case ModbusTagTypeInt64, ModbusTagTypeUint64, ModbusTagTypeFloat64:
		return 4
	default:
		return 0
	}
}

func validateModbus(m ModbusTcpSettings) error {
	seen := make(map[string]struct{}, len(m.Tags))
	for _, t := range m.Tags {
		if _, dup := seen[t.Name]; dup {
			// Names become raw topics, so two tags sharing one would publish
			// to the same topic and the newer would look like a correction of
			// the older.
			return fmt.Errorf("two tags are both named %q", t.Name)
		}
		seen[t.Name] = struct{}{}

		bitArea := t.Area == ModbusTagAreaCoil || t.Area == ModbusTagAreaDiscreteInput
		isBool := t.Type == ModbusTagTypeBool
		if bitArea != isBool {
			return fmt.Errorf(
				"tag %s is %s of type %s: %s holds single bits and carries only bool, "+
					"while the register areas carry everything but bool",
				t.Name, t.Area, t.Type, t.Area)
		}

		words := WordsFor(t.Type)
		if words == 0 {
			return fmt.Errorf(
				"tag %s is of type %s, whose register width is not known here; "+
					"contracts.WordsFor needs a case for it", t.Name, t.Type)
		}

		// A multi-word read that runs off the end of the address space would
		// be a request the device answers with an exception, every poll,
		// forever. Better to refuse the configuration.
		if last := t.Address + words - 1; last > 65535 {
			return fmt.Errorf(
				"tag %s at address %d is a %s spanning %d registers, which runs past 65535",
				t.Name, t.Address, t.Type, words)
		}
	}
	return nil
}

// ValidateConfig runs ValidateSource over every source, and checks the things
// that are true of a configuration as a whole.
func ValidateConfig(c GatewayConfig) error {
	seen := make(map[string]struct{}, len(c.Sources))
	for _, s := range c.Sources {
		if _, dup := seen[s.SourceId]; dup {
			return fmt.Errorf("two sources are both named %q", s.SourceId)
		}
		seen[s.SourceId] = struct{}{}
		if err := ValidateSource(s); err != nil {
			return err
		}
	}
	return nil
}
