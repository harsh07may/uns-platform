package egress

import (
	"bytes"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"uns/gateway/internal/contracts"
)

// Reading is one of our messages taken apart. The value stays as it was
// written, so an integer keeps every digit.
type Reading struct {
	Value   json.RawMessage `json:"value"`
	Quality string          `json:"quality"`
	Ts      time.Time       `json:"ts"`
	Seq     int64           `json:"seq"`
	Unit    *string         `json:"unit"`
}

var errNotOurs = errors.New("this is not a message of the tree")

// Read takes a message apart.
func Read(m Message) (Reading, error) {
	var r Reading
	if err := json.Unmarshal(m.Payload, &r); err != nil {
		return r, errNotOurs
	}
	if r.Value == nil || r.Quality == "" || r.Ts.IsZero() {
		return r, errNotOurs
	}
	return r, nil
}

// WithTopic is our message with its topic in it, for a destination that has no
// other place for one.
func WithTopic(m Message) ([]byte, error) {
	if _, err := Read(m); err != nil {
		return nil, err
	}
	topic, err := json.Marshal(m.Topic)
	if err != nil {
		return nil, err
	}
	// Put in front of what is there rather than decoded and written again,
	// which could round a number.
	rest := bytes.TrimPrefix(bytes.TrimSpace(m.Payload), []byte("{"))
	return append(append([]byte(`{"topic":`), topic...), append([]byte(","), rest...)...), nil
}

// Flat is a message as path, value, time and quality.
func Flat(m Message) ([]byte, error) {
	r, err := Read(m)
	if err != nil {
		return nil, err
	}
	return json.Marshal(struct {
		Path    string          `json:"path"`
		Value   json.RawMessage `json:"value"`
		Ts      time.Time       `json:"ts"`
		Quality string          `json:"quality"`
	}{m.Topic, r.Value, r.Ts, r.Quality})
}

// takes says whether a route wants a message.
func takes(r contracts.Route, kind contracts.DestinationKind, m Message) bool {
	if ofAlarms(r) {
		return notifies(r, m)
	}
	return carries(r.Filter, kind, m)
}

// carries says whether a route with this filter, to this kind of destination,
// takes the message.
//
// Events stay here: an engine restart can lose one
// (docs/decisions/0004-events-are-not-replayed.md), and a route promises to
// lose nothing. A cleared topic means something to another broker, which
// clears its own, and nothing to the other kinds.
func carries(filter string, kind contracts.DestinationKind, m Message) bool {
	if len(m.Payload) == 0 && kind != contracts.DestinationKindMqtt {
		return false
	}
	return matches(filter, m.Topic) && !isEvent(m.Topic)
}

// isEvent: the engine publishes events on <line>/events/<name>.
func isEvent(topic string) bool {
	parent := topic[:max(strings.LastIndexByte(topic, '/'), 0)]
	return strings.HasSuffix(parent, "/events")
}

// matches is the MQTT rule for topic filters.
func matches(filter, topic string) bool {
	f, t := strings.Split(filter, "/"), strings.Split(topic, "/")
	for i, level := range f {
		if level == "#" {
			return true
		}
		if i >= len(t) || (level != "+" && level != t[i]) {
			return false
		}
		// "a/#" is about "a" as well.
		if i == len(t)-1 && i == len(f)-2 && f[i+1] == "#" {
			return true
		}
	}
	return len(f) == len(t)
}
