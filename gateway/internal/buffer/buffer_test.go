package buffer

import (
	"fmt"
	"path/filepath"
	"testing"
	"time"
)

func open(t *testing.T, path string, maxBytes int64) *Buffer {
	t.Helper()
	b, err := Open(path, maxBytes)
	if err != nil {
		t.Fatalf("Open(%s): %v", path, err)
	}
	t.Cleanup(func() { _ = b.Close() })
	return b
}

// noCap is large enough that the cap never trips in tests that are not about
// the cap.
const noCap = int64(64 << 20)

func item(sourceID, topic string) Item {
	return Item{
		SourceID: sourceID,
		Topic:    topic,
		Enqueued: time.Now().UTC(),
		// Zero-padded so every message is the same size whatever the seq.
		// The cap tests compute how many messages fit from one measured
		// message, and a payload that grew a byte at seq 10 would skew that.
		Encode: func(seq uint64) ([]byte, error) {
			return []byte(fmt.Sprintf(`{"seq":%06d}`, seq)), nil
		},
	}
}

// seqOf reads back the seq that Append encoded into a message's payload.
func seqOf(t *testing.T, m Message) uint64 {
	t.Helper()
	var seq uint64
	if _, err := fmt.Sscanf(string(m.Payload), `{"seq":%d}`, &seq); err != nil {
		t.Fatalf("payload %q: %v", m.Payload, err)
	}
	return seq
}

func peekAll(t *testing.T, b *Buffer, n int) []Message {
	t.Helper()
	msgs, err := b.Peek(0, n)
	if err != nil {
		t.Fatalf("Peek: %v", err)
	}
	return msgs
}

// Sequence numbers are per source and part of the dedup key, so two sources
// must number independently.
func TestAppendAssignsSeqPerSource(t *testing.T) {
	b := open(t, filepath.Join(t.TempDir(), "buffer.db"), noCap)

	if err := b.Append([]Item{
		item("a", "raw/gw1/a/x"),
		item("a", "raw/gw1/a/x"),
		item("b", "raw/gw1/b/y"),
	}); err != nil {
		t.Fatalf("Append: %v", err)
	}

	msgs := peekAll(t, b, 10)
	if len(msgs) != 3 {
		t.Fatalf("peeked %d messages, want 3", len(msgs))
	}
	want := []uint64{1, 2, 1}
	for i, m := range msgs {
		if got := seqOf(t, m); got != want[i] {
			t.Errorf("message %d has seq %d, want %d", i, got, want[i])
		}
	}
}

func TestPeekReturnsKeyOrder(t *testing.T) {
	b := open(t, filepath.Join(t.TempDir(), "buffer.db"), noCap)

	for i := 0; i < 5; i++ {
		if err := b.Append([]Item{item("a", fmt.Sprintf("raw/gw1/a/t%d", i))}); err != nil {
			t.Fatalf("Append %d: %v", i, err)
		}
	}

	msgs := peekAll(t, b, 10)
	if len(msgs) != 5 {
		t.Fatalf("peeked %d, want 5", len(msgs))
	}
	for i, m := range msgs {
		if i > 0 && m.Key <= msgs[i-1].Key {
			t.Errorf("key %d at index %d is not greater than %d", m.Key, i, msgs[i-1].Key)
		}
		if want := fmt.Sprintf("raw/gw1/a/t%d", i); m.Topic != want {
			t.Errorf("index %d has topic %q, want %q", i, m.Topic, want)
		}
	}
}

// Peek with `after` is how the publisher resumes: it must return only what
// comes later, so a reconnect does not republish what was already acked.
func TestPeekAfterSkipsEarlierKeys(t *testing.T) {
	b := open(t, filepath.Join(t.TempDir(), "buffer.db"), noCap)
	for i := 0; i < 5; i++ {
		if err := b.Append([]Item{item("a", fmt.Sprintf("raw/gw1/a/t%d", i))}); err != nil {
			t.Fatalf("Append: %v", err)
		}
	}
	all := peekAll(t, b, 10)

	got, err := b.Peek(all[1].Key, 10)
	if err != nil {
		t.Fatalf("Peek: %v", err)
	}
	if len(got) != 3 {
		t.Fatalf("peeked %d after key %d, want 3", len(got), all[1].Key)
	}
	if got[0].Key != all[2].Key {
		t.Errorf("first key after %d is %d, want %d", all[1].Key, got[0].Key, all[2].Key)
	}
}

func TestPeekRespectsLimit(t *testing.T) {
	b := open(t, filepath.Join(t.TempDir(), "buffer.db"), noCap)
	for i := 0; i < 10; i++ {
		if err := b.Append([]Item{item("a", "raw/gw1/a/x")}); err != nil {
			t.Fatalf("Append: %v", err)
		}
	}

	if got := peekAll(t, b, 4); len(got) != 4 {
		t.Errorf("peeked %d with a limit of 4", len(got))
	}
}

func TestAckRemoves(t *testing.T) {
	b := open(t, filepath.Join(t.TempDir(), "buffer.db"), noCap)
	for i := 0; i < 5; i++ {
		if err := b.Append([]Item{item("a", "raw/gw1/a/x")}); err != nil {
			t.Fatalf("Append: %v", err)
		}
	}
	all := peekAll(t, b, 10)
	if got := b.Stats().Depth; got != 5 {
		t.Fatalf("depth %d before ack, want 5", got)
	}

	if err := b.Ack([]uint64{all[0].Key, all[1].Key}); err != nil {
		t.Fatalf("Ack: %v", err)
	}

	if got := b.Stats().Depth; got != 3 {
		t.Errorf("depth %d after acking 2 of 5, want 3", got)
	}
	left := peekAll(t, b, 10)
	if len(left) != 3 {
		t.Fatalf("peeked %d after ack, want 3", len(left))
	}
	for _, m := range left {
		if m.Key == all[0].Key || m.Key == all[1].Key {
			t.Errorf("key %d was acked but still peeks", m.Key)
		}
	}
}

// A gateway killed mid-publish must keep numbering where it left off. A seq
// that restarted at 1 would make the historian's dedup key collide with rows
// it already has, and new data would be dropped as a duplicate.
func TestSeqSurvivesReopen(t *testing.T) {
	path := filepath.Join(t.TempDir(), "buffer.db")

	first, err := Open(path, noCap)
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	for i := 0; i < 3; i++ {
		if err := first.Append([]Item{item("a", "raw/gw1/a/x")}); err != nil {
			t.Fatalf("Append: %v", err)
		}
	}
	if err := first.Close(); err != nil {
		t.Fatalf("Close: %v", err)
	}

	second := open(t, path, noCap)
	if err := second.Append([]Item{item("a", "raw/gw1/a/x")}); err != nil {
		t.Fatalf("Append after reopen: %v", err)
	}

	msgs := peekAll(t, second, 10)
	last := msgs[len(msgs)-1]
	if got := seqOf(t, last); got != 4 {
		t.Errorf("seq after reopen is %d, want 4", got)
	}
}

// Unacked messages are the whole point of the buffer: they must come back
// after a crash, in the same order, so nothing is lost and nothing reorders.
func TestUnackedSurviveReopen(t *testing.T) {
	path := filepath.Join(t.TempDir(), "buffer.db")

	first, err := Open(path, noCap)
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	for i := 0; i < 5; i++ {
		if err := first.Append([]Item{item("a", fmt.Sprintf("raw/gw1/a/t%d", i))}); err != nil {
			t.Fatalf("Append: %v", err)
		}
	}
	all, err := first.Peek(0, 10)
	if err != nil {
		t.Fatalf("Peek: %v", err)
	}
	if err := first.Ack([]uint64{all[0].Key, all[1].Key}); err != nil {
		t.Fatalf("Ack: %v", err)
	}
	if err := first.Close(); err != nil {
		t.Fatalf("Close: %v", err)
	}

	second := open(t, path, noCap)
	if got := second.Stats().Depth; got != 3 {
		t.Errorf("depth %d after reopen, want 3", got)
	}
	msgs := peekAll(t, second, 10)
	if len(msgs) != 3 {
		t.Fatalf("peeked %d after reopen, want 3", len(msgs))
	}
	for i, m := range msgs {
		if want := fmt.Sprintf("raw/gw1/a/t%d", i+2); m.Topic != want {
			t.Errorf("index %d has topic %q, want %q", i, m.Topic, want)
		}
	}
}

// Enqueued is stored with the message so publish latency is still measurable
// after a restart, when the in-memory time of the sample is long gone.
func TestEnqueuedSurvivesReopen(t *testing.T) {
	path := filepath.Join(t.TempDir(), "buffer.db")
	when := time.Now().UTC().Truncate(time.Millisecond)

	first, err := Open(path, noCap)
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	it := item("a", "raw/gw1/a/x")
	it.Enqueued = when
	if err := first.Append([]Item{it}); err != nil {
		t.Fatalf("Append: %v", err)
	}
	if err := first.Close(); err != nil {
		t.Fatalf("Close: %v", err)
	}

	second := open(t, path, noCap)
	msgs := peekAll(t, second, 1)
	if len(msgs) != 1 {
		t.Fatalf("peeked %d, want 1", len(msgs))
	}
	if !msgs[0].Enqueued.Equal(when) {
		t.Errorf("Enqueued = %s, want %s", msgs[0].Enqueued, when)
	}
}

// In a long outage the buffer fills. It must drop the oldest and keep running,
// counting what it dropped, rather than growing without limit or refusing new
// samples -- the newest data is the data an operator is looking at.
func TestCapDropsOldestAndCounts(t *testing.T) {
	path := filepath.Join(t.TempDir(), "buffer.db")

	// Measure one message's stored size, then cap at about ten of them. The
	// probe must use the same topic as the messages below: the topic is stored
	// with the message, so a shorter one would under-measure and the cap would
	// fit nine rather than ten.
	probe, err := Open(filepath.Join(t.TempDir(), "probe.db"), noCap)
	if err != nil {
		t.Fatalf("Open probe: %v", err)
	}
	if err := probe.Append([]Item{item("a", "raw/gw1/a/t00")}); err != nil {
		t.Fatalf("probe Append: %v", err)
	}
	one := probe.Stats().Bytes
	if err := probe.Close(); err != nil {
		t.Fatalf("probe Close: %v", err)
	}
	if one <= 0 {
		t.Fatalf("one message measured %d bytes", one)
	}

	b := open(t, path, one*10)
	for i := 0; i < 15; i++ {
		if err := b.Append([]Item{item("a", fmt.Sprintf("raw/gw1/a/t%02d", i))}); err != nil {
			t.Fatalf("Append %d: %v", i, err)
		}
	}

	st := b.Stats()
	if st.Depth != 10 {
		t.Errorf("depth %d, want 10 (cap fits ten messages)", st.Depth)
	}
	if st.Dropped != 5 {
		t.Errorf("dropped %d, want 5", st.Dropped)
	}
	if st.Bytes > one*10 {
		t.Errorf("bytes %d exceeds the cap %d", st.Bytes, one*10)
	}

	msgs := peekAll(t, b, 100)
	if len(msgs) != 10 {
		t.Fatalf("peeked %d, want 10", len(msgs))
	}
	// The oldest five are gone and the newest is present.
	if want := "raw/gw1/a/t05"; msgs[0].Topic != want {
		t.Errorf("oldest kept is %q, want %q", msgs[0].Topic, want)
	}
	if want := "raw/gw1/a/t14"; msgs[len(msgs)-1].Topic != want {
		t.Errorf("newest is %q, want %q", msgs[len(msgs)-1].Topic, want)
	}
}

// Dropping for the cap must not disturb numbering: seq is the dedup key, and a
// reused number would make the historian discard real data.
func TestCapDoesNotRewindSeq(t *testing.T) {
	probe, err := Open(filepath.Join(t.TempDir(), "probe.db"), noCap)
	if err != nil {
		t.Fatalf("Open probe: %v", err)
	}
	if err := probe.Append([]Item{item("a", "raw/gw1/a/x")}); err != nil {
		t.Fatalf("probe Append: %v", err)
	}
	one := probe.Stats().Bytes
	_ = probe.Close()

	b := open(t, filepath.Join(t.TempDir(), "buffer.db"), one*5)
	for i := 0; i < 12; i++ {
		if err := b.Append([]Item{item("a", "raw/gw1/a/x")}); err != nil {
			t.Fatalf("Append %d: %v", i, err)
		}
	}

	msgs := peekAll(t, b, 100)
	last := msgs[len(msgs)-1]
	if got := seqOf(t, last); got != 12 {
		t.Errorf("last seq is %d, want 12 even though earlier messages were dropped", got)
	}
}

func TestAppendEmptyIsNoOp(t *testing.T) {
	b := open(t, filepath.Join(t.TempDir(), "buffer.db"), noCap)
	if err := b.Append(nil); err != nil {
		t.Fatalf("Append(nil): %v", err)
	}
	if got := b.Stats().Depth; got != 0 {
		t.Errorf("depth %d after appending nothing", got)
	}
}

// An encoder that fails must not half-write the batch or consume a sequence
// number, or the dedup key would skip and the historian could not tell a
// dropped message from a renumbered one.
func TestAppendEncodeErrorLeavesNothingBehind(t *testing.T) {
	b := open(t, filepath.Join(t.TempDir(), "buffer.db"), noCap)

	good := item("a", "raw/gw1/a/x")
	bad := item("a", "raw/gw1/a/y")
	bad.Encode = func(uint64) ([]byte, error) { return nil, fmt.Errorf("cannot encode") }

	if err := b.Append([]Item{good, bad}); err == nil {
		t.Fatal("Append must fail when an item cannot be encoded")
	}
	if got := b.Stats().Depth; got != 0 {
		t.Errorf("depth %d after a failed Append, want 0", got)
	}

	if err := b.Append([]Item{item("a", "raw/gw1/a/x")}); err != nil {
		t.Fatalf("Append after a failed one: %v", err)
	}
	msgs := peekAll(t, b, 10)
	if got := seqOf(t, msgs[0]); got != 1 {
		t.Errorf("seq %d after a failed Append, want 1: a failed batch must not consume one", got)
	}
}

// The replay target is 12,000 messages/s, so a one-hour backlog drains in
// under five minutes. Appending is on that path.
func TestAppendThroughput(t *testing.T) {
	if testing.Short() {
		t.Skip("throughput test skipped in short mode")
	}
	b := open(t, filepath.Join(t.TempDir(), "buffer.db"), noCap)

	const batch = 1000
	items := make([]Item, batch)
	for i := range items {
		items[i] = item("a", "raw/gw1/a/x")
	}

	// One warm-up batch so the measurement excludes first-write page allocation.
	if err := b.Append(items); err != nil {
		t.Fatalf("warm-up Append: %v", err)
	}

	const batches = 5
	start := time.Now()
	for i := 0; i < batches; i++ {
		if err := b.Append(items); err != nil {
			t.Fatalf("Append: %v", err)
		}
	}
	elapsed := time.Since(start)
	rate := float64(batch*batches) / elapsed.Seconds()

	t.Logf("appended %d items in %s (%.0f items/s)", batch*batches, elapsed, rate)
	if rate < 12000 {
		t.Errorf("append rate %.0f items/s is below the 12,000 items/s replay target", rate)
	}
}

func BenchmarkAppend1000(b *testing.B) {
	buf, err := Open(filepath.Join(b.TempDir(), "buffer.db"), noCap)
	if err != nil {
		b.Fatalf("Open: %v", err)
	}
	defer buf.Close()

	items := make([]Item, 1000)
	for i := range items {
		items[i] = Item{
			SourceID: "a",
			Topic:    "raw/gw1/a/x",
			Enqueued: time.Now().UTC(),
			Encode:   func(seq uint64) ([]byte, error) { return []byte(`{"value":1}`), nil },
		}
	}

	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		if err := buf.Append(items); err != nil {
			b.Fatalf("Append: %v", err)
		}
	}
	b.StopTimer()
	b.ReportMetric(float64(len(items))*float64(b.N)/b.Elapsed().Seconds(), "items/s")
}

func TestSetAsideRemovesAndCountsEachOnce(t *testing.T) {
	path := filepath.Join(t.TempDir(), "b.db")
	b, err := Open(path, 1<<20)
	if err != nil {
		t.Fatal(err)
	}
	payload := func(uint64) ([]byte, error) { return []byte("x"), nil }
	if err := b.Append([]Item{{SourceID: "s", Topic: "a", Encode: payload}, {SourceID: "s", Topic: "b", Encode: payload},
		{SourceID: "s", Topic: "c", Encode: payload}}); err != nil {
		t.Fatal(err)
	}
	if err := b.SetAside([]uint64{2, 2, 99}); err != nil {
		t.Fatal(err)
	}
	if err := b.Ack([]uint64{1}); err != nil {
		t.Fatal(err)
	}
	if err := b.Close(); err != nil {
		t.Fatal(err)
	}
	b, err = Open(path, 1<<20)
	if err != nil {
		t.Fatal(err)
	}
	defer b.Close()
	if s := b.Stats(); s.Depth != 1 || s.SetAside != 1 || s.Dropped != 0 {
		t.Errorf("stats after a restart: %+v", s)
	}
	if left, _ := b.Peek(0, 10); len(left) != 1 || left[0].Topic != "c" {
		t.Errorf("left %+v", left)
	}
}
