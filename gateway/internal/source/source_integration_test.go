//go:build integration

package source

import (
	"context"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"sync"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
)

// testServerBinary is built by `make test-integration` before these run.
func testServerBinary(t *testing.T) string {
	t.Helper()
	path := filepath.Join("..", "..", "..", "engine", "target", "release", "opcua-testserver")
	if _, err := os.Stat(path); err != nil {
		t.Fatalf("the scripted OPC UA server is not built (%v).\n"+
			"Run `make test-integration`, which builds it first, or\n"+
			"`cd engine && cargo build --release -p opcua-testserver`.", err)
	}
	abs, err := filepath.Abs(path)
	if err != nil {
		t.Fatalf("resolve %s: %v", path, err)
	}
	return abs
}

func scenarioPath(t *testing.T, name string) string {
	t.Helper()
	abs, err := filepath.Abs(filepath.Join("..", "..", "..", "testdata", "scenarios", name))
	if err != nil {
		t.Fatalf("resolve scenario %s: %v", name, err)
	}
	return abs
}

// freePort asks the operating system for an unused port. The window between
// release and the server binding it is small, and a fixed port would collide
// between parallel tests.
func freePort(t *testing.T) int {
	t.Helper()
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("find a free port: %v", err)
	}
	port := l.Addr().(*net.TCPAddr).Port
	if err := l.Close(); err != nil {
		t.Fatalf("release port %d: %v", port, err)
	}
	return port
}

type testServer struct {
	t        *testing.T
	binary   string
	scenario string
	port     int
	args     []string
	cmd      *exec.Cmd
}

// startServer runs the scripted server and waits until its port accepts.
func startServer(t *testing.T, scenario string, extra ...string) *testServer {
	t.Helper()
	s := &testServer{
		t:        t,
		binary:   testServerBinary(t),
		scenario: scenarioPath(t, scenario),
		port:     freePort(t),
		args:     extra,
	}
	s.start()
	t.Cleanup(s.stop)
	return s
}

func (s *testServer) start() {
	s.t.Helper()
	pki := filepath.Join(s.t.TempDir(), fmt.Sprintf("pki-%d", s.port))
	args := append([]string{
		"--scenario", s.scenario,
		"--port", fmt.Sprint(s.port),
		"--pki-dir", pki,
	}, s.args...)

	cmd := exec.Command(s.binary, args...)
	cmd.Stdout = os.Stderr
	cmd.Stderr = os.Stderr
	if err := cmd.Start(); err != nil {
		s.t.Fatalf("start the test server: %v", err)
	}
	s.cmd = cmd
	s.waitReady()
}

func (s *testServer) waitReady() {
	s.t.Helper()
	deadline := time.Now().Add(30 * time.Second)
	for time.Now().Before(deadline) {
		conn, err := net.DialTimeout("tcp", s.endpointHostPort(), time.Second)
		if err == nil {
			_ = conn.Close()
			return
		}
		time.Sleep(100 * time.Millisecond)
	}
	s.t.Fatalf("the test server did not listen on %s within 30 s", s.endpointHostPort())
}

func (s *testServer) endpointHostPort() string {
	return fmt.Sprintf("127.0.0.1:%d", s.port)
}

func (s *testServer) endpoint() string {
	return fmt.Sprintf("opc.tcp://localhost:%d/", s.port)
}

func (s *testServer) stop() {
	if s.cmd == nil || s.cmd.Process == nil {
		return
	}
	_ = s.cmd.Process.Kill()
	_, _ = s.cmd.Process.Wait()
	s.cmd = nil
}

// restart stops the server and brings it back on the same port, which is what
// an OPC UA server restart or a PLC going to STOP and back looks like.
func (s *testServer) restart() {
	s.stop()
	s.start()
}

// collector records samples and state changes from a running source.
type collector struct {
	mu      sync.Mutex
	samples []Sample
	states  []bool
	at      time.Time // when the last state began, as the supervisor keeps it
}

func (c *collector) state(_ string, connected bool, _ string, at time.Time) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if n := len(c.states); n == 0 || c.states[n-1] != connected {
		c.at = at
	}
	c.states = append(c.states, connected)
}

func (c *collector) add(s Sample) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.samples = append(c.samples, s)
}

func (c *collector) forNode(nodeID string) []Sample {
	c.mu.Lock()
	defer c.mu.Unlock()
	var out []Sample
	for _, s := range c.samples {
		if s.Address == nodeID {
			out = append(out, s)
		}
	}
	return out
}

func (c *collector) count() int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return len(c.samples)
}

func (c *collector) lastState() (bool, bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if len(c.states) == 0 {
		return false, false
	}
	return c.states[len(c.states)-1], true
}

// run starts a source against the server and collects everything it reports
// until the test ends.
func run(t *testing.T, cfg contracts.Source, allowInsecure bool) *collector {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)

	c := &collector{}
	samples := make(chan Sample, 65536)
	done := make(chan struct{})

	go func() {
		defer close(done)
		if err := (Driver{AllowInsecure: allowInsecure}).Run(ctx, cfg, samples, c.state); err != nil {
			t.Logf("source stopped: %v", err)
		}
	}()
	go func() {
		for {
			select {
			case s := <-samples:
				c.add(s)
			case <-ctx.Done():
				return
			}
		}
	}()
	t.Cleanup(func() {
		cancel()
		select {
		case <-done:
		case <-time.After(10 * time.Second):
			t.Error("the source did not stop within 10 s of its context being cancelled")
		}
	})
	return c
}

func insecureConfig(s *testServer, tags []string, samplingMs, queue int) contracts.Source {
	return contracts.Source{
		SourceId: "plc1",
		Protocol: contracts.SourceProtocolOpcua,
		Opcua: &contracts.OpcuaSettings{
			Endpoint:           s.endpoint(),
			SecurityPolicy:     contracts.OpcuaSettingsSecurityPolicyNone,
			SecurityMode:       contracts.OpcuaSettingsSecurityModeNone,
			Tags:               tags,
			SamplingIntervalMs: samplingMs,
			QueueSize:          queue,
		},
	}
}

// waitFor polls until cond holds, so a test waits only as long as it must.
func waitFor(t *testing.T, timeout time.Duration, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(100 * time.Millisecond)
	}
	t.Fatalf("timed out after %s waiting for %s", timeout, what)
}

// --- tests -----------------------------------------------------------------

func TestSubscribeReceivesScriptedChanges(t *testing.T) {
	server := startServer(t, "basic.json")
	c := run(t, insecureConfig(server, []string{
		"ns=2;s=Machine.Running",
		"ns=2;s=Machine.Temperature",
		"ns=2;s=Machine.State",
	}, 0, 100), true)

	waitFor(t, 20*time.Second, "samples from all three tags", func() bool {
		return len(c.forNode("ns=2;s=Machine.Running")) > 0 &&
			len(c.forNode("ns=2;s=Machine.Temperature")) > 0 &&
			len(c.forNode("ns=2;s=Machine.State")) > 0
	})

	// The scripted booleans must actually change, not just arrive once.
	waitFor(t, 20*time.Second, "Machine.Running to take both values", func() bool {
		seen := map[bool]bool{}
		for _, s := range c.forNode("ns=2;s=Machine.Running") {
			if v, ok := s.Value.(bool); ok {
				seen[v] = true
			}
		}
		return seen[true] && seen[false]
	})

	for _, s := range c.forNode("ns=2;s=Machine.Temperature") {
		if s.DataType != "Double" {
			t.Errorf("Machine.Temperature reported type %q, want Double", s.DataType)
		}
	}
}

// The scenario's part count is 2^53+1, which a float cannot hold. It must
// arrive from the server as an exact int64, or the pipeline's exactness
// guarantee starts out already broken.
func TestSubscribeKeepsInt64Exact(t *testing.T) {
	server := startServer(t, "basic.json")
	c := run(t, insecureConfig(server, []string{"ns=2;s=Machine.PartCount"}, 0, 100), true)

	waitFor(t, 20*time.Second, "a part count sample", func() bool {
		return len(c.forNode("ns=2;s=Machine.PartCount")) > 0
	})

	for _, s := range c.forNode("ns=2;s=Machine.PartCount") {
		if s.DataType != "Int64" {
			t.Errorf("reported type %q, want Int64", s.DataType)
		}
		v, ok := s.Value.(int64)
		if !ok {
			t.Fatalf("value arrived as %T, want int64", s.Value)
		}
		if v != 9007199254740993 && v != 9007199254740994 {
			t.Errorf("value = %d, want one of the scripted 9007199254740993 or "+
				"9007199254740994", v)
		}
	}
}

// A 20 ms pulse is shorter than any sane sampling interval. It only survives
// if the monitored item's queue holds it, which is why queue_size is set and
// DiscardOldest is false. Missing it would mean missing a reject event.
func TestShortPulseNotMissed(t *testing.T) {
	server := startServer(t, "pulses.json")
	c := run(t, insecureConfig(server, []string{"ns=2;s=Reject.Cylinder"}, 0, 100), true)

	// The scenario pulses every 2 s, so 10 s holds about five pulses.
	var trues, falses int
	waitFor(t, 25*time.Second, "both transitions of five pulses", func() bool {
		trues, falses = 0, 0
		for _, s := range c.forNode("ns=2;s=Reject.Cylinder") {
			v, ok := s.Value.(bool)
			if !ok {
				continue
			}
			if v {
				trues++
			} else {
				falses++
			}
		}
		return trues >= 5 && falses >= 5
	})
	t.Logf("saw %d rising and %d falling edges", trues, falses)
}

// An OPC UA server restart, or a PLC put into STOP and back, must not end the
// gateway's work: health has to show the source down and then up, and samples
// have to resume.
func TestReconnectAfterServerRestart(t *testing.T) {
	server := startServer(t, "basic.json")
	c := run(t, insecureConfig(server, []string{"ns=2;s=Machine.Running"}, 0, 100), true)

	waitFor(t, 20*time.Second, "the source to connect", func() bool {
		up, ok := c.lastState()
		return ok && up
	})
	before := c.count()

	stopped := time.Now()
	server.stop()
	waitFor(t, 30*time.Second, "the source to report itself disconnected", func() bool {
		up, ok := c.lastState()
		return ok && !up
	})
	c.mu.Lock()
	since := c.at
	c.mu.Unlock()
	if since.Before(stopped) {
		t.Errorf("disconnected since %s, which is before the server stopped at %s", since, stopped)
	}

	server.start()
	waitFor(t, 35*time.Second, "the source to reconnect", func() bool {
		up, ok := c.lastState()
		return ok && up
	})
	waitFor(t, 20*time.Second, "samples to resume", func() bool {
		return c.count() > before
	})
}

// Basic256Sha256 with Sign and Encrypt and a username is how the gateway talks
// to a real PLC. A wrong password must fail cleanly rather than crash or hang.
func TestSecureSessionWithUser(t *testing.T) {
	const user, password = "uns_reader", "correct-password"
	server := startServer(t, "basic.json",
		"--security", "basic256sha256",
		"--user", user+":"+password)

	t.Setenv("PLC1_PW", password)
	username := user
	passwordEnv := "PLC1_PW"
	cfg := contracts.Source{
		SourceId: "plc1",
		Protocol: contracts.SourceProtocolOpcua,
		Opcua: &contracts.OpcuaSettings{
			Endpoint:           server.endpoint(),
			SecurityPolicy:     contracts.OpcuaSettingsSecurityPolicyBasic256Sha256,
			SecurityMode:       contracts.OpcuaSettingsSecurityModeSignAndEncrypt,
			Tags:               []string{"ns=2;s=Machine.Running"},
			Username:           &username,
			PasswordEnv:        &passwordEnv,
			SamplingIntervalMs: 0,
			QueueSize:          100,
		},
	}

	good := run(t, cfg, false)
	waitFor(t, 30*time.Second, "a secured session with the right password", func() bool {
		return good.count() > 0
	})

	t.Run("wrong password", func(t *testing.T) {
		t.Setenv("PLC1_PW", "wrong-password")
		bad := run(t, cfg, false)

		// Give it long enough to have tried and failed more than once.
		time.Sleep(8 * time.Second)
		if n := bad.count(); n != 0 {
			t.Errorf("a wrong password produced %d samples, want none", n)
		}
		if up, ok := bad.lastState(); ok && up {
			t.Error("a wrong password reported the source as connected")
		}
	})
}

// A tag the server rejects must cost that tag and nothing else.
//
// Every rejected result used to fail the whole session, so one mistyped or
// renamed node id stopped the other 999 tags: the gateway retried forever and
// collected nothing, logging "StatusBadNodeIDUnknown" every thirty seconds.
// That is not only an operator typo -- a PLC program can change under a
// configuration that was valid when it was deployed.
func TestOneRejectedTagDoesNotStopTheOthers(t *testing.T) {
	server := startServer(t, "basic.json")
	c := run(t, insecureConfig(server, []string{
		"ns=2;s=Machine.Running",
		"ns=9;s=Does.Not.Exist",
		"ns=two;s=Not.A.Node.Id",
		"ns=2;s=Machine.Temperature",
	}, 0, 100), true)

	waitFor(t, 20*time.Second, "samples from both tags that do exist", func() bool {
		return len(c.forNode("ns=2;s=Machine.Running")) > 0 &&
			len(c.forNode("ns=2;s=Machine.Temperature")) > 0
	})

	// And the source reports itself connected, rather than cycling through
	// retries because of the one tag it cannot have.
	if connected, ok := c.lastState(); !ok || !connected {
		t.Errorf("source state is %v (reported=%v), want connected: a rejected "+
			"tag must not take the session down", connected, ok)
	}
	if got := c.forNode("ns=9;s=Does.Not.Exist"); len(got) != 0 {
		t.Errorf("the rejected tag produced %d samples, want none", len(got))
	}
}

// A source where nothing can be collected is a failure, not a quiet success.
func TestEveryTagRejectedFailsTheSource(t *testing.T) {
	server := startServer(t, "basic.json")
	cfg := insecureConfig(server, []string{"ns=9;s=Nope.One", "ns=two;s=Nope.Two"}, 0, 100)
	c := run(t, cfg, true)

	// It must not report itself connected: there is nothing to collect, and an
	// operator reading health needs to see that.
	deadline := time.Now().Add(15 * time.Second)
	for time.Now().Before(deadline) {
		if connected, ok := c.lastState(); ok && connected {
			t.Fatal("a source whose every tag was rejected reported itself connected")
		}
		time.Sleep(250 * time.Millisecond)
	}
	if c.count() != 0 {
		t.Errorf("%d samples from a source with no valid tags", c.count())
	}
}

// A slow sampling interval on one tag must not delay the others.
//
// gopcua maps SubscriptionParameters.Interval to RequestedPublishingInterval,
// and the source used to pass the configured sampling interval there: a single
// tag asking for 1,000 ms made the whole subscription publish every 1,000 ms,
// adding that delay to every other tag after sampling. The p95 target excludes
// the sampling interval, not the publishing interval, so one setting consumed
// the entire budget.
func TestSlowSamplingIntervalDoesNotDelayTheSubscription(t *testing.T) {
	server := startServer(t, "basic.json")
	c := run(t, insecureConfig(server, []string{
		"ns=2;s=Machine.Running",
		"ns=2;s=Machine.Temperature",
	}, 2000, 100), true)

	// With the publishing interval tied to sampling, two seconds would pass
	// before anything at all arrived. The tags themselves are sampled at the
	// requested rate; what must not be delayed is delivery.
	start := time.Now()
	waitFor(t, 20*time.Second, "the first samples to arrive", func() bool {
		return c.count() > 0
	})
	if waited := time.Since(start); waited > 1500*time.Millisecond {
		t.Errorf("first sample arrived after %s; the subscription's publishing "+
			"interval is following sampling_interval_ms again", waited)
	}
}
