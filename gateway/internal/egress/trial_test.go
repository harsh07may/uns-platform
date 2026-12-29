package egress

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
)

const request = `{"gateway_id":"egress","correlation_id":"0123456789abcdef","destination":` +
	`{"key":"test","kind":"postgres","postgres":{"host":"db","port":5432,"database":"d","username":"u","table":"t","allow_unencrypted":true}}}`

func TestTryingADestination(t *testing.T) {
	refused := "dial tcp 192.0.2.10:5432: connection refused"
	for name, c := range map[string]struct {
		request string
		err     error
		tried   bool
		want    string // of the answer; "" for ok
	}{
		"it works":        {request, nil, true, ""},
		"it does not":     {request, errors.New("dial tcp 192.0.2.10:5432:\n connection refused"), true, refused},
		"too much to say": {request, errors.New(strings.Repeat("x", 500)), true, strings.Repeat("x", 300)},
		"not a destination": {strings.Replace(request, `"kind":"postgres"`, `"kind":"kafka"`, 1),
			nil, false, "kind"},
	} {
		t.Run(name, func(t *testing.T) {
			tried := false
			b := Try(context.Background(), "egress", []byte(c.request), func(ctx context.Context, d contracts.Destination) error {
				tried = true
				if d.Postgres.Host != "db" || d.Postgres.Port != 5432 {
					t.Errorf("tried %+v", d.Postgres)
				}
				// Control stops waiting after 25 seconds.
				if by, ok := ctx.Deadline(); !ok || time.Until(by) > 21*time.Second {
					t.Errorf("may go on until %v", by)
				}
				return c.err
			})
			if err := contracts.ValidateBytes("destination-test-response", b); err != nil {
				t.Fatalf("%v\n%s", err, b)
			}
			var got contracts.DestinationTestResponse
			if err := json.Unmarshal(b, &got); err != nil {
				t.Fatal(err)
			}
			reason := ""
			if got.Error != nil {
				reason = *got.Error
			}
			if got.Ok != (c.want == "") || !strings.Contains(reason, c.want) || tried != c.tried ||
				got.CorrelationId != "0123456789abcdef" {
				t.Errorf("tried %v, answered %s", tried, b)
			}
		})
	}
	for name, r := range map[string]string{
		"not a request":   `{"gateway_id":"egress"}`,
		"somebody else's": strings.Replace(request, `"egress"`, `"edge"`, 1),
	} {
		if b := Try(context.Background(), "egress", []byte(r), nil); b != nil {
			t.Errorf("%s: answered %s", name, b)
		}
	}
}

func TestTheMetricsAreThoseOfEachRoute(t *testing.T) {
	p := newPlant(t, t.TempDir())
	p.at("d1").set(down)
	p.apply(routes(1, line{"r1", "d1", "plant-1/#", false}, line{"r2", "d2", "plant-1/#", false}))
	p.start(false)
	p.subscribed("with current values")
	p.send("plant-1/a", nil)
	arrives(t, p.at("d2"), []string{"plant-1/a"})
	eventually(t, "r1 fails", func() bool { return p.health().Routes["r1"].Error != nil })
	w := httptest.NewRecorder()
	p.Service.Metrics().ServeHTTP(w, httptest.NewRequest("GET", "/metrics", nil))
	got := w.Body.String()
	for _, want := range []string{
		`egress_waiting{route="r1"} 1`, `egress_waiting{route="r2"} 0`,
		`egress_failing{route="r1"} 1`, `egress_failing{route="r2"} 0`,
		`egress_oldest_waiting_seconds{route="r2"} 0`,
		`egress_set_aside_total{route="r1"} 0`, `egress_dropped_total{route="r1"} 0`,
	} {
		if !strings.Contains(got, want+"\n") {
			t.Errorf("no %s in\n%s", want, got)
		}
	}
}

func TestMain(m *testing.M) {
	slog.SetDefault(slog.New(slog.NewTextHandler(io.Discard, nil)))
	os.Exit(m.Run())
}
