//go:build integration

package dest

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/egress"
)

// admin is a connection to the test stack's database, in a schema of the
// test's own that goes when the test does.
func admin(t *testing.T) (*pgx.Conn, string) {
	t.Helper()
	url := os.Getenv("TEST_DATABASE_URL")
	if url == "" {
		url = "postgres://uns:uns@localhost:5432/uns"
	}
	ctx := context.Background()
	c, err := pgx.Connect(ctx, url)
	if err != nil {
		t.Fatalf("the test database: %v", err)
	}
	schema := fmt.Sprintf("egress_test_%d", time.Now().UnixNano())
	run(t, c, "CREATE SCHEMA "+schema)
	t.Cleanup(func() {
		run(t, c, "DROP SCHEMA "+schema+" CASCADE")
		c.Close(ctx)
	})
	return c, schema
}

func run(t *testing.T, c *pgx.Conn, sql string) {
	t.Helper()
	if _, err := c.Exec(context.Background(), sql); err != nil {
		t.Fatalf("%s: %v", sql, err)
	}
}

func rows(t *testing.T, c *pgx.Conn, table string) []string {
	t.Helper()
	r, err := c.Query(context.Background(), `SELECT concat_ws('|', topic, to_char(ts AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS.MS'),
		seq, coalesce(number::text, '-'), coalesce(text, '-'), quality, coalesce(unit, '-')) FROM `+table+` ORDER BY topic, ts, seq`)
	if err != nil {
		t.Fatal(err)
	}
	got, err := pgx.CollectRows(r, pgx.RowTo[string])
	if err != nil {
		t.Fatal(err)
	}
	return got
}

// into is a destination that signs in as the database's own user, whose
// password the test stack does not ask for over the loopback; with a key it
// has none for, it would not start.
func into(t *testing.T, c *pgx.Conn, table string, change func(*contracts.PostgresDestination)) egress.Destination {
	t.Helper()
	cfg := c.Config()
	settings := contracts.PostgresDestination{Host: cfg.Host, Port: int(cfg.Port), Database: cfg.Database,
		Table: table, Username: cfg.User, AllowUnencrypted: true}
	if change != nil {
		change(&settings)
	}
	d, err := openPostgres(&settings, cfg.Password)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(d.Close)
	return d
}

func TestADatabaseGetsEveryValueOnceAndExactly(t *testing.T) {
	c, schema := admin(t)
	table := schema + ".uns_values"
	d := into(t, c, table, nil)
	batch := []egress.Message{
		value("a", "9223372036854775807"),
		value("b", "0.1"),
		value("c", "true"),
		value("d", `"running"`),
		{Topic: "e", Payload: []byte(`{"value":null,"quality":"bad","ts":"2026-12-29T10:00:00.5Z"}`)},
		{Topic: "f", Payload: []byte(`{"value":false,"quality":"stale","ts":"2026-12-29T12:00:00+02:00"}`)},
	}
	for range 2 {
		if err := d.Send(context.Background(), batch); err != nil {
			t.Fatal(err)
		}
	}
	want := []string{
		"a|2026-12-29 10:00:00.000|3|9223372036854775807|-|good|t",
		"b|2026-12-29 10:00:00.000|3|0.1|-|good|t",
		"c|2026-12-29 10:00:00.000|3|1|-|good|t",
		"d|2026-12-29 10:00:00.000|3|-|running|good|t",
		"e|2026-12-29 10:00:00.500|0|-|-|bad|-",
		"f|2026-12-29 10:00:00.000|0|0|-|stale|-",
	}
	if got := rows(t, c, table); !slices.Equal(got, want) {
		t.Errorf("stored\n%s\nwant\n%s", strings.Join(got, "\n"), strings.Join(want, "\n"))
	}
}

func TestTextADatabaseCannotHoldIsSetAsideAndItsNeighboursStored(t *testing.T) {
	c, schema := admin(t)
	table := schema + ".uns_values"
	r, err := egress.OpenRoute(filepath.Join(t.TempDir(), "r.db"),
		contracts.Route{Key: "r1", BatchSize: 3, IntervalMs: 0, Enabled: true}, into(t, c, table, nil))
	if err != nil {
		t.Fatal(err)
	}
	r.Start()
	defer r.Close()
	if err := r.Put([]egress.Message{value("a", "1"), value("b", `"x\u0000y"`), value("c", "3")}); err != nil {
		t.Fatal(err)
	}
	for deadline := time.Now().Add(10 * time.Second); r.Health().Waiting > 0; time.Sleep(10 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatalf("still waiting: %+v", r.Health())
		}
	}
	if got := rows(t, c, table); len(got) != 2 || r.Health().SetAside != 1 {
		t.Errorf("stored %v, health %+v", got, r.Health())
	}
}

func TestADatabasesOwnTroubleIsNotTheMessages(t *testing.T) {
	c, schema := admin(t)
	ctx := context.Background()
	// The table goes while it is in use: said once, and made again.
	d := into(t, c, schema+".uns_values", nil)
	if err := d.Send(ctx, []egress.Message{value("a", "1")}); err != nil {
		t.Fatal(err)
	}
	run(t, c, "DROP TABLE "+schema+".uns_values")
	if err := d.Send(ctx, []egress.Message{value("a", "1")}); err == nil || isRefused(err) {
		t.Errorf("a table that is gone: %v", err)
	}
	if err := d.Send(ctx, []egress.Message{value("a", "1")}); err != nil {
		t.Errorf("and after that: %v", err)
	}
	for name, change := range map[string]func(*contracts.PostgresDestination){
		"no such schema":        func(p *contracts.PostgresDestination) { p.Table = schema + "_no.uns_values" },
		"no such database":      func(p *contracts.PostgresDestination) { p.Database = "nobody" },
		"no encryption offered": func(p *contracts.PostgresDestination) { p.AllowUnencrypted = false },
		"nothing listening":     func(p *contracts.PostgresDestination) { p.Port = 1 },
	} {
		d := into(t, c, schema+".uns_values", change)
		if err := d.Send(ctx, []egress.Message{value("a", "1")}); err == nil || isRefused(err) {
			t.Errorf("%s: %v (refused %v)", name, err, isRefused(err))
		} else {
			t.Logf("%s: %v", name, err)
		}
		if err := d.Check(ctx); err == nil {
			t.Errorf("%s: Check found nothing wrong", name)
		}
	}
}

func TestTryingADatabaseLeavesNothingBehind(t *testing.T) {
	c, schema := admin(t)
	ctx := context.Background()
	table := schema + ".uns_values"
	if err := into(t, c, table, nil).Check(ctx); err != nil {
		t.Fatal(err)
	}
	var there bool
	if err := c.QueryRow(ctx, "SELECT to_regclass($1) IS NOT NULL", table).Scan(&there); err != nil || there {
		t.Errorf("Check left a table behind (%v)", err)
	}

	// Somebody who may look at the table and not write to it.
	user := schema + "_reader"
	run(t, c, "CREATE USER "+user+" PASSWORD 'reader'")
	t.Cleanup(func() { run(t, c, "DROP OWNED BY "+user+"; DROP USER "+user) })
	run(t, c, "GRANT USAGE ON SCHEMA "+schema+" TO "+user)
	run(t, c, "CREATE TABLE "+table+" (topic TEXT, ts TIMESTAMPTZ, seq BIGINT, number NUMERIC, text TEXT, quality TEXT, unit TEXT, PRIMARY KEY (topic, ts, seq))")
	run(t, c, "GRANT SELECT ON "+table+" TO "+user)
	cfg := c.Config()
	reader, err := openPostgres(&contracts.PostgresDestination{Host: cfg.Host, Port: int(cfg.Port), Database: cfg.Database,
		Table: table, Username: user, AllowUnencrypted: true}, "reader")
	if err != nil {
		t.Fatal(err)
	}
	defer reader.Close()
	if err := reader.Check(ctx); err == nil || !strings.Contains(err.Error(), "permission denied") {
		t.Errorf("a user who may not insert: %v", err)
	}
	// With the right to insert and none to create, the table that is there is used.
	run(t, c, "GRANT INSERT ON "+table+" TO "+user)
	if err := reader.Check(ctx); err != nil {
		t.Errorf("a user who may insert and not create: %v", err)
	}
	if got := rows(t, c, table); len(got) != 0 {
		t.Errorf("Check left %v", got)
	}
}
