package egress

import (
	"errors"
	"fmt"
	"strings"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/mqtt"
)

func notice(id int, state, severity, message, value string) Message {
	ended := ""
	if state == "ended" {
		ended = `"ended_at":"2026-12-29T10:07:30Z",`
	}
	return Message{Topic: AlarmTopic, Payload: fmt.Appendf(nil,
		`{"id":%d,"state":%q,"site":"plant-1","about":"tag","subject":"plant-1/oven/state/t","severity":%q,`+
			`"message":%q,"value":%s,"unit":"°C","began_at":"2026-12-29T10:02:00Z",%s"late":false}`,
		id, state, severity, message, value, ended)}
}

func TestWhoIsToldOfWhat(t *testing.T) {
	route := func(least contracts.RouteLeastSeverity, beganOnly bool) contracts.Route {
		return contracts.Route{Carries: contracts.RouteCarriesAlarms, Filter: AlarmTopic, LeastSeverity: least, BeganOnly: beganOnly}
	}
	all := []Message{
		notice(1, "began", "info", "a", "1"), notice(2, "began", "warning", "b", "1"),
		notice(3, "began", "critical", "c", "1"), notice(3, "ended", "critical", "c", "1"),
		{Topic: "plant-1/oven/state/t", Payload: []byte(envelope)}, {Topic: AlarmTopic, Payload: []byte("{}")},
	}
	for want, r := range map[string]contracts.Route{
		"1 1 1 1 0 0": route("info", false),
		"0 1 1 0 0 0": route("warning", true),
		"0 0 1 1 0 0": route("critical", false),
		"0 0 0 0 1 0": {Filter: "plant-1/#"},
	} {
		var got []string
		for _, m := range all {
			taken := 0
			if takes(r, contracts.DestinationKindWebhook, m) {
				taken = 1
			}
			got = append(got, fmt.Sprint(taken))
		}
		if strings.Join(got, " ") != want {
			t.Errorf("%+v takes %v, want %s", r, got, want)
		}
	}
}

func TestANoticeInWords(t *testing.T) {
	for want, m := range map[string]Message{
		"CRITICAL · oven temperature is above 80 (82.4 °C) · since 29 Dec 10:02 UTC": notice(1, "began", "critical", "oven\r\ntemperature is above 80", "82.4"),
		"OVER · oven temperature is above 80 · after 5 min":                          notice(1, "ended", "critical", "oven temperature is above 80", "82.4"),
	} {
		n, err := ReadNotice(m)
		if err != nil || n.String() != want {
			t.Errorf("%q (%v), want %q", n, err, want)
		}
	}
}

// What a person typed for a machine must not call a whole channel, and a flood
// must not make a message that the service refuses.
func TestChatMessagesPingNobodyAndStayShort(t *testing.T) {
	batch := []Message{notice(1, "began", "critical", "<!channel> & [x](http://evil)", "1")}
	for i := range 200 {
		batch = append(batch, notice(2+i, "began", "warning", strings.Repeat("é", 200), "1"))
	}
	notices, err := ReadNotices(batch)
	if err != nil {
		t.Fatal(err)
	}
	slack, err := Slack(notices)
	if err != nil || strings.Contains(string(slack), "<!") || !strings.Contains(string(slack), "&lt;!channel&gt; &amp;") {
		t.Errorf("%v: %.200s", err, slack)
	}
	teams, err := Teams(notices)
	if err != nil || strings.Contains(string(teams), "TextBlock\"") != strings.Contains(string(teams), "RichTextBlock\"") {
		t.Errorf("%v: %.300s", err, teams)
	}
	for name, body := range map[string][]byte{"slack": slack, "teams": teams} {
		if len(body) > 28<<10 || !strings.Contains(string(body), " more") {
			t.Errorf("%s: %d bytes, and whether it says how many are left out: %v", name, len(body), strings.Contains(string(body), " more"))
		}
	}
	if _, err := ReadNotices([]Message{{Topic: AlarmTopic, Payload: []byte("[]")}}); !errors.As(err, &Refused{}) {
		t.Errorf("rubbish: %v", err)
	}
}

// A new route for alarms is not told of what everybody knows, and one for
// values still gets the current ones.
func TestARouteForAlarmsStartsWithNothing(t *testing.T) {
	p := newPlant(t, t.TempDir())
	c := routes(1, line{key: "r1", dest: "chat"})
	c.Routes[0].Carries, c.Routes[0].Filter = contracts.RouteCarriesAlarms, AlarmTopic
	p.apply(c)
	p.start(false)
	p.subscribed("without")

	stored := make(chan struct{})
	m := notice(7, "began", "critical", "hot", "1")
	p.deliver("plant-1/a", false, p.current(), nil)
	p.Take(mqtt.Delivery{Topic: m.Topic, Payload: m.Payload, Subscription: p.current(), Ack: func() { close(stored) }})
	<-stored
	eventually(t, "told", func() bool { return len(p.at("chat").received()) == 1 })
	if got := p.at("chat").received(); got[0] != AlarmTopic {
		t.Errorf("it got %v", got)
	}
}

func TestADestinationThatSaysWhenIsAskedThen(t *testing.T) {
	to := &other{}
	calls := 0
	to.set(func([]string) error {
		if calls++; calls == 1 {
			return Later{Err: errors.New("it answered 429"), After: 150 * time.Millisecond}
		}
		return nil
	})
	r := open(t, queueOf(t), settingsOf(1, 0), to)
	if err := r.Put([]Message{notice(1, "began", "critical", "hot", "1")}); err != nil {
		t.Fatal(err)
	}
	eventually(t, "sent again", func() bool { _, at := to.tries(); return len(at) == 2 })
	if _, at := to.tries(); at[1].Sub(at[0]) < 150*time.Millisecond {
		t.Errorf("asked again after %s", at[1].Sub(at[0]))
	}
}
