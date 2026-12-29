//go:build e2e

package e2e

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"maps"
	"net"
	"net/http"
	"os"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
)

// webhookHost is where a container finds this test: the machine it runs on,
// unless the test itself is in a container.
func webhookHost() string {
	if h := os.Getenv("E2E_WEBHOOK_HOST"); h != "" {
		return h
	}
	return "host.docker.internal"
}

// value is what makes one reading that reading, everywhere it is kept.
type value struct {
	topic string
	ts    int64 // milliseconds
	seq   int64
}

// receiver is the other system: a web address that can be away.
type receiver struct {
	mu     sync.Mutex
	got    map[value]bool
	addr   string
	server *http.Server
}

func (r *receiver) start(t *testing.T) {
	t.Helper()
	l, err := net.Listen("tcp", r.addr)
	if err != nil {
		t.Fatalf("listen for the webhook: %v", err)
	}
	r.addr = fmt.Sprintf(":%d", l.Addr().(*net.TCPAddr).Port)
	r.server = &http.Server{Handler: r}
	go r.server.Serve(l)
}

func (r *receiver) stop() { r.server.Close() }

func (r *receiver) ServeHTTP(w http.ResponseWriter, q *http.Request) {
	var values []struct {
		Topic string    `json:"topic"`
		TS    time.Time `json:"ts"`
		Seq   int64     `json:"seq"`
	}
	body, err := io.ReadAll(q.Body)
	if err == nil {
		err = json.Unmarshal(body, &values)
	}
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	for _, v := range values {
		r.got[value{v.Topic, v.TS.UnixMilli(), v.Seq}] = true
	}
}

func (r *receiver) all() map[value]bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	return maps.Clone(r.got)
}

// storedValues reads (topic, ts, seq) rows into the same shape.
func storedValues(t *testing.T, conn *pgx.Conn, sql string, args ...any) map[value]bool {
	t.Helper()
	rows, err := conn.Query(context.Background(), sql, args...)
	if err != nil {
		t.Fatalf("read what is stored: %v", err)
	}
	defer rows.Close()
	out := map[value]bool{}
	for rows.Next() {
		var topic string
		var ts time.Time
		var seq int64
		if err := rows.Scan(&topic, &ts, &seq); err != nil {
			t.Fatal(err)
		}
		out[value{topic, ts.UnixMilli(), seq}] = true
	}
	if err := rows.Err(); err != nil {
		t.Fatal(err)
	}
	return out
}

// TestAnOutageLosesNothing sends one folder to a web address and to a database.
// The web address goes away, the sending service is restarted while values keep
// coming, and the web address returns. Both must hold every value history has,
// and the database must not have waited for the other.
func TestAnOutageLosesNothing(t *testing.T) {
	run := time.Now().UnixNano()
	folder := fmt.Sprintf("demo/outage%d", run)
	topic := folder + "/press/state/count"
	database := fmt.Sprintf("reports%d", run)
	admin := connectDB(t)
	ctx := context.Background()

	if _, err := admin.Exec(ctx, "CREATE DATABASE "+database); err != nil {
		t.Fatalf("make the second database: %v", err)
	}
	t.Cleanup(func() { connectDB(t).Exec(ctx, "DROP DATABASE "+database+" WITH (FORCE)") })
	reports, err := pgx.Connect(ctx, strings.TrimSuffix(databaseURL, "/uns")+"/"+database)
	if err != nil {
		t.Fatal(err)
	}
	defer reports.Close(ctx)

	hook := &receiver{got: map[value]bool{}, addr: ":0"}
	hook.start(t)
	defer hook.stop()

	auth := map[string]string{"Authorization": "Bearer " + controlToken}
	create := func(path string, body map[string]any) int64 {
		doc, _ := json.Marshal(body)
		status, _, answer := consoleDo(t, "POST", path, string(doc), auth)
		var made struct {
			ID int64 `json:"id"`
		}
		if err := json.Unmarshal([]byte(answer), &made); status != http.StatusCreated || err != nil {
			t.Fatalf("POST %s: %d %s", path, status, answer)
		}
		return made.ID
	}
	send := func(kind string, settings map[string]any, password any) {
		id := create("/v1/destinations", map[string]any{
			"name": fmt.Sprintf("%s %d", kind, run), "kind": kind, "settings": settings, "password": password,
		})
		t.Cleanup(func() { consoleDo(t, "DELETE", fmt.Sprintf("/v1/destinations/%d?confirm=true", id), "", auth) })
		create("/v1/routes", map[string]any{
			"name": fmt.Sprintf("%s %d", kind, run), "destination_id": id, "filter": folder + "/#",
			"format": "envelope", "interval_ms": 100,
		})
	}
	send("webhook", map[string]any{
		"url": "http://" + webhookHost() + hook.addr, "sign_in": "none", "allow_unencrypted": true,
	}, nil)
	send("postgres", map[string]any{
		"host": "timescale", "port": 5432, "database": database, "username": "uns", "allow_unencrypted": true,
	}, "uns")

	t.Cleanup(func() {
		clearRetained(t, []string{topic})
		wipeStored(t, folder+"/%")
	})
	c := connect(t, "tester", fmt.Sprintf("outage-%d", run), true)
	seq := 0
	publish := func(n int) {
		for range n {
			seq++
			payload := fmt.Sprintf(`{"value":%d,"quality":"good","ts":%q,"source":"raw/test/press","model":"test","seq":%d}`,
				seq, time.Now().UTC().Format("2006-01-02T15:04:05.000Z"), seq)
			if code := publishPayload(t, c, topic, []byte(payload), true); code >= 0x80 {
				t.Fatalf("publish: reason 0x%02x", code)
			}
			time.Sleep(5 * time.Millisecond)
		}
	}
	inReports := func() map[value]bool {
		var there bool
		if err := reports.QueryRow(ctx, "SELECT to_regclass('uns_values') IS NOT NULL").Scan(&there); err != nil || !there {
			return nil
		}
		return storedValues(t, reports, "SELECT topic, ts, seq FROM uns_values")
	}

	// A route starts with the current value, so nothing before this counts.
	publish(1)
	waitFor(t, 60*time.Second, "both routes to deliver", func() bool { return len(hook.all()) == 1 && len(inReports()) == 1 })
	publish(100)
	waitFor(t, 30*time.Second, "the webhook to have what came so far", func() bool { return len(hook.all()) == seq })

	hook.stop()
	publish(300)
	restarted := make(chan error, 1)
	go func() { restarted <- composeCmd("restart", "egress").Run() }()
	publish(600)
	if err := <-restarted; err != nil {
		t.Fatalf("restart egress: %v", err)
	}
	publish(100)
	waitFor(t, 60*time.Second, "the database to have everything while the webhook is away", func() bool { return len(inReports()) == seq })
	if n := len(hook.all()); n != 101 {
		t.Fatalf("the webhook was away and has %d values, want the 101 from before", n)
	}

	hook.start(t)
	waitFor(t, 90*time.Second, "history to have everything", func() bool { return rowCount(t, folder+"/") == seq })
	history := storedValues(t, connectDB(t),
		"SELECT t.topic, s.time, s.seq FROM samples s JOIN topics t ON t.id = s.topic_id WHERE t.topic = $1", topic)
	missing := func(from map[value]bool) (n int) {
		for v := range history {
			if !from[v] {
				n++
			}
		}
		return n
	}
	deadline := time.Now().Add(90 * time.Second)
	for missing(hook.all()) > 0 && time.Now().Before(deadline) {
		time.Sleep(500 * time.Millisecond)
	}
	if n := missing(hook.all()); n > 0 {
		t.Errorf("the webhook misses %d of the %d values history has", n, len(history))
	}
	if n := missing(inReports()); n > 0 {
		t.Errorf("the database misses %d of the %d values history has", n, len(history))
	}
}
