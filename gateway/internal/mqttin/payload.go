// Package mqttin collects from a foreign MQTT broker: someone else's device,
// gateway or IoT module that already publishes MQTT, subscribed to and
// republished into this platform's raw/ namespace.
//
// It is the only driver that does not talk to a device. What it talks to is
// another system's output, which means the message bodies are whatever that
// system's owner decided they are -- so every assumption about them is in the
// source's configuration, checked here, and a message that disagrees with it
// is published as a null with quality bad rather than converted into
// something plausible.
package mqttin

import (
	"encoding/json"
	"fmt"
	"strconv"
	"strings"
	"unicode/utf8"

	"uns/gateway/internal/contracts"
)

// Decode reads one message body per the source's payload rule and checks it
// against the declared type.
//
// It returns the value and the platform type name to publish it as. An error
// means the message cannot be published as the type the configuration
// declares: the caller publishes a null with quality bad, so the disagreement
// is visible in history rather than absent from it.
func Decode(body []byte, m *contracts.MqttSettings) (any, string, error) {
	if m.Payload == contracts.MqttSettingsPayloadRawString {
		// MQTT topic names are UTF-8 but payloads are bytes, and a payload
		// that is not valid UTF-8 is not a string. Publishing it as one would
		// put replacement characters in history and call them the reading.
		if !utf8.Valid(body) {
			return nil, string(contracts.MqttSettingsTypeString),
				fmt.Errorf("the body is not valid UTF-8, so it is not a string")
		}
		return string(body), string(contracts.MqttSettingsTypeString), nil
	}

	// The declared type is what makes a message checkable, so a source
	// reaching this point without one is a configuration that was never
	// validated. contracts.ValidateSource refuses it; this is the backstop.
	if m.Type == nil {
		return nil, "", fmt.Errorf("no type is declared for payload %q", m.Payload)
	}
	want := *m.Type
	name := string(want)

	// UseNumber, because the alternative is every integer arriving as a
	// float64: an Int64 counter above 2^53 would be published a few counts
	// away from what the broker said, with no error anywhere.
	dec := json.NewDecoder(strings.NewReader(string(body)))
	dec.UseNumber()
	var doc any
	if err := dec.Decode(&doc); err != nil {
		return nil, name, fmt.Errorf("the body is not JSON: %w", err)
	}
	// Trailing content means the body was not one JSON document, and taking
	// the first of several would publish part of a message as the whole.
	if dec.More() {
		return nil, name, fmt.Errorf("the body carries more than one JSON document")
	}

	value := doc
	if m.Payload == contracts.MqttSettingsPayloadJsonPointer {
		if m.Pointer == nil {
			return nil, name, fmt.Errorf("payload is json_pointer but no pointer is given")
		}
		var err error
		value, err = resolve(doc, *m.Pointer)
		if err != nil {
			return nil, name, err
		}
	}

	v, err := coerce(value, want)
	if err != nil {
		return nil, name, err
	}
	return v, name, nil
}

// coerce checks a JSON value against the declared type and returns it in the
// Go type the raw envelope writes exactly.
//
// Nothing is converted across JSON types. A `true` declared Double is a
// configuration that does not match its broker, and publishing it as 1 would
// hide that for as long as the tag exists.
func coerce(v any, want contracts.MqttSettingsType) (any, error) {
	switch want {
	case contracts.MqttSettingsTypeBoolean:
		b, ok := v.(bool)
		if !ok {
			return nil, typeMismatch(v, want)
		}
		return b, nil

	case contracts.MqttSettingsTypeString:
		s, ok := v.(string)
		if !ok {
			return nil, typeMismatch(v, want)
		}
		return s, nil

	case contracts.MqttSettingsTypeInt64:
		n, ok := v.(json.Number)
		if !ok {
			return nil, typeMismatch(v, want)
		}
		// ParseInt on the literal, not Float64 then truncate: the literal is
		// exact across the whole 64-bit range and a float64 is not. It also
		// refuses 1.5 and 1e3 outright, which is the point -- a broker
		// sending a fraction where a counter was declared is a disagreement,
		// not something to round.
		i, err := strconv.ParseInt(n.String(), 10, 64)
		if err != nil {
			return nil, fmt.Errorf("%s is not an Int64: %w", n.String(), err)
		}
		return i, nil

	case contracts.MqttSettingsTypeDouble:
		n, ok := v.(json.Number)
		if !ok {
			return nil, typeMismatch(v, want)
		}
		f, err := n.Float64()
		if err != nil {
			return nil, fmt.Errorf("%s is not a Double: %w", n.String(), err)
		}
		return f, nil
	}
	return nil, fmt.Errorf("unknown declared type %q", want)
}

func typeMismatch(v any, want contracts.MqttSettingsType) error {
	return fmt.Errorf("the message carries %s where %s was declared", jsonKind(v), want)
}

// jsonKind names what arrived, in JSON's own words rather than Go's, because
// the person reading the log wrote the message, not the gateway.
func jsonKind(v any) string {
	switch t := v.(type) {
	case nil:
		return "null"
	case bool:
		return "a boolean"
	case json.Number:
		return "the number " + t.String()
	case string:
		return "a string"
	case []any:
		return "an array"
	case map[string]any:
		return "an object"
	}
	return fmt.Sprintf("%T", v)
}

// resolve walks an RFC 6901 JSON pointer.
//
// Hand-written because the alternative is a dependency for forty lines, and
// because the error messages matter here: "no field foo" has to say where it
// got to, or the person has to guess which level of their payload moved.
func resolve(doc any, pointer string) (any, error) {
	if pointer == "" {
		return doc, nil
	}
	if !strings.HasPrefix(pointer, "/") {
		return nil, fmt.Errorf("pointer %q does not start with /", pointer)
	}

	here := doc
	walked := ""
	for _, raw := range strings.Split(pointer, "/")[1:] {
		// ~1 before ~0, per RFC 6901: the other order turns an escaped ~
		// followed by 1 into a /.
		token := strings.ReplaceAll(strings.ReplaceAll(raw, "~1", "/"), "~0", "~")
		walked += "/" + raw

		switch node := here.(type) {
		case map[string]any:
			next, ok := node[token]
			if !ok {
				return nil, fmt.Errorf("the message has no %s", walked)
			}
			here = next
		case []any:
			i, err := strconv.Atoi(token)
			if err != nil || i < 0 || i >= len(node) {
				return nil, fmt.Errorf(
					"%s: %q is not an index into an array of %d", walked, token, len(node))
			}
			here = node[i]
		default:
			return nil, fmt.Errorf("%s: %s has no fields", walked, jsonKind(here))
		}
	}
	return here, nil
}
