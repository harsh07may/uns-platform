//go:build e2e

// Package e2e drives the whole stack: broker, database, test server, gateway
// and historian, all in compose.
//
// The drills here are the point of the plan. Every one of them breaks
// something on purpose and then checks that nothing was lost and nothing was
// stored twice.
package e2e

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/eclipse/paho.golang/autopaho"
	"github.com/eclipse/paho.golang/packets"
	"github.com/eclipse/paho.golang/paho"
	"github.com/jackc/pgx/v5"

	"uns/gateway/mqtt"
	"uns/gateway/topic"
)

const (
	brokerAddr  = "localhost:8883"
	brokerHost  = "localhost"
	databaseURL = "postgres://uns:uns@localhost:5432/uns"
	certsOut    = "../deploy/certs/out"

	metricsURL   = "http://localhost:9101/metrics"
	historianURL = "http://localhost:9102/metrics"
	statsURL     = "http://localhost:9103/stats"
	toxiproxyAPI = "http://localhost:8474"
	consoleURL   = "http://localhost:8088"
	// Fixed by deploy/compose.test.yml.
	controlToken   = "local-development-token"
	scenariosDir   = "../testdata/scenarios"
	gatewayID      = "gw1"
	sourceID       = "plc1"
	desiredTopic   = "config/gw1/desired"
	reportedTopic  = "config/gw1/reported"
	healthTopic    = "_meta/gw1/health"
	gwMetricsTopic = "_meta/gw1/metrics"
	rawPrefix      = "raw/gw1/plc1/"
)

// --- broker ----------------------------------------------------------------

// tlsConfigFor trusts the stack CA and, unless client is empty, presents that
// client's certificate.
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
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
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

// subscribeJSON subscribes and hands each payload to handle, in arrival order.
//
// It uses the gateway's own client, which re-subscribes on every connection.
// The first version was a bare paho client over one TLS connection, which does
// neither: stopping the broker silenced the watcher permanently, so the drill
// that restarts the broker reported that no data was flowing when the gateway
// had in fact resumed publishing. A consumer that cannot survive an outage
// cannot be used to judge one.
func subscribeJSON(t *testing.T, filter, clientID string, handle func(topic string, payload []byte)) {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)

	c, err := mqtt.Connect(ctx, mqtt.Options{
		URL:           "mqtts://" + brokerAddr,
		ClientID:      clientID,
		CAFile:        filepath.Join(certsOut, "ca.crt"),
		CertFile:      filepath.Join(certsOut, "tester.crt"),
		KeyFile:       filepath.Join(certsOut, "tester.key"),
		Subscriptions: []string{filter},
		OnMessage:     handle,
		WaitFor:       30 * time.Second,
	})
	if err != nil {
		t.Fatalf("subscribe to %s: %v", filter, err)
	}
	// Cleanups run in reverse order, so this disconnects before cancel tears
	// the connection manager down.
	t.Cleanup(func() {
		dctx, dcancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer dcancel()
		_ = c.Disconnect(dctx)
	})
}

// publishReason publishes at QoS 1 and reports the PUBACK reason code.
//
// In MQTT 5 every code below 0x80 is a success: a publish with no subscribers
// answers 0x10 ("no matching subscribers"), which is an accepted message, not
// a refusal. A broker that refuses on ACL grounds answers at or above 0x80.
func publishReason(t *testing.T, c *paho.Client, topic string, retain bool) byte {
	t.Helper()
	return publishPayload(t, c, topic, []byte(`{"probe":true}`), retain)
}

func publishPayload(t *testing.T, c *paho.Client, topic string, payload []byte, retain bool) byte {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	resp, err := c.Publish(ctx, &paho.Publish{
		Topic:   topic,
		QoS:     1,
		Retain:  retain,
		Payload: payload,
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

// --- database --------------------------------------------------------------

var (
	dbMu   sync.Mutex
	dbConn *pgx.Conn
)

// connectDB returns a database connection shared by the whole test binary.
//
// It is shared deliberately. The drills poll the stored row count to decide
// when the pipeline has gone quiet, and an earlier version opened a connection
// per poll: the connections were only closed when the test ended, so a few
// minutes of polling exhausted Postgres and the drill failed with "failed to
// connect" rather than with anything about the pipeline.
func connectDB(t *testing.T) *pgx.Conn {
	t.Helper()
	dbMu.Lock()
	defer dbMu.Unlock()

	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	if dbConn != nil {
		if err := dbConn.Ping(ctx); err == nil {
			return dbConn
		}
		// The stack may have been restarted under us; reconnect.
		_ = dbConn.Close(context.Background())
		dbConn = nil
	}

	conn, err := pgx.Connect(ctx, databaseURL)
	if err != nil {
		t.Fatalf("connect to the database (run `make stack-up`): %v", err)
	}
	dbConn = conn
	return dbConn
}

// rowCount is how many sample rows exist under a topic prefix.
func rowCount(t *testing.T, topicPrefix string) int {
	t.Helper()
	conn := connectDB(t)
	var n int64
	err := conn.QueryRow(context.Background(), `
		SELECT count(*) FROM samples s JOIN topics t ON t.id = s.topic_id
		WHERE t.topic LIKE $1`, topicPrefix+"%").Scan(&n)
	if err != nil {
		t.Fatalf("count rows under %s: %v", topicPrefix, err)
	}
	return int(n)
}

// duplicateCount is how many raw rows share a (topic, seq) with another.
//
// Every raw sample has its own sequence number, so any repeat means the same
// message was stored twice, which would make every count and average wrong.
func duplicateCount(t *testing.T) int {
	t.Helper()
	conn := connectDB(t)
	var n int64
	err := conn.QueryRow(context.Background(), `
		SELECT count(*) - count(DISTINCT (s.topic_id, s.seq))
		FROM samples s JOIN topics t ON t.id = s.topic_id
		WHERE t.kind = 'raw'`).Scan(&n)
	if err != nil {
		t.Fatalf("count duplicates: %v", err)
	}
	return int(n)
}

// distinctSeqRange reports the lowest and highest sequence number stored above
// `above` for a topic prefix, and how many distinct ones there are. A
// contiguous range means nothing was lost.
//
// `above` is a watermark, and it matters. The gateway publishes across several
// connections, so sequence order is not arrival order at the historian, and
// the bottom of any range is therefore ragged: an earlier version of the
// drills cleared the table while data was flowing and then reported one
// missing sequence number, which turned out to be a row stored by a batch that
// committed just before the delete while its neighbours committed just after.
// Taking a watermark once the pipeline is running steadily removes that edge.
func distinctSeqRange(t *testing.T, topicPrefix string, above int) (low, high, distinct int) {
	t.Helper()
	conn := connectDB(t)
	var lo, hi, count *int64
	err := conn.QueryRow(context.Background(), `
		SELECT min(s.seq), max(s.seq), count(DISTINCT s.seq)
		FROM samples s JOIN topics t ON t.id = s.topic_id
		WHERE t.topic LIKE $1 AND s.seq > $2`, topicPrefix+"%", int64(above)).Scan(&lo, &hi, &count)
	if err != nil {
		t.Fatalf("read the sequence range under %s: %v", topicPrefix, err)
	}
	if lo == nil || hi == nil || count == nil {
		return 0, 0, 0
	}
	return int(*lo), int(*hi), int(*count)
}

// highestSeq is the largest sequence number stored so far, used as a watermark
// before a drill starts breaking things.
func highestSeq(t *testing.T, topicPrefix string) int {
	t.Helper()
	_, high, _ := distinctSeqRange(t, topicPrefix, 0)
	return high
}

// --- HTTP ------------------------------------------------------------------

func httpClient() *http.Client {
	// The stack is on localhost; an HTTP proxy in the environment must not be
	// consulted for it.
	return &http.Client{Timeout: 10 * time.Second, Transport: &http.Transport{Proxy: nil}}
}

func httpGet(t *testing.T, url string) (string, bool) {
	t.Helper()
	req, err := http.NewRequest("GET", url, nil)
	if err != nil {
		t.Fatalf("build request for %s: %v", url, err)
	}
	resp, err := httpClient().Do(req)
	if err != nil {
		return "", false
	}
	defer resp.Body.Close()
	if resp.StatusCode != 200 {
		return "", false
	}
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		return "", false
	}
	return string(body), true
}

// generatedCount is how many value changes the test server has applied, which
// is how many raw messages the gateway should have produced.
func generatedCount(t *testing.T) int {
	t.Helper()
	body, ok := httpGet(t, statsURL)
	if !ok {
		t.Fatalf("read %s (run `make stack-up`)", statsURL)
	}
	var stats struct {
		Changes int `json:"changes"`
	}
	if err := json.Unmarshal([]byte(body), &stats); err != nil {
		t.Fatalf("parse %s: %v (%s)", statsURL, err, body)
	}
	return stats.Changes
}

// gatewayMetric reads one value from the gateway's /metrics endpoint,
// reporting false while the endpoint is unreachable: a restarting container
// refuses connections for a moment and that is not a failure.
func gatewayMetric(t *testing.T, name string) (float64, bool) {
	t.Helper()
	body, ok := httpGet(t, metricsURL)
	if !ok {
		return 0, false
	}
	for _, line := range strings.Split(body, "\n") {
		if !strings.HasPrefix(line, name+" ") {
			continue
		}
		v, err := strconv.ParseFloat(strings.TrimSpace(strings.TrimPrefix(line, name+" ")), 64)
		if err != nil {
			return 0, false
		}
		return v, true
	}
	return 0, false
}

// historianMetric reads one value from the historian's /metrics endpoint,
// reporting false while it is unreachable.
func historianMetric(t *testing.T, name string) (float64, bool) {
	t.Helper()
	body, ok := httpGet(t, historianURL)
	if !ok {
		return 0, false
	}
	for _, line := range strings.Split(body, "\n") {
		if !strings.HasPrefix(line, name+" ") {
			continue
		}
		v, err := strconv.ParseFloat(strings.TrimSpace(strings.TrimPrefix(line, name+" ")), 64)
		if err != nil {
			return 0, false
		}
		return v, true
	}
	return 0, false
}

// --- toxiproxy -------------------------------------------------------------

// cutBrokerLink stalls everything the gateway sends to the broker without
// closing the connection, which is what a network that has gone away looks
// like to a client holding an open socket.
func cutBrokerLink(t *testing.T, name string) {
	t.Helper()
	body, _ := json.Marshal(map[string]any{
		"name":       name,
		"type":       "timeout",
		"stream":     "upstream",
		"toxicity":   1.0,
		"attributes": map[string]any{"timeout": 0},
	})
	req, err := http.NewRequest("POST", toxiproxyAPI+"/proxies/mosquitto/toxics",
		strings.NewReader(string(body)))
	if err != nil {
		t.Fatalf("build toxic request: %v", err)
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := httpClient().Do(req)
	if err != nil {
		t.Fatalf("add toxic (run `make stack-up`): %v", err)
	}
	defer resp.Body.Close()
	if resp.StatusCode >= 300 {
		t.Fatalf("add toxic: status %d", resp.StatusCode)
	}
	t.Cleanup(func() { restoreBrokerLink(t, name) })
}

func restoreBrokerLink(t *testing.T, name string) {
	t.Helper()
	req, err := http.NewRequest("DELETE", toxiproxyAPI+"/proxies/mosquitto/toxics/"+name, nil)
	if err != nil {
		return
	}
	resp, err := httpClient().Do(req)
	if err != nil {
		return
	}
	_ = resp.Body.Close()
}

// --- compose ---------------------------------------------------------------

// composeCmd is `docker compose` on the test stack: the product's file with the
// test overlay on top, as `make stack-up` starts it.
func composeCmd(args ...string) *exec.Cmd {
	return exec.Command("docker", append([]string{"compose",
		"-f", "../deploy/compose.yml", "-f", "../deploy/compose.test.yml"}, args...)...)
}

func compose(t *testing.T, args ...string) {
	t.Helper()
	cmd := composeCmd(args...)
	cmd.Env = append(os.Environ(),
		"SCENARIO="+currentScenario(),
		"GW_MQTT_URL="+currentBrokerURL())
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("docker compose %v: %v\n%s", args, err, out)
	}
}

var scenarioMu sync.Mutex
var scenarioInUse = "basic.json"

func currentScenario() string {
	scenarioMu.Lock()
	defer scenarioMu.Unlock()
	return scenarioInUse
}

// useScenario restarts the test server on a different scenario and restores
// the default afterwards, so a load drill does not change what later tests
// see.
func useScenario(t *testing.T, name string) {
	t.Helper()
	scenarioMu.Lock()
	previous := scenarioInUse
	scenarioInUse = name
	scenarioMu.Unlock()

	compose(t, "up", "-d", "--force-recreate", "testserver")
	waitForStats(t, 60*time.Second)

	t.Cleanup(func() {
		scenarioMu.Lock()
		scenarioInUse = previous
		scenarioMu.Unlock()
		compose(t, "up", "-d", "--force-recreate", "testserver")
		waitForStats(t, 60*time.Second)

		// The script and the gateway's configuration are one unit. A
		// configuration naming tags the running script does not define leaves
		// the gateway retrying forever, and a full suite run used to end
		// exactly that way: the odd-node-id test restored the scenario and
		// nothing restored the configuration, so the gateway sat logging
		// "StatusBadNodeIDUnknown" every thirty seconds and collected nothing.
		// `make test-integration` afterwards was measuring a dead stack.
		deployConfig(t, nextRevision(), previous)
	})
}

const (
	directBrokerURL  = "mqtts://mosquitto:8883"
	proxiedBrokerURL = "mqtts://toxiproxy:18883"
)

var brokerURLMu sync.Mutex
var brokerURLInUse = directBrokerURL

func currentBrokerURL() string {
	brokerURLMu.Lock()
	defer brokerURLMu.Unlock()
	return brokerURLInUse
}

// useProxiedBroker recreates the gateway with its broker link routed through
// toxiproxy, so a drill can stall it, and puts it back afterwards.
//
// Only the drill that needs a cuttable link pays for this. Proxying every
// connection halved throughput, 6,474 msg/s against 16,105 direct, and it is
// not how the gateway runs in production either.
func useProxiedBroker(t *testing.T) {
	t.Helper()
	brokerURLMu.Lock()
	brokerURLInUse = proxiedBrokerURL
	brokerURLMu.Unlock()

	compose(t, "up", "-d", "--force-recreate", "gateway")
	waitForGatewayHealthy(t, 3*time.Minute)

	t.Cleanup(func() {
		brokerURLMu.Lock()
		brokerURLInUse = directBrokerURL
		brokerURLMu.Unlock()
		compose(t, "up", "-d", "--force-recreate", "gateway")
		waitForGatewayHealthy(t, 3*time.Minute)
	})
}

// waitForGatewayHealthy waits until the gateway serves its metrics endpoint,
// which it only does once it has started.
func waitForGatewayHealthy(t *testing.T, timeout time.Duration) {
	t.Helper()
	waitFor(t, timeout, "the gateway to serve its metrics endpoint", func() bool {
		_, ok := gatewayMetric(t, "published_total")
		return ok
	})
}

func waitForStats(t *testing.T, timeout time.Duration) {
	t.Helper()
	waitFor(t, timeout, "the test server to report stats", func() bool {
		_, ok := httpGet(t, statsURL)
		return ok
	})
}

// --- configuration ---------------------------------------------------------

// scenarioTags is every node id a scenario serves, scripted tags first and
// then the generated ones, named as the test server names them.
func scenarioTags(t *testing.T, scenario string) []string {
	t.Helper()
	raw, err := os.ReadFile(filepath.Join(scenariosDir, scenario))
	if err != nil {
		t.Fatalf("read scenario %s: %v", scenario, err)
	}
	var doc struct {
		Tags []struct {
			NodeID string `json:"node_id"`
		} `json:"tags"`
		Generators []struct {
			Prefix string `json:"prefix"`
			Count  int    `json:"count"`
		} `json:"generators"`
	}
	if err := json.Unmarshal(raw, &doc); err != nil {
		t.Fatalf("parse scenario %s: %v", scenario, err)
	}

	var tags []string
	for _, tag := range doc.Tags {
		tags = append(tags, tag.NodeID)
	}
	for _, g := range doc.Generators {
		for i := 1; i <= g.Count; i++ {
			tags = append(tags, fmt.Sprintf("%s%04d", g.Prefix, i))
		}
	}
	if len(tags) == 0 {
		t.Fatalf("scenario %s declares no tags", scenario)
	}
	return tags
}

// Revision bookkeeping for the whole suite.
//
// issued is the highest number nextRevision has handed out; deployed is the
// highest a test has actually published. They are separate because a test may
// publish a revision it did not get from nextRevision, and both have to stay
// ahead of the gateway.
var (
	revisionMu       sync.Mutex
	revisionIssued   = time.Now().Unix() * 1000
	revisionDeployed int64
)

// nextRevision is a revision certainly higher than any a previous run left in
// the retained desired message, and higher than anything this run has already
// deployed. The gateway ignores a revision at or below the one in effect, by
// design, so a stale number is not a small problem: the deploy silently never
// happens and the wait for it burns its whole timeout.
//
// Strictly increasing within a run, not merely second-resolution. Two
// deployConfig calls in the same wall-clock second used to produce the same
// number, and useScenario's cleanup redeploys, so that was one fast test away.
//
// Second-resolution did hide a second problem, which making it monotonic
// exposed: a test that derives a revision by arithmetic -- `bad := good + 1`
// -- hands the gateway a number this counter never issued, and the next
// nextRevision then returns one the gateway has already moved past. That cost
// a full suite run, with the broker outage drill waiting out 120 s for
// revision ...003 while ...004 was in effect. So nextRevision is not the only
// thing that moves the floor: claimRevision moves it too, which makes derived
// revisions safe and a stale one loud.
func nextRevision() int {
	revisionMu.Lock()
	defer revisionMu.Unlock()
	revisionIssued++
	if revisionIssued <= revisionDeployed {
		revisionIssued = revisionDeployed + 1
	}
	return int(revisionIssued)
}

// claimRevision records a revision about to be published, and fails the test
// now if the gateway would ignore it. Every deploy goes through here, so that
// this failure reads as what it is instead of as a timeout two tests later.
func claimRevision(t *testing.T, revision int) {
	t.Helper()
	revisionMu.Lock()
	defer revisionMu.Unlock()

	if int64(revision) <= revisionDeployed {
		t.Fatalf("revision %d is not above %d, which has already been deployed. "+
			"The gateway ignores a revision at or below the one in effect, so "+
			"this deploy would never be applied and the wait for it would time "+
			"out. Get revisions from nextRevision() rather than deriving them.",
			revision, revisionDeployed)
	}
	revisionDeployed = int64(revision)
	if int64(revision) > revisionIssued {
		revisionIssued = int64(revision)
	}
}

// deployConfig publishes a desired configuration covering a scenario's tags
// and waits for the gateway to report it applied.
func deployConfig(t *testing.T, revision int, scenario string) {
	t.Helper()
	claimRevision(t, revision)
	tags := scenarioTags(t, scenario)

	cfg := map[string]any{
		"revision":   revision,
		"gateway_id": gatewayID,
		"sources": []any{map[string]any{
			"source_id": sourceID,
			"protocol":  "opcua",
			"opcua": map[string]any{
				"endpoint":             "opc.tcp://testserver:4840",
				"security_policy":      "None",
				"security_mode":        "None",
				"tags":                 tags,
				"sampling_interval_ms": 0,
				"queue_size":           100,
			},
		}},
	}
	payload, err := json.Marshal(cfg)
	if err != nil {
		t.Fatalf("encode desired config: %v", err)
	}

	pub := connect(t, "tester", fmt.Sprintf("deployer-%d", time.Now().UnixNano()), true)
	if code := publishPayload(t, pub, desiredTopic, payload, true); code >= 0x80 {
		t.Fatalf("publishing desired config: reason 0x%02x", code)
	}
	waitForReport(t, revision, "applied", 120*time.Second)
}

// waitForReport waits for the gateway's retained report to show an outcome.
//
// One subscription for the whole wait. The previous version opened a fresh TLS
// connection and MQTT session on every 500 ms poll -- up to 240 of them per
// call, each one a handshake and three lines in the broker log, which is the
// log a drill is read from. config/<gw>/reported is retained, so a single
// subscription is handed the current value at once and every update after it.
func waitForReport(t *testing.T, revision int, status string, timeout time.Duration) {
	t.Helper()

	var mu sync.Mutex
	var lastRev int
	var lastStatus, lastErr string
	done := make(chan struct{})
	var once sync.Once

	subscribeJSON(t, reportedTopic, fmt.Sprintf("report-reader-%d", time.Now().UnixNano()),
		func(_ string, payload []byte) {
			var r struct {
				Revision int    `json:"revision"`
				Status   string `json:"status"`
				Error    string `json:"error"`
			}
			// A zero-length payload is how a retained message is cleared, and
			// every subscriber receives one. It is not a report.
			if err := json.Unmarshal(payload, &r); err != nil {
				return
			}
			mu.Lock()
			lastRev, lastStatus, lastErr = r.Revision, r.Status, r.Error
			mu.Unlock()
			if r.Revision == revision && r.Status == status {
				once.Do(func() { close(done) })
			}
		})

	select {
	case <-done:
		return
	case <-time.After(timeout):
	}

	mu.Lock()
	defer mu.Unlock()
	t.Fatalf("%s did not report revision %d as %q within %s "+
		"(last seen revision %d, status %q, error %q)",
		reportedTopic, revision, status, timeout, lastRev, lastStatus, lastErr)
}

// --- waiting ---------------------------------------------------------------

// waitDepthZero waits until the gateway reports an empty buffer, which is how
// a drill knows a backlog has been published.
//
// It reads the gateway's own /metrics endpoint rather than its metrics topic.
// The topic would be more faithful, and TestSustained1000PerSecond does judge
// the gateway by it, but a subscriber here has to survive the broker being
// stopped and started mid-drill: a plain MQTT session dropped while the broker
// settles stays dead and the helper then waits out its whole timeout seeing
// nothing, which is how the first run of the broker outage drill failed. The
// HTTP endpoint has no session to lose, and gatewayMetric already treats an
// unreachable endpoint as "not yet".
func waitDepthZero(t *testing.T, timeout time.Duration) {
	t.Helper()
	waitFor(t, timeout, "the gateway's buffer to reach zero", func() bool {
		depth, ok := gatewayMetric(t, "buffer_depth")
		return ok && depth == 0
	})
}

func waitFor(t *testing.T, timeout time.Duration, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(500 * time.Millisecond)
	}
	t.Fatalf("timed out after %s waiting for %s", timeout, what)
}

// envDuration reads a duration from the environment, so the long runs the plan
// asks for can be made by hand without editing code.
func envDuration(t *testing.T, name string, def time.Duration) time.Duration {
	t.Helper()
	raw := os.Getenv(name)
	if raw == "" {
		return def
	}
	d, err := time.ParseDuration(raw)
	if err != nil {
		t.Fatalf("%s %q is not a duration: %v", name, raw, err)
	}
	return d
}

// outageDuration is how long a drill breaks something. E2E_OUTAGE overrides
// it, so the one-hour broker outage can be run by hand.
func outageDuration(t *testing.T, def time.Duration) time.Duration {
	t.Helper()
	return envDuration(t, "E2E_OUTAGE", def)
}

// encodeNodeID is the gateway's own topic encoding, imported rather than
// reimplemented: a second copy here would drift from the one the gateway
// publishes with and the drills would stop checking anything.
func encodeNodeID(nodeID string) string {
	return topic.EncodeNodeID(nodeID)
}

// --- the modelling engine ---------------------------------------------------

const modellingMetricsURL = "http://localhost:9104/metrics"
const modellingHealthURL = "http://localhost:9104/healthz"

// modellingMetric reads one figure from the engine's /metrics endpoint,
// reporting false while it is unreachable.
func modellingMetric(t *testing.T, name string) (float64, bool) {
	t.Helper()
	body, ok := httpGet(t, modellingMetricsURL)
	if !ok {
		return 0, false
	}
	for _, line := range strings.Split(body, "\n") {
		if !strings.HasPrefix(line, name+" ") {
			continue
		}
		v, err := strconv.ParseFloat(strings.TrimSpace(strings.TrimPrefix(line, name+" ")), 64)
		if err != nil {
			return 0, false
		}
		return v, true
	}
	return 0, false
}

// mustModellingMetric is for figures that exist whenever the engine is up.
func mustModellingMetric(t *testing.T, name string) float64 {
	t.Helper()
	v, ok := modellingMetric(t, name)
	if !ok {
		t.Fatalf("could not read %s from the engine's /metrics", name)
	}
	return v
}

// waitModellingReady waits for the engine's /healthz to answer 200, which it
// does only once a model has loaded, and through a replay.
func waitModellingReady(t *testing.T, timeout time.Duration) {
	t.Helper()
	waitFor(t, timeout, "the modelling engine to report healthy", func() bool {
		_, ok := httpGet(t, modellingHealthURL)
		return ok
	})
}

// waitModellingSettled waits until the engine is demonstrably doing its job,
// which /healthz alone does not say: it answers 200 as soon as a model has
// loaded, before the engine has resubscribed, and a drill that began then
// inherited whatever the broker had queued for it. Settled is: models loaded,
// no replay running, and a marker published to a topic no model maps has made
// the round trip, which shows the subscription is live and the processing task
// is draining it; and then the queue stays at zero for three seconds, so what
// the broker handed over on reconnecting (retained messages, the persistent
// session's backlog) has been taken.
func waitModellingSettled(t *testing.T) {
	t.Helper()
	waitModellingReady(t, 2*time.Minute)
	waitFor(t, 2*time.Minute, "the engine to load its models", func() bool {
		n, ok := modellingMetric(t, "models_loaded")
		r, _ := modellingMetric(t, "replaying")
		return ok && n >= 1 && r == 0
	})
	pub := connect(t, "tester", fmt.Sprintf("marker-%d", time.Now().UnixNano()), true)
	before := mustModellingMetric(t, "raw_unmapped_total")
	seq := 0
	waitFor(t, 2*time.Minute, "a marker to make the round trip through the engine", func() bool {
		seq++
		publishPayload(t, pub, "raw/e2e-marker/none/ns=0;s=Ping",
			rawEnvelope(seq, "Int32", time.Now(), seq), false)
		time.Sleep(300 * time.Millisecond)
		v, ok := modellingMetric(t, "raw_unmapped_total")
		return ok && v > before
	})
	// waitFor reads, then sleeps 500 ms, so N consecutive empty readings span
	// (N-1) * 500 ms: seven of them is the three seconds this guard is meant
	// to be. It was three readings, which is one second, and then six, which
	// is two and a half -- long enough to pass, and the margin is the whole
	// point.
	const quietPolls = 7
	quiet := 0
	waitFor(t, 2*time.Minute, "the engine's queue to be empty for three seconds", func() bool {
		q, ok := modellingMetric(t, "queue_depth")
		if ok && q == 0 {
			quiet++
		} else {
			quiet = 0
		}
		return quiet >= quietPolls
	})
}

// restartModelling restarts the engine, which re-reads the models table: that
// is the only way a model seeded by a test is loaded.
func restartModelling(t *testing.T) {
	t.Helper()
	compose(t, "restart", "modelling")
	waitModellingSettled(t)
}

// withModellingStopped runs fn while the engine is not running, then starts
// it. State that is to be cleared has to be cleared this way. The engine writes
// a final checkpoint as it shuts down, so a row deleted while it is still
// running is written straight back, and a drill that thought it was starting
// clean restored the last run's rule state instead: its events never fired,
// because every rule believed it had already seen the value.
func withModellingStopped(t *testing.T, fn func()) {
	t.Helper()
	compose(t, "stop", "modelling")
	fn()
	compose(t, "start", "modelling")
	waitModellingSettled(t)
}

// --- models seeded by a test ------------------------------------------------

// attrSpec, ruleSpec and kpiSpec carry the JSON columns exactly as the engine
// stores them, so a test model is written in the same vocabulary as a fixture.
type attrSpec struct {
	ID        int
	Path      string
	RawTopic  string
	Gateway   string
	Source    string
	Kind      string
	Transform string // JSON; empty means {"kind":"none"}
	Unit      string
}

type ruleSpec struct {
	ID    int
	Attr  int
	Kind  string // JSON
	Event string
}

type kpiSpec struct {
	ID     int
	Path   string
	Kind   string
	Inputs string // JSON
	Unit   string
}

type modelSpec struct {
	Revision string
	Root     string
	TZ       string
	Starts   []string // local times, "15:04:05"; empty is the default 24 h shift
	Attrs    []attrSpec
	Rules    []ruleSpec
	KPIs     []kpiSpec
}

// seedModel writes a model into the engine's tables, in one transaction as the
// engine's own seeding does, and removes it again when the test ends.
//
// The engine reads models at boot, so the caller restarts it. The cleanup
// removes the model and its checkpoint and restarts the engine again, so a
// drill's model neither keeps running nor leaves state a later run would
// restore.
func seedModel(t *testing.T, m modelSpec) {
	t.Helper()
	conn := connectDB(t)
	ctx := context.Background()

	if err := dropModelRows(ctx, conn, m.Revision); err != nil {
		t.Fatalf("clear any earlier %s: %v", m.Revision, err)
	}
	tx, err := conn.Begin(ctx)
	if err != nil {
		t.Fatalf("begin seeding %s: %v", m.Revision, err)
	}
	defer func() { _ = tx.Rollback(ctx) }()

	steps := []struct {
		sql  string
		args []any
	}{
		{`INSERT INTO models (revision, root) VALUES ($1, $2)`, []any{m.Revision, m.Root}},
		{`INSERT INTO model_shifts (model_revision, tz, starts) VALUES ($1, $2, $3::time[])`,
			[]any{m.Revision, m.TZ, append([]string{}, m.Starts...)}},
	}
	for _, a := range m.Attrs {
		transform := a.Transform
		if transform == "" {
			transform = `{"kind":"none"}`
		}
		var unit any
		if a.Unit != "" {
			unit = a.Unit
		}
		steps = append(steps, struct {
			sql  string
			args []any
		}{`INSERT INTO model_attributes
			(model_revision, id, path, raw_topic, gateway, source, kind, transform, unit)
			VALUES ($1,$2,$3,$4,$5,$6,$7,$8::jsonb,$9)`,
			[]any{m.Revision, a.ID, a.Path, a.RawTopic, a.Gateway, a.Source, a.Kind, transform, unit}})
	}
	for _, r := range m.Rules {
		steps = append(steps, struct {
			sql  string
			args []any
		}{`INSERT INTO model_rules (model_revision, id, attr, kind, event)
			VALUES ($1,$2,$3,$4::jsonb,$5)`,
			[]any{m.Revision, r.ID, r.Attr, r.Kind, r.Event}})
	}
	for _, k := range m.KPIs {
		var unit any
		if k.Unit != "" {
			unit = k.Unit
		}
		steps = append(steps, struct {
			sql  string
			args []any
		}{`INSERT INTO model_kpis (model_revision, id, path, kind, inputs, unit)
			VALUES ($1,$2,$3,$4,$5::jsonb,$6)`,
			[]any{m.Revision, k.ID, k.Path, k.Kind, k.Inputs, unit}})
	}
	for _, s := range steps {
		if _, err := tx.Exec(ctx, s.sql, s.args...); err != nil {
			t.Fatalf("seed %s: %v\n%s", m.Revision, err, s.sql)
		}
	}
	if err := tx.Commit(ctx); err != nil {
		t.Fatalf("commit %s: %v", m.Revision, err)
	}

	t.Cleanup(func() {
		withModellingStopped(t, func() {
			conn := connectDB(t)
			if err := dropModelRows(context.Background(), conn, m.Revision); err != nil {
				t.Errorf("remove %s: %v", m.Revision, err)
			}
		})
	})
}

func dropModelRows(ctx context.Context, conn *pgx.Conn, revision string) error {
	// Children cascade from models. The checkpoint is keyed by revision and
	// has no foreign key.
	if _, err := conn.Exec(ctx, `DELETE FROM models WHERE revision = $1`, revision); err != nil {
		return err
	}
	_, err := conn.Exec(ctx, `DELETE FROM engine_checkpoints WHERE model = $1`, revision)
	return err
}

// wipeStored deletes stored rows whose topic matches any LIKE pattern. A drill
// that computes an oracle from `samples` needs the table to hold only its own
// rows, and the engine replays whatever it finds there at boot.
func wipeStored(t *testing.T, patterns ...string) {
	t.Helper()
	conn := connectDB(t)
	_, err := conn.Exec(context.Background(), `
		DELETE FROM samples s USING topics t
		WHERE t.id = s.topic_id AND t.topic LIKE ANY($1)`, patterns)
	if err != nil {
		t.Fatalf("clear stored rows %v: %v", patterns, err)
	}
}

// wipeCheckpoints removes saved engine state for revisions, so the next boot
// starts clean and replays from `samples`.
func wipeCheckpoints(t *testing.T, revisions ...string) {
	t.Helper()
	conn := connectDB(t)
	if _, err := conn.Exec(context.Background(),
		`DELETE FROM engine_checkpoints WHERE model = ANY($1)`, revisions); err != nil {
		t.Fatalf("clear checkpoints %v: %v", revisions, err)
	}
}

// clearRetained empties retained topics so a watcher is not handed a value an
// earlier run left behind.
func clearRetained(t *testing.T, topics []string) {
	t.Helper()
	c := connect(t, "tester", fmt.Sprintf("clearer-%d", time.Now().UnixNano()), true)
	for _, topic := range topics {
		if code := publishPayload(t, c, topic, nil, true); code >= 0x80 {
			t.Fatalf("clearing retained %s: reason 0x%02x", topic, code)
		}
	}
}

// --- raw messages, written by a test ---------------------------------------

// rawEnvelope is a gateway's raw message, as the schema defines it.
func rawEnvelope(value any, typ string, ts time.Time, seq int) []byte {
	b, err := json.Marshal(map[string]any{
		"value":   value,
		"type":    typ,
		"quality": "good",
		"ts":      ts.UTC().Format("2006-01-02T15:04:05.000Z"),
		"gw_ts":   time.Now().UTC().Format("2006-01-02T15:04:05.000Z"),
		"seq":     seq,
	})
	if err != nil {
		panic(err)
	}
	return b
}

// --- watching the tree ------------------------------------------------------

// seenMessage is one message a tree watcher received. Retain is the flag the
// publisher set: the watcher subscribes with Retain As Published, because a
// broker otherwise clears the flag on every live delivery and a test could
// not tell a retained publish from an unretained one.
type seenMessage struct {
	Topic   string
	Payload []byte
	Retain  bool
	At      time.Time
}

type treeWatcher struct {
	mu   sync.Mutex
	msgs []seenMessage
}

func (w *treeWatcher) all() []seenMessage {
	w.mu.Lock()
	defer w.mu.Unlock()
	return append([]seenMessage(nil), w.msgs...)
}

// unsEnvelope is the part of a UNS message a test reads.
type unsEnvelope struct {
	Value   json.RawMessage `json:"value"`
	Quality string          `json:"quality"`
	TS      time.Time       `json:"ts"`
	Source  string          `json:"source"`
	Model   string          `json:"model"`
	Seq     int64           `json:"seq"`
	Unit    string          `json:"unit"`
}

func (m seenMessage) env(t *testing.T) unsEnvelope {
	t.Helper()
	var e unsEnvelope
	if err := json.Unmarshal(m.Payload, &e); err != nil {
		t.Fatalf("%s is not a UNS envelope: %v (%s)", m.Topic, err, m.Payload)
	}
	return e
}

func (e unsEnvelope) number(t *testing.T) float64 {
	t.Helper()
	var f float64
	if err := json.Unmarshal(e.Value, &f); err != nil {
		t.Fatalf("value %s is not a number: %v", e.Value, err)
	}
	return f
}

// watchTree subscribes to filter and records everything, with the retain flag
// the publisher used. It reconnects and resubscribes on its own, so it
// survives a broker outage; what is published while it is disconnected it
// cannot see, and the drills that stop the broker read `samples` for that.
func watchTree(t *testing.T, filter, clientID string) *treeWatcher {
	t.Helper()
	w := &treeWatcher{}
	u, err := url.Parse("mqtts://" + brokerAddr)
	if err != nil {
		t.Fatal(err)
	}
	tlsCfg, err := mqtt.TLSConfig(
		filepath.Join(certsOut, "ca.crt"),
		filepath.Join(certsOut, "tester.crt"),
		filepath.Join(certsOut, "tester.key"))
	if err != nil {
		t.Fatalf("watcher TLS: %v", err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)

	cfg := autopaho.ClientConfig{
		ServerUrls:                    []*url.URL{u},
		TlsCfg:                        tlsCfg,
		KeepAlive:                     20,
		CleanStartOnInitialConnection: true,
		SessionExpiryInterval:         60,
		ConnectTimeout:                10 * time.Second,
		OnConnectionUp: func(cm *autopaho.ConnectionManager, _ *paho.Connack) {
			sctx, scancel := context.WithTimeout(context.Background(), 20*time.Second)
			defer scancel()
			_, _ = cm.Subscribe(sctx, &paho.Subscribe{Subscriptions: []paho.SubscribeOptions{
				{Topic: filter, QoS: 1, RetainAsPublished: true},
			}})
		},
		ClientConfig: paho.ClientConfig{ClientID: clientID},
	}
	cfg.OnPublishReceived = []func(paho.PublishReceived) (bool, error){
		func(pr paho.PublishReceived) (bool, error) {
			w.mu.Lock()
			w.msgs = append(w.msgs, seenMessage{
				Topic:   pr.Packet.Topic,
				Payload: append([]byte(nil), pr.Packet.Payload...),
				Retain:  pr.Packet.Retain,
				At:      time.Now(),
			})
			w.mu.Unlock()
			return true, nil
		},
	}
	cm, err := autopaho.NewConnection(ctx, cfg)
	if err != nil {
		t.Fatalf("watch %s: %v", filter, err)
	}
	waitCtx, waitCancel := context.WithTimeout(ctx, 30*time.Second)
	defer waitCancel()
	if err := cm.AwaitConnection(waitCtx); err != nil {
		t.Fatalf("watch %s: no connection: %v", filter, err)
	}
	t.Cleanup(func() {
		dctx, dcancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer dcancel()
		_ = cm.Disconnect(dctx)
	})
	return w
}

// retainedNow reads what the broker holds, retained, under filter: a fresh
// subscriber's first messages, which is what a dashboard opening now would see.
func retainedNow(t *testing.T, filter string) map[string]seenMessage {
	t.Helper()
	w := watchTree(t, filter, fmt.Sprintf("retained-%d", time.Now().UnixNano()))
	// Retained messages arrive straight after the subscription is acknowledged.
	time.Sleep(2 * time.Second)
	got := map[string]seenMessage{}
	for _, m := range w.all() {
		got[m.Topic] = m
	}
	return got
}
