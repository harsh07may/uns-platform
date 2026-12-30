package egress

import (
	"testing"

	"uns/gateway/internal/contracts"
)

const envelope = `{"value":9223372036854775807,"quality":"good","ts":"2026-12-29T10:00:00.123Z","source":"raw/edge/a/b","model":"line1-a","seq":7,"unit":"t"}`

func TestTheFormatsKeepEveryDigitAndTheQuality(t *testing.T) {
	const topic = "plant-1/hall/line1/press/state/tonnage"
	for _, c := range []struct{ name, payload, envelope, flat string }{
		{"the largest integer", envelope,
			`{"topic":"` + topic + `",` + envelope[1:],
			`{"path":"` + topic + `","value":9223372036854775807,"ts":"2026-12-29T10:00:00.123Z","quality":"good"}`},
		{"no value", `{"value":null,"quality":"bad","ts":"2026-12-29T10:00:00Z"}`,
			`{"topic":"` + topic + `","value":null,"quality":"bad","ts":"2026-12-29T10:00:00Z"}`,
			`{"path":"` + topic + `","value":null,"ts":"2026-12-29T10:00:00Z","quality":"bad"}`},
		{"a stale one", `{"value":0.1,"quality":"stale","ts":"2026-12-29T10:00:00Z"}`,
			`{"topic":"` + topic + `","value":0.1,"quality":"stale","ts":"2026-12-29T10:00:00Z"}`,
			`{"path":"` + topic + `","value":0.1,"ts":"2026-12-29T10:00:00Z","quality":"stale"}`},
	} {
		m := Message{Topic: topic, Payload: []byte(c.payload)}
		if got, err := WithTopic(m); err != nil || string(got) != c.envelope {
			t.Errorf("%s: envelope %s %v, want %s", c.name, got, err, c.envelope)
		}
		if got, err := Flat(m); err != nil || string(got) != c.flat {
			t.Errorf("%s: flat %s %v, want %s", c.name, got, err, c.flat)
		}
	}
}

func TestWhatIsNotOneOfOurMessagesIsNotSent(t *testing.T) {
	for _, payload := range []string{``, `7`, `[]`, `{"value":1`, `{"value":1}`, `{"quality":"good","ts":"2026-12-29T10:00:00Z"}`, `{"value":1,"quality":"good","ts":"yesterday"}`} {
		m := Message{Topic: "a/b", Payload: []byte(payload)}
		if got, err := WithTopic(m); err == nil {
			t.Errorf("%q became %s", payload, got)
		}
		if got, err := Flat(m); err == nil {
			t.Errorf("%q became %s", payload, got)
		}
	}
}

func TestWhichMessagesARouteCarries(t *testing.T) {
	const mqtt, webhook, postgres = contracts.DestinationKindMqtt, contracts.DestinationKindWebhook, contracts.DestinationKindPostgres
	value := func(topic string) Message { return Message{Topic: topic, Payload: []byte(envelope)} }
	for _, c := range []struct {
		name    string
		message Message
		filter  string
		kind    contracts.DestinationKind
		want    bool
	}{
		{"a value", value("plant-1/hall/press/state/tonnage"), "plant-1/hall/#", webhook, true},
		{"another part of the tree", value("plant-1/yard/press/state/tonnage"), "plant-1/hall/#", webhook, false},
		{"a longer name that begins the same", value("plant-1/hall2/x"), "plant-1/hall/#", webhook, false},
		{"exactly one tag", value("plant-1/hall/x"), "plant-1/hall/x", postgres, true},
		{"a tag below it", value("plant-1/hall/x/y"), "plant-1/hall/x", postgres, false},
		{"one level of anything", value("plant-1/hall/line1/speed"), "plant-1/+/line1/speed", mqtt, true},
		{"two levels where one is allowed", value("plant-1/hall/a/line1/speed"), "plant-1/+/line1/speed", mqtt, false},
		{"# takes the level above it too", value("plant-1/hall"), "plant-1/hall/#", mqtt, true},
		{"an event", value("plant-1/hall/line1/events/started"), "plant-1/#", mqtt, false},
		{"a machine called events", value("plant-1/hall/events/state/speed"), "plant-1/#", mqtt, true},
		{"a cleared topic, to a broker", Message{Topic: "plant-1/hall/x"}, "plant-1/#", mqtt, true},
		{"a cleared topic, to a webhook", Message{Topic: "plant-1/hall/x"}, "plant-1/#", webhook, false},
		{"a cleared topic, to a database", Message{Topic: "plant-1/hall/x"}, "plant-1/#", postgres, false},
	} {
		if got := carries(c.filter, c.kind, c.message); got != c.want {
			t.Errorf("%s: %v, want %v", c.name, got, c.want)
		}
	}
}
