package egress

import (
	"context"
	"errors"
	"fmt"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
)

// other is a system we send to, as the test wants it to behave.
type other struct {
	mu       sync.Mutex
	got      []string
	attempts [][]string
	at       []time.Time
	// answer is asked about every batch before it is taken.
	answer func(batch []string) error
}

func (o *other) Send(_ context.Context, batch []Message) error {
	o.mu.Lock()
	defer o.mu.Unlock()
	topics := make([]string, len(batch))
	for i, m := range batch {
		topics[i] = m.Topic
	}
	o.attempts = append(o.attempts, topics)
	o.at = append(o.at, time.Now())
	if o.answer != nil {
		if err := o.answer(topics); err != nil {
			return err
		}
	}
	o.got = append(o.got, topics...)
	return nil
}
func (o *other) Check(context.Context) error { return nil }
func (o *other) Close()                      {}

func (o *other) set(answer func([]string) error) {
	o.mu.Lock()
	defer o.mu.Unlock()
	o.answer = answer
}

func (o *other) received() []string {
	o.mu.Lock()
	defer o.mu.Unlock()
	return slices.Clone(o.got)
}

func (o *other) tries() ([][]string, []time.Time) {
	o.mu.Lock()
	defer o.mu.Unlock()
	return slices.Clone(o.attempts), slices.Clone(o.at)
}

var errDown = errors.New("connection refused")

func down([]string) error { return errDown }

// refusing says no to the named messages and to any batch with one in it.
func refusing(bad ...string) func([]string) error {
	return func(batch []string) error {
		for _, t := range batch {
			if slices.Contains(bad, t) {
				return Refused{fmt.Errorf("%s is no good", t)}
			}
		}
		return nil
	}
}

func settingsOf(batch int, interval time.Duration) contracts.Route {
	return contracts.Route{Key: "r1", Destination: "d1", Filter: "plant-1/#", Format: contracts.RouteFormatEnvelope,
		BatchSize: batch, IntervalMs: int(interval.Milliseconds()), Enabled: true}
}

// quick makes the waits between attempts short enough for a test.
func quick(r *Route) { r.firstWait, r.longestWait = 5*time.Millisecond, 20*time.Millisecond }

func open(t *testing.T, path string, c contracts.Route, to Destination) *Route {
	t.Helper()
	r, err := OpenRoute(path, c, to)
	if err != nil {
		t.Fatal(err)
	}
	quick(r)
	r.Start()
	t.Cleanup(r.Close)
	return r
}

func queueOf(t *testing.T) string { return filepath.Join(t.TempDir(), "r1.db") }

func names(from, to int) []string {
	var out []string
	for i := from; i <= to; i++ {
		out = append(out, fmt.Sprintf("m%03d", i))
	}
	return out
}

func put(t *testing.T, r *Route, topics ...string) {
	t.Helper()
	batch := make([]Message, len(topics))
	for i, topic := range topics {
		batch[i] = Message{Topic: topic, Payload: []byte(`{}`)}
	}
	if err := r.Put(batch); err != nil {
		t.Fatal(err)
	}
}

func eventually(t *testing.T, what string, true_ func() bool) {
	t.Helper()
	for deadline := time.Now().Add(5 * time.Second); !true_(); time.Sleep(2 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatalf("never happened: %s", what)
		}
	}
}

func arrives(t *testing.T, o *other, want []string) {
	t.Helper()
	eventually(t, fmt.Sprintf("%d messages arrive", len(want)), func() bool { return len(o.received()) >= len(want) })
	time.Sleep(30 * time.Millisecond) // long enough for one too many
	if got := o.received(); !slices.Equal(got, want) {
		t.Fatalf("received %v, want %v", got, want)
	}
}

func TestADownDestinationLosesNothingAndKeepsOrder(t *testing.T) {
	o := &other{answer: down}
	r := open(t, queueOf(t), settingsOf(10, 0), o)
	put(t, r, names(1, 25)...)
	eventually(t, "it is said to be failing", func() bool {
		h := r.Health()
		return h.FailingSince != nil && h.Error != nil && *h.Error == errDown.Error()
	})
	if h := r.Health(); h.Waiting != 25 || h.SetAside != 0 || h.Dropped != 0 || h.Oldest == nil {
		t.Errorf("health while down: %+v", h)
	}
	since := *r.Health().FailingSince
	tries, _ := o.tries()
	eventually(t, "it is tried again", func() bool { now, _ := o.tries(); return len(now) > len(tries)+1 })
	if got := *r.Health().FailingSince; !got.Equal(since) {
		t.Errorf("failing since moved from %v to %v with a second failure", since, got)
	}
	o.set(nil)
	arrives(t, o, names(1, 25))
	if h := r.Health(); h.Waiting != 0 || h.FailingSince != nil || h.Error != nil || h.Oldest != nil || h.DeliveredAt == nil {
		t.Errorf("health once everything arrived: %+v", h)
	}
}

func TestTheWaitsBetweenAttemptsGrowToALimit(t *testing.T) {
	o := &other{answer: down}
	r, err := OpenRoute(queueOf(t), settingsOf(1, 0), o)
	if err != nil {
		t.Fatal(err)
	}
	r.firstWait, r.longestWait = 20*time.Millisecond, 80*time.Millisecond
	r.Start()
	t.Cleanup(r.Close)
	put(t, r, "a")
	eventually(t, "six attempts", func() bool { tries, _ := o.tries(); return len(tries) >= 6 })
	_, at := o.tries()
	for i, want := range []time.Duration{20, 40, 80, 80, 80} {
		want *= time.Millisecond
		// Only a lower bound: a busy machine can always be later.
		if got := at[i+1].Sub(at[i]); got < want {
			t.Errorf("wait %d was %v, want at least %v", i+1, got, want)
		}
	}
}

func TestWaitingMessagesAndCountsSurviveARestart(t *testing.T) {
	path := queueOf(t)
	first := &other{answer: refusing("m002")}
	r := open(t, path, settingsOf(10, 0), first)
	put(t, r, names(1, 3)...)
	arrives(t, first, []string{"m001", "m003"})
	first.set(down)
	put(t, r, names(4, 9)...)
	eventually(t, "it fails", func() bool { return r.Health().FailingSince != nil })
	r.Close()

	second := &other{answer: down}
	again := open(t, path, settingsOf(10, 0), second)
	if again.Health().DeliveredAt == nil {
		t.Error("it says that nothing was ever sent")
	}
	second.set(nil)
	arrives(t, second, names(4, 9))
	if h := again.Health(); h.SetAside != 1 || h.Waiting != 0 {
		t.Errorf("after a restart: %+v", h)
	}
}

func TestOneRefusedMessageIsSetAsideAndTheRestArrive(t *testing.T) {
	o := &other{answer: refusing("m037")}
	r := open(t, queueOf(t), settingsOf(100, time.Hour), o)
	put(t, r, names(1, 100)...)
	want := slices.DeleteFunc(names(1, 100), func(s string) bool { return s == "m037" })
	arrives(t, o, want)
	if h := r.Health(); h.SetAside != 1 || h.Waiting != 0 || h.FailingSince != nil {
		t.Errorf("health: %+v", h)
	}
	if tries, _ := o.tries(); len(tries) > 18 {
		t.Errorf("it took %d attempts to find one in a hundred", len(tries))
	}
}

// Review Focus 2: a webhook with a wrong path answers 400 to everything.
func TestADestinationThatRefusesEverythingLosesNothing(t *testing.T) {
	o := &other{answer: func([]string) error { return Refused{errors.New("400 no such hook")} }}
	r := open(t, queueOf(t), settingsOf(10, 0), o)
	put(t, r, names(1, 30)...)
	eventually(t, "it is said to be failing", func() bool { return r.Health().FailingSince != nil })
	tries, _ := o.tries()
	eventually(t, "it is tried again", func() bool { now, _ := o.tries(); return len(now) > len(tries)+20 })
	if h := r.Health(); h.SetAside != 0 || h.Waiting != 30 || h.Error == nil || *h.Error != "400 no such hook" {
		t.Errorf("health while refused: %+v", h)
	}
	o.set(nil)
	eventually(t, "nothing waits", func() bool { return r.Health().Waiting == 0 })
	if got := lastTimes(o.received()); !slices.Equal(got, names(1, 30)) {
		t.Errorf("received %v", got)
	}
}

// Text at the head of the queue, and a destination that takes only numbers.
func TestManyRefusedMessagesInARowDoNotBlockTheRest(t *testing.T) {
	for _, batch := range []int{1, 10, 100} {
		t.Run(fmt.Sprint(batch), func(t *testing.T) {
			t.Parallel()
			o := &other{answer: refusing(names(1, 25)...)}
			r := open(t, queueOf(t), settingsOf(batch, 0), o)
			put(t, r, names(1, 60)...)
			eventually(t, "nothing waits", func() bool { return r.Health().Waiting == 0 })
			if got, h := lastTimes(o.received()), r.Health(); h.SetAside != 25 || !slices.Equal(got, names(26, 60)) {
				t.Errorf("received %v, health %+v", got, h)
			}
		})
	}
}

// lastTimes is what was received, by when each came for the last time. That is
// the order that counts, because the last one is the one that stays.
func lastTimes(got []string) []string {
	var out []string
	for i, m := range got {
		if !slices.Contains(got[i+1:], m) {
			out = append(out, m)
		}
	}
	return out
}

// Whoever runs the other end puts it right at some moment, and that moment can
// be in the middle of an attempt: what was refused just before is not bad.
func TestADestinationPutRightInTheMiddleOfAnAttemptLosesNothing(t *testing.T) {
	for wrong := 1; wrong <= 25; wrong++ {
		t.Run(fmt.Sprint(wrong), func(t *testing.T) {
			t.Parallel()
			asked := 0
			o := &other{answer: func([]string) error {
				if asked++; asked <= wrong {
					return Refused{errors.New("400")}
				}
				return nil
			}}
			r := open(t, queueOf(t), settingsOf(10, 0), o)
			put(t, r, names(1, 12)...)
			eventually(t, "nothing waits", func() bool { return r.Health().Waiting == 0 })
			got := lastTimes(o.received())
			if h := r.Health(); h.SetAside != 0 || !slices.Equal(got, names(1, 12)) {
				t.Errorf("received %v, health %+v", got, h)
			}
		})
	}
}

func TestABatchSizeOfOneGetsPastARefusedMessage(t *testing.T) {
	o := &other{answer: refusing("m001")}
	r := open(t, queueOf(t), settingsOf(1, 0), o)
	put(t, r, "m001")
	eventually(t, "a lone one is kept", func() bool { h := r.Health(); return h.FailingSince != nil && h.Waiting == 1 })
	if h := r.Health(); h.SetAside != 0 {
		t.Fatalf("set aside with nothing to compare it with: %+v", h)
	}
	put(t, r, "m002", "m003")
	arrives(t, o, []string{"m002", "m003"})
	if h := r.Health(); h.SetAside != 1 || h.Waiting != 0 || h.FailingSince != nil {
		t.Errorf("health: %+v", h)
	}
	tries, _ := o.tries()
	for _, batch := range tries {
		if len(batch) != 1 {
			t.Fatalf("a batch size of one sent %v", batch)
		}
	}
}

func TestTheIntervalSendsAPartFullBatch(t *testing.T) {
	o := &other{}
	const interval = 150 * time.Millisecond
	r := open(t, queueOf(t), settingsOf(3, interval), o)
	started := time.Now()
	put(t, r, "a", "b")
	arrives(t, o, []string{"a", "b"})
	_, at := o.tries()
	if waited := at[0].Sub(started); waited < interval-5*time.Millisecond {
		t.Errorf("a part-full batch went after %v, want %v", waited, interval)
	}
	started = time.Now()
	put(t, r, "c", "d", "e")
	eventually(t, "the full batch", func() bool { return len(o.received()) == 5 })
	if _, at := o.tries(); at[1].Sub(started) >= interval {
		t.Errorf("a full batch waited for the interval")
	}
}

func TestAnOffRouteKeepsWhatWaits(t *testing.T) {
	path, o := queueOf(t), &other{answer: down}
	r := open(t, path, settingsOf(10, 0), o)
	put(t, r, names(1, 5)...)
	eventually(t, "it fails", func() bool { return r.Health().FailingSince != nil })
	r.Close()

	off := settingsOf(10, 0)
	off.Enabled = false
	o.set(nil)
	r = open(t, path, off, o)
	time.Sleep(50 * time.Millisecond)
	if got, h := o.received(), r.Health(); len(got) != 0 || h.Waiting != 5 || h.FailingSince != nil {
		t.Fatalf("an off route sent %v, health %+v", got, h)
	}
	r.Close()
	open(t, path, settingsOf(10, 0), o)
	arrives(t, o, names(1, 5))
}

// A destination that never answers holds up its own route for the time limit
// and then counts as a failure. Closing does not wait for it.
func TestClosingDoesNotWaitForADestinationThatHangs(t *testing.T) {
	r, err := OpenRoute(queueOf(t), settingsOf(1, 0), hangs{})
	if err != nil {
		t.Fatal(err)
	}
	r.Start()
	put(t, r, "a")
	time.Sleep(20 * time.Millisecond)
	started := time.Now()
	r.Close()
	if took := time.Since(started); took > time.Second {
		t.Errorf("closing took %v", took)
	}
}

type hangs struct{}

func (hangs) Send(ctx context.Context, _ []Message) error { <-ctx.Done(); return ctx.Err() }
func (hangs) Check(context.Context) error                 { return nil }
func (hangs) Close()                                      {}

func TestALongReasonIsCut(t *testing.T) {
	long := make([]rune, 5000)
	for i := range long {
		long[i] = 'é'
	}
	o := &other{answer: func([]string) error { return errors.New("two\n\tlines " + string(long)) }}
	r := open(t, queueOf(t), settingsOf(1, 0), o)
	put(t, r, "a")
	eventually(t, "it fails", func() bool { return r.Health().Error != nil })
	got := *r.Health().Error
	if n := len([]rune(got)); n != 300 {
		t.Errorf("the reason has %d characters, and its schema allows 300", n)
	}
	if !strings.HasPrefix(got, "two lines é") {
		t.Errorf("not on one line: %q", got[:20])
	}
}
