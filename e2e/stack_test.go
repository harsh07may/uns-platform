//go:build e2e

// Tests for the local stack: broker TLS and ACLs, broker persistence, and the
// TimescaleDB schema. They run against the compose stack in deploy/, which
// `make stack-up` starts and `make certs` supplies certificates for.
package e2e

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"

	"github.com/eclipse/paho.golang/packets"
	"github.com/eclipse/paho.golang/paho"
	"github.com/jackc/pgx/v5"
)

const (
	brokerAddr  = "localhost:8883"
	brokerHost  = "localhost"
	databaseURL = "postgres://uns:uns@localhost:5432/uns"
	composeFile = "../deploy/docker-compose.yml"
	certsOut    = "../deploy/certs/out"
)

// --- helpers ---------------------------------------------------------------

// tlsConfigFor builds a client TLS config trusting the stack CA. When client
// is empty the config carries no client certificate, which the broker must
// reject because it sets require_certificate true.
func tlsConfigFor(t *testing.T, client string) *tls.Config {
	t.Helper()
	caPEM, err := os.ReadFile(filepath.Join(certsOut, "ca.crt"))
	if err != nil {
		t.Fatalf("read CA (run `make certs`): %v", err)
	}
	pool := x509.NewCertPool()
	if !pool.AppendCertsFromPEM(caPEM) {
		t.Fatal("CA certificate did not parse")
	}
	cfg := &tls.Config{RootCAs: pool, ServerName: brokerHost, MinVersion: tls.VersionTLS12}
	if client == "" {
		return cfg
	}
	pair, err := tls.LoadX509KeyPair(
		filepath.Join(certsOut, client+".crt"),
		filepath.Join(certsOut, client+".key"),
	)
	if err != nil {
		t.Fatalf("load %s key pair: %v", client, err)
	}
	cfg.Certificates = []tls.Certificate{pair}
	return cfg
}

// connect opens an MQTT 5 session as the named client. The broker takes the
// certificate CN as the username, so the client name decides the ACL applied.
func connect(t *testing.T, client, clientID string, cleanStart bool) *paho.Client {
	t.Helper()
	conn, err := tls.Dial("tcp", brokerAddr, tlsConfigFor(t, client))
	if err != nil {
		t.Fatalf("dial broker as %s: %v", client, err)
	}
	// A tls.Conn is not safe for concurrent writes and paho writes from the
	// calling goroutine, so wrap it as autopaho does for its own connections.
	c := paho.NewClient(paho.ClientConfig{Conn: packets.NewThreadSafeConn(conn)})
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	ack, err := c.Connect(ctx, &paho.Connect{
		ClientID:   clientID,
		CleanStart: cleanStart,
		KeepAlive:  30,
	})
	if err != nil {
		t.Fatalf("connect as %s: %v", client, err)
	}
	if ack.ReasonCode != 0 {
		t.Fatalf("connect as %s refused: reason 0x%02x", client, ack.ReasonCode)
	}
	t.Cleanup(func() {
		_ = c.Disconnect(&paho.Disconnect{ReasonCode: 0})
		_ = conn.Close()
	})
	return c
}

// publishReason publishes at QoS 1 and reports the PUBACK reason code.
//
// In MQTT 5 every code below 0x80 is a success: a publish with no subscribers
// answers 0x10 ("no matching subscribers"), which is an accepted message, not
// a refusal. A broker that refuses on ACL grounds answers at or above 0x80
// (0x87 is "not authorized"). paho may also surface a refusal as an error, so
// both paths are folded into one reason code for the caller to assert on.
func publishReason(t *testing.T, c *paho.Client, topic string, retain bool) byte {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	resp, err := c.Publish(ctx, &paho.Publish{
		Topic:   topic,
		QoS:     1,
		Retain:  retain,
		Payload: []byte(`{"probe":true}`),
	})
	if resp != nil {
		return resp.ReasonCode
	}
	if err != nil {
		t.Fatalf("publish to %s: no PUBACK and no reason code: %v", topic, err)
	}
	t.Fatalf("publish to %s: neither response nor error", topic)
	return 0
}

func connectDB(t *testing.T) *pgx.Conn {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	conn, err := pgx.Connect(ctx, databaseURL)
	if err != nil {
		t.Fatalf("connect to database (run `make stack-up`): %v", err)
	}
	t.Cleanup(func() { _ = conn.Close(context.Background()) })
	return conn
}

// waitForBroker blocks until the broker accepts a TLS connection again, so a
// restart does not race the next test step.
func waitForBroker(t *testing.T, timeout time.Duration) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		conn, err := tls.Dial("tcp", brokerAddr, tlsConfigFor(t, "tester"))
		if err == nil {
			_ = conn.Close()
			return
		}
		time.Sleep(250 * time.Millisecond)
	}
	t.Fatalf("broker did not come back within %s", timeout)
}

// --- tests -----------------------------------------------------------------

// TestGatewayCertCanWriteRawOnly checks that the ACL confines a gateway to its
// own raw namespace: a compromised or misconfigured gateway must not be able
// to write the modelled UNS tree or another gateway's raw topics.
func TestGatewayCertCanWriteRawOnly(t *testing.T) {
	c := connect(t, "gw1", "gw1-acl-test", true)

	if got := publishReason(t, c, "raw/gw1/x/y", false); got >= 0x80 {
		t.Errorf("publishing to its own raw topic: reason 0x%02x, want a success below 0x80", got)
	}
	for _, topic := range []string{"demo/lab/x/state/y", "raw/gw2/x/y"} {
		if got := publishReason(t, c, topic, false); got < 0x80 {
			t.Errorf("publishing to %s: reason 0x%02x, want a refusal at or above 0x80",
				topic, got)
		}
	}
}

// TestTesterCannotConnectWithoutCert checks require_certificate: a client that
// trusts the CA but presents no certificate of its own must not get a session.
func TestTesterCannotConnectWithoutCert(t *testing.T) {
	// Establish that the listener is up and would accept a client that does
	// present a certificate. Without this the test would pass whenever the
	// broker happened to be down, which is the wrong reason.
	withCert, err := tls.Dial("tcp", brokerAddr, tlsConfigFor(t, "tester"))
	if err != nil {
		t.Fatalf("broker is not accepting certified clients, so this test "+
			"cannot tell a refusal from an outage: %v", err)
	}
	_ = withCert.Close()

	dialer := &net.Dialer{Timeout: 10 * time.Second}
	conn, err := tls.DialWithDialer(dialer, "tcp", brokerAddr, tlsConfigFor(t, ""))
	if err != nil {
		return // refused during the handshake, which is the expected outcome
	}
	defer conn.Close()

	// Some stacks only fail once the server acts on the missing certificate,
	// so force a round trip before judging.
	if err := conn.Handshake(); err != nil {
		return
	}
	_ = conn.SetDeadline(time.Now().Add(10 * time.Second))
	if _, err := conn.Write([]byte{0x10, 0x00}); err != nil {
		return
	}
	buf := make([]byte, 1)
	if _, err := conn.Read(buf); err != nil {
		return
	}
	t.Fatal("broker accepted a connection with no client certificate")
}

// TestRetainedSurvivesRestart checks persistence: a retained message is what a
// restarting gateway or historian reads its configuration and health from, so
// it has to outlive a broker restart.
func TestRetainedSurvivesRestart(t *testing.T) {
	topic := fmt.Sprintf("demo/retained-probe/%d", time.Now().UnixNano())

	pub := connect(t, "tester", "tester-retain-pub", true)
	if got := publishReason(t, pub, topic, true); got >= 0x80 {
		t.Fatalf("publishing the retained probe: reason 0x%02x", got)
	}
	// A retained message outlives the test, and the historian stores the whole
	// tree: left behind, this probe would be a decode error on every restart
	// for the life of the broker's persistence file.
	t.Cleanup(func() {
		clear := connect(t, "tester", "tester-retain-clear", true)
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		if _, err := clear.Publish(ctx, &paho.Publish{
			Topic: topic, QoS: 1, Retain: true, Payload: nil,
		}); err != nil {
			t.Logf("clearing the retained probe: %v", err)
		}
	})

	cmd := exec.Command("docker", "compose", "-f", composeFile, "restart", "mosquitto")
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("restart mosquitto: %v\n%s", err, out)
	}
	waitForBroker(t, 60*time.Second)

	received := make(chan *paho.Publish, 1)
	conn, err := tls.Dial("tcp", brokerAddr, tlsConfigFor(t, "tester"))
	if err != nil {
		t.Fatalf("dial after restart: %v", err)
	}
	defer conn.Close()
	sub := paho.NewClient(paho.ClientConfig{
		Conn: packets.NewThreadSafeConn(conn),
		OnPublishReceived: []func(paho.PublishReceived) (bool, error){
			func(pr paho.PublishReceived) (bool, error) {
				select {
				case received <- pr.Packet:
				default:
				}
				return true, nil
			},
		},
	})
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	if _, err := sub.Connect(ctx, &paho.Connect{
		ClientID:   "tester-retain-sub",
		CleanStart: true,
		KeepAlive:  30,
	}); err != nil {
		t.Fatalf("connect subscriber: %v", err)
	}
	defer func() { _ = sub.Disconnect(&paho.Disconnect{ReasonCode: 0}) }()

	if _, err := sub.Subscribe(ctx, &paho.Subscribe{
		Subscriptions: []paho.SubscribeOptions{{Topic: topic, QoS: 1}},
	}); err != nil {
		t.Fatalf("subscribe: %v", err)
	}

	select {
	case p := <-received:
		if p.Topic != topic {
			t.Errorf("received topic %q, want %q", p.Topic, topic)
		}
	case <-time.After(20 * time.Second):
		t.Fatal("retained message did not survive the broker restart")
	}
}

// TestSchemaExists checks that samples is a hypertable with the compression and
// retention policies the design calls for, since those are what keep one site's
// history affordable.
func TestSchemaExists(t *testing.T) {
	conn := connectDB(t)
	ctx := context.Background()

	var isHypertable bool
	err := conn.QueryRow(ctx, `
		SELECT EXISTS (
			SELECT 1 FROM timescaledb_information.hypertables
			WHERE hypertable_name = 'samples'
		)`).Scan(&isHypertable)
	if err != nil {
		t.Fatalf("query hypertables: %v", err)
	}
	if !isHypertable {
		t.Error("samples is not a hypertable")
	}

	for _, tc := range []struct {
		proc, key, want string
	}{
		{"policy_compression", "compress_after", "7 days"},
		{"policy_retention", "drop_after", "90 days"},
	} {
		var got string
		err := conn.QueryRow(ctx, `
			SELECT config ->> $2
			FROM timescaledb_information.jobs
			WHERE proc_name = $1 AND hypertable_name = 'samples'`, tc.proc, tc.key).Scan(&got)
		if err != nil {
			t.Errorf("%s policy on samples: %v", tc.proc, err)
			continue
		}
		if got != tc.want {
			t.Errorf("%s %s = %q, want %q", tc.proc, tc.key, got, tc.want)
		}
	}
}

// TestSamplesStoresLargeIntegerExactly covers the storage half of the
// large-integer decision recorded in docs/decisions/0001-large-integer-tag-values.md:
// num is a double and cannot hold an Int64 above 2^53, so integral tag values
// are also written to num_i64, which is exact. The test asserts both halves,
// so nobody drops the column believing num was enough.
func TestSamplesStoresLargeIntegerExactly(t *testing.T) {
	const exact = int64(9007199254740993) // 2^53 + 1
	conn := connectDB(t)
	ctx := context.Background()

	topic := fmt.Sprintf("raw/gw1/plc1/exactness-probe-%d", time.Now().UnixNano())
	var topicID int32
	if err := conn.QueryRow(ctx,
		`INSERT INTO topics (topic, kind) VALUES ($1, 'raw') RETURNING id`,
		topic).Scan(&topicID); err != nil {
		t.Fatalf("insert topic: %v", err)
	}
	t.Cleanup(func() {
		_, _ = conn.Exec(context.Background(), `DELETE FROM samples WHERE topic_id = $1`, topicID)
		_, _ = conn.Exec(context.Background(), `DELETE FROM topics WHERE id = $1`, topicID)
	})

	ts := time.Now().UTC().Truncate(time.Microsecond)
	if _, err := conn.Exec(ctx, `
		INSERT INTO samples (time, topic_id, num, num_i64, quality, seq)
		VALUES ($1, $2, $3, $4, 0, 1)`,
		ts, topicID, float64(exact), exact); err != nil {
		t.Fatalf("insert sample: %v", err)
	}

	var num float64
	var numI64 int64
	if err := conn.QueryRow(ctx,
		`SELECT num, num_i64 FROM samples WHERE topic_id = $1`, topicID).Scan(&num, &numI64); err != nil {
		t.Fatalf("read sample back: %v", err)
	}

	if numI64 != exact {
		t.Errorf("num_i64 = %d, want %d", numI64, exact)
	}
	if int64(num) == exact {
		t.Errorf("num held %d exactly; it is a double precision column and is "+
			"expected to approximate, so this test no longer shows why num_i64 exists",
			exact)
	}
}
