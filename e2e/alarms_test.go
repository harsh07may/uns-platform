//go:build e2e

package e2e

import (
	"context"
	"encoding/json"
	"fmt"
	"maps"
	"net/http"
	"sync"
	"testing"
	"time"
)

// notices is what was said about one tag, and how often.
type notices struct {
	mu   sync.Mutex
	said map[string]int // "<id> <state>"
}

func (n *notices) all() map[string]int {
	n.mu.Lock()
	defer n.mu.Unlock()
	return maps.Clone(n.said)
}

// TestAlarmsSurviveBeingAway stops the service that watches while a value goes
// over its limit and back a thousand times, and over it once more. The service
// is then killed while it reads what it missed. Every alarm has to be in the
// history once, with its own time, and only the one that is still on may be
// announced: the others were over long before anybody could have looked.
func TestAlarmsSurviveBeingAway(t *testing.T) {
	const flips = 1000
	run := time.Now().UnixNano()
	root := fmt.Sprintf("demo/alarms%d", run)
	topic := root + "/oven/state/temperature"
	ctx := context.Background()
	seedModel(t, modelSpec{
		Revision: fmt.Sprintf("alarms-%d", run), Root: root, TZ: "UTC",
		Attrs: []attrSpec{{ID: 1, Path: topic, RawTopic: fmt.Sprintf("raw/alarms%d/oven/t", run),
			Gateway: "test", Source: "oven", Kind: "real"}},
	})
	db := connectDB(t)
	auth := map[string]string{"Authorization": "Bearer " + controlToken}
	status, _, answer := consoleDo(t, "POST", "/v1/alarm-rules",
		fmt.Sprintf(`{"kind":"above","tag":%q,"limit_value":100,"severity":"critical"}`, topic), auth)
	if status != http.StatusCreated {
		t.Fatalf("make the rule: %d %s", status, answer)
	}
	var rule struct {
		ID int64 `json:"id"`
	}
	if err := json.Unmarshal([]byte(answer), &rule); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		consoleDo(t, "DELETE", fmt.Sprintf("/v1/alarm-rules/%d", rule.ID), "", auth)
		clearRetained(t, []string{topic})
		wipeStored(t, root+"/%")
		if _, err := connectDB(t).Exec(ctx, "DELETE FROM alarms WHERE subject = $1", topic); err != nil {
			t.Errorf("clear the alarms: %v", err)
		}
	})
	heard := &notices{said: map[string]int{}}
	subscribeJSON(t, "_alarm/notice", fmt.Sprintf("alarms-%d", run), func(_ string, payload []byte) {
		var n struct {
			ID      int64  `json:"id"`
			State   string `json:"state"`
			Subject string `json:"subject"`
		}
		if json.Unmarshal(payload, &n) == nil && n.Subject == topic {
			heard.mu.Lock()
			heard.said[fmt.Sprintf("%d %s", n.ID, n.State)]++
			heard.mu.Unlock()
		}
	})

	c := connect(t, "tester", fmt.Sprintf("alarms-pub-%d", run), true)
	seq := 0
	publish := func(value float64, at, read time.Time) {
		t.Helper()
		seq++
		const layout = "2006-01-02T15:04:05.000Z"
		payload := fmt.Sprintf(`{"value":%g,"quality":"good","ts":%q,"gw_ts":%q,"source":"raw/test/oven","model":"test","seq":%d}`,
			value, at.UTC().Format(layout), read.UTC().Format(layout), seq)
		if code := publishPayload(t, c, topic, []byte(payload), true); code >= 0x80 {
			t.Fatalf("publish: reason 0x%02x", code)
		}
	}
	count := func(where string) (n int) {
		t.Helper()
		if err := db.QueryRow(ctx, "SELECT count(*) FROM alarms WHERE subject = $1 AND "+where, topic).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}

	// The rule is known, and one alarm begins and ends while it is watching.
	// The clock of the device is behind, which says nothing about lateness.
	began := time.Now().Add(-time.Hour)
	publish(150, began.Add(-2*time.Second), time.Now())
	waitFor(t, 60*time.Second, "an alarm while it is watching", func() bool { return count("true") == 1 })
	publish(50, began.Add(-time.Second), time.Now())
	waitFor(t, 60*time.Second, "both notices", func() bool { return len(heard.all()) == 2 })

	compose(t, "stop", "alarms")
	t.Cleanup(func() { composeCmd("start", "alarms").Run() })
	for i := range flips {
		at := began.Add(time.Duration(i) * time.Second)
		over := at.Add(500 * time.Millisecond)
		publish(150, at, at)
		publish(50, over, over)
	}
	last := began.Add(flips * time.Second)
	publish(150, last, last)

	compose(t, "start", "alarms")
	waitFor(t, 60*time.Second, "it to begin catching up", func() bool { return count("late") > 0 })
	compose(t, "kill", "alarms")
	if n := count("late"); n > flips {
		t.Fatalf("it had caught up before it was killed, so this proves nothing: %d alarms", n)
	}
	compose(t, "start", "alarms")
	waitFor(t, 90*time.Second, "the alarm that is still on to be announced", func() bool { return len(heard.all()) >= 3 })

	if n := count("late"); n != flips+1 {
		t.Errorf("%d alarms in the history, want %d", n, flips+1)
	}
	if n := count("late AND ended_at IS NOT NULL AND ended_at - began_at = interval '500 ms'"); n != flips {
		t.Errorf("%d of them have their own times, want %d", n, flips)
	}
	var open int64
	var since time.Time
	if err := db.QueryRow(ctx, "SELECT id, began_at FROM alarms WHERE subject = $1 AND ended_at IS NULL", topic).Scan(&open, &since); err != nil {
		t.Fatalf("the one that is still on: %v", err)
	}
	if d := since.Sub(last).Abs(); d > time.Millisecond {
		t.Errorf("it is on since %v, want %v", since, last)
	}
	// Anything more it had to say would come with this.
	publish(50, time.Now(), time.Now())
	over := fmt.Sprintf("%d ended", open)
	waitFor(t, 60*time.Second, "the end to be announced", func() bool { return heard.all()[over] > 0 })
	said := heard.all()
	if len(said) != 4 || said[fmt.Sprintf("%d began", open)] == 0 {
		t.Errorf("announced %v, want the first alarm and number %d, each beginning and end", said, open)
	}
}
