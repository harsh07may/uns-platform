package dest

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/egress"
)

type database struct {
	config *pgx.ConnConfig
	table  string // as typed
	name   string // quoted
	conn   *pgx.Conn
}

func openPostgres(s *contracts.PostgresDestination, password string) (egress.Destination, error) {
	config, err := pgx.ParseConfig("")
	if err != nil {
		return nil, err
	}
	config.Host, config.Port = s.Host, uint16(s.Port)
	config.Database, config.User, config.Password = s.Database, s.Username, password
	config.ConnectTimeout = connectLimitSeconds * time.Second
	config.Fallbacks, config.TLSConfig = nil, nil
	if !s.AllowUnencrypted {
		if config.TLSConfig, err = trust(s.Host, s.CaCertificate); err != nil {
			return nil, err
		}
	}
	// Nothing prepared stays behind in the session, so a connection pooler in
	// front of the database works too.
	config.DefaultQueryExecMode = pgx.QueryExecModeExec
	config.RuntimeParams["application_name"] = "uns"
	return &database{config: config, table: s.Table, name: pgx.Identifier(strings.Split(s.Table, ".")).Sanitize()}, nil
}

func (d *database) Close() {
	if d.conn == nil {
		return
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	_ = d.conn.Close(ctx)
	d.conn = nil
}

func (d *database) connect(ctx context.Context) error {
	conn, err := pgx.ConnectConfig(ctx, d.config)
	if err != nil {
		return err
	}
	d.conn = conn
	return nil
}

// ensure makes the table unless it is there. It looks first: CREATE TABLE IF
// NOT EXISTS needs the right to create one even when it is.
func (d *database) ensure(ctx context.Context) error {
	var there bool
	if err := d.conn.QueryRow(ctx, "SELECT to_regclass($1) IS NOT NULL", d.name).Scan(&there); err != nil || there {
		return err
	}
	_, err := d.conn.Exec(ctx, "CREATE TABLE IF NOT EXISTS "+d.name+` (
		topic TEXT, ts TIMESTAMPTZ, seq BIGINT, number NUMERIC, text TEXT, quality TEXT, unit TEXT,
		PRIMARY KEY (topic, ts, seq))`)
	return err
}

// Check does what Send would, and takes it back.
func (d *database) Check(ctx context.Context) error {
	d.Close()
	if err := d.connect(ctx); err != nil {
		return err
	}
	defer d.Close()
	if _, err := d.conn.Exec(ctx, "BEGIN"); err != nil {
		return err
	}
	if err := d.ensure(ctx); err != nil {
		return err
	}
	try := egress.Message{Topic: "test", Payload: []byte(`{"value":0,"quality":"good","ts":"2000-01-01T00:00:00Z"}`)}
	if err := d.insert(ctx, []egress.Message{try}); err != nil {
		return err
	}
	_, err := d.conn.Exec(ctx, "ROLLBACK")
	return err
}

func (d *database) Send(ctx context.Context, batch []egress.Message) error {
	if d.conn == nil || d.conn.IsClosed() {
		if err := d.connect(ctx); err != nil {
			return err
		}
		if err := d.ensure(ctx); err != nil {
			d.Close()
			return err
		}
	}
	err := d.insert(ctx, batch)
	var refused egress.Refused
	if err != nil && !errors.As(err, &refused) {
		// The next attempt looks for the table again, and may find another
		// server behind the same name.
		d.Close()
	}
	return err
}

// insert stores a batch in one statement, so all of it or none.
func (d *database) insert(ctx context.Context, batch []egress.Message) error {
	n := len(batch)
	topics, times, seqs := make([]string, n), make([]time.Time, n), make([]int64, n)
	numbers, texts, qualities, units := make([]*string, n), make([]*string, n), make([]string, n), make([]*string, n)
	for i, m := range batch {
		r, err := egress.Read(m)
		if err != nil {
			return egress.Refused{Err: err}
		}
		if numbers[i], texts[i], err = columns(r.Value); err != nil {
			return egress.Refused{Err: err}
		}
		topics[i], times[i], seqs[i], qualities[i], units[i] = m.Topic, r.Ts, r.Seq, r.Quality, r.Unit
	}
	_, err := d.conn.Exec(ctx, "INSERT INTO "+d.name+` (topic, ts, seq, number, text, quality, unit)
		SELECT topic, ts, seq, number::numeric, text, quality, unit
		FROM unnest($1::text[], $2::timestamptz[], $3::bigint[], $4::text[], $5::text[], $6::text[], $7::text[])
			AS v (topic, ts, seq, number, text, quality, unit)
		ON CONFLICT DO NOTHING`, topics, times, seqs, numbers, texts, qualities, units)
	var said *pgconn.PgError
	if errors.As(err, &said) {
		// 22 is about the data and 23 about a rule the table has for it. Any
		// other class is about the database, the table or our rights.
		if class := said.Code[:2]; class == "22" || class == "23" {
			return egress.Refused{Err: err}
		}
	}
	return err
}

// columns puts a value where it can be used: numbers, and yes and no as 1 and
// 0, in one column, text in the other. A number stays the text it was written
// as, because the database reads that exactly.
func columns(value json.RawMessage) (number, text *string, err error) {
	switch v := string(value); v {
	case "null":
		return nil, nil, nil
	case "true", "false":
		one := map[string]string{"true": "1", "false": "0"}[v]
		return &one, nil, nil
	default:
		if v[0] == '"' {
			var s string
			err := json.Unmarshal(value, &s)
			return nil, &s, err
		}
		if v[0] == '-' || (v[0] >= '0' && v[0] <= '9') {
			return &v, nil, nil
		}
		return nil, nil, fmt.Errorf("a value of the tree is not a %s", v[:1])
	}
}
