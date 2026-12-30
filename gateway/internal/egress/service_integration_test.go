//go:build integration

package egress

import (
	"context"
	"fmt"
	"path/filepath"
	"slices"
	"testing"
	"time"

	"uns/gateway/mqtt"
)

const certs = "../../../deploy/certs/out"

func options(id string) mqtt.Options {
	return mqtt.Options{URL: "mqtts://localhost:8883", ClientID: id, CAFile: filepath.Join(certs, "ca.crt"),
		CertFile: filepath.Join(certs, "tester.crt"), KeyFile: filepath.Join(certs, "tester.key"), WaitFor: 30 * time.Second}
}

// live is the service following the test stack's broker, below a site of the
// test's own.
func (p *plant) live(site, clientID string) (stop func()) {
	p.t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	o := options(clientID)
	o.Session = p.Service.Session()
	client, err := mqtt.Connect(ctx, o)
	if err != nil {
		p.t.Fatalf("connect (run `make stack-up`): %v", err)
	}
	done := make(chan struct{})
	go func() { p.Service.Run(ctx, Tree{Client: client, Site: site}); close(done) }()
	return func() {
		cancel()
		<-done
		out, end := context.WithTimeout(context.Background(), 2*time.Second)
		defer end()
		_ = client.Disconnect(out)
		p.Service.Close()
	}
}

func TestWithARealBroker(t *testing.T) {
	site := fmt.Sprintf("egress-test-%d", time.Now().UnixNano())
	id := site + "-tree"
	device, err := mqtt.Connect(context.Background(), options(site+"-device"))
	if err != nil {
		t.Fatalf("connect (run `make stack-up`): %v", err)
	}
	defer device.Disconnect(context.Background())
	publish := func(tag, payload string) {
		t.Helper()
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		if err := device.Publish(ctx, site+"/"+tag, []byte(payload), true); err != nil {
			t.Fatal(err)
		}
	}
	defer func() {
		for _, tag := range []string{"a", "b", "c"} {
			publish(tag, "")
		}
	}()
	full := func(tags ...string) (out []string) {
		for _, tag := range tags {
			out = append(out, site+"/"+tag)
		}
		return out
	}
	set := func(o *other) []string { got := o.received(); slices.Sort(got); return slices.Compact(got) }

	// since waits for what a route gets after a restart. The last message before
	// it may come again: acknowledgements leave every 50 ms, and the restart can
	// be quicker.
	since := func(o *other, last string, want ...string) {
		t.Helper()
		var got []string
		eventually(t, fmt.Sprintf("%v", want), func() bool {
			got = o.received()
			for len(got) > 0 && got[0] == site+"/"+last {
				got = got[1:]
			}
			return len(got) >= len(want)
		})
		time.Sleep(50 * time.Millisecond)
		if n := len(o.received()) - len(got); !slices.Equal(got, full(want...)) || n > 1 {
			t.Fatalf("received %v, want %v", o.received(), want)
		}
	}

	publish("a", envelope)
	publish("b", envelope)
	dir := t.TempDir()
	one := line{"r1", "d1", site + "/#", false}
	p := newPlant(t, dir)
	p.apply(routes(1, one))
	stop := p.live(site, id)

	// A new route begins with what is there, and then gets each change.
	eventually(t, "the current values", func() bool { return slices.Equal(set(p.at("d1")), full("a", "b")) })
	publish("c", envelope)
	eventually(t, "a change", func() bool { return slices.Equal(set(p.at("d1")), full("a", "b", "c")) })
	before := len(p.at("d1").received())
	if before != 3 {
		t.Errorf("r1 got %v", p.at("d1").received())
	}

	// Another one does, and the first gets none of it again.
	p.apply(routes(2, one, line{"r2", "d2", site + "/#", false}))
	eventually(t, "the second route's current values", func() bool { return slices.Equal(set(p.at("d2")), full("a", "b", "c")) })
	if got := p.at("d1").received(); len(got) != before {
		t.Errorf("r1 got its current values again: %v", got[before:])
	}

	// A change for each, so both are past their current values. Then away.
	publish("a", envelope)
	eventually(t, "the change", func() bool { return len(p.at("d1").received()) == before+1 && len(p.at("d2").received()) == 4 })
	stop()
	publish("b", envelope)
	publish("b", envelope)

	// Back: what was published in between, and nothing else.
	p = newPlant(t, dir)
	p.apply(routes(2, one, line{"r2", "d2", site + "/#", false}))
	stop = p.live(site, id)
	since(p.at("d1"), "a", "b", "b")
	since(p.at("d2"), "a", "b", "b")

	// Not stored means not acknowledged, so the broker sends it again.
	p.Service.mu.Lock()
	p.Service.put = func(*Route, []Message) error { return fmt.Errorf("no space left on device") }
	p.Service.mu.Unlock()
	publish("c", envelope)
	time.Sleep(200 * time.Millisecond)
	stop()
	p = newPlant(t, dir)
	p.apply(routes(2, one, line{"r2", "d2", site + "/#", false}))
	stop = p.live(site, id)
	since(p.at("d1"), "b", "c")
	stop()

	// The session is gone, as after seven days or a new broker: everybody gets
	// the current values, which is all there is.
	o := options(id)
	o.Session = &mqtt.Session{InFlight: 1, Deliver: func(mqtt.Delivery) {}, Up: func(bool) {}} // ends with its connection
	gone, err := mqtt.Connect(context.Background(), o)
	if err != nil {
		t.Fatal(err)
	}
	_ = gone.Disconnect(context.Background())
	p = newPlant(t, dir)
	p.apply(routes(2, one, line{"r2", "d2", site + "/#", false}))
	stop = p.live(site, id)
	defer stop()
	eventually(t, "current values for the first", func() bool { return slices.Equal(set(p.at("d1")), full("a", "b", "c")) })
	eventually(t, "and the second", func() bool { return slices.Equal(set(p.at("d2")), full("a", "b", "c")) })
}
