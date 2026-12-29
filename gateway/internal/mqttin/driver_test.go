package mqttin_test

import (
	"context"
	"encoding/json"
	"os"
	"strings"
	"sync"
	"testing"
	"time"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/driver"
	"uns/gateway/internal/mqttin"
	"uns/gateway/internal/raw"
	"uns/gateway/internal/seal"
)

type stateChange struct {
	source    string
	connected bool
	reason    string
	at        time.Time
}

// recorder collects what a driver reported, so a test can assert on health
// rather than on logs.
type recorder struct {
	mu      sync.Mutex
	changes []stateChange
}

func (r *recorder) set(source string, connected bool, reason string, at time.Time) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.changes = append(r.changes, stateChange{source, connected, reason, at})
}

func (r *recorder) all() []stateChange {
	r.mu.Lock()
	defer r.mu.Unlock()
	return append([]stateChange(nil), r.changes...)
}

func (r *recorder) sawConnected() bool {
	for _, c := range r.all() {
		if c.connected {
			return true
		}
	}
	return false
}

func (r *recorder) sawDisconnectAfterConnect() bool {
	seenUp := false
	for _, c := range r.all() {
		if c.connected {
			seenUp = true
			continue
		}
		if seenUp {
			return true
		}
	}
	return false
}

// source builds a configuration the way config.Parse would leave one: through
// the generated UnmarshalJSON, so the schema's own rules have been applied.
func source(t *testing.T, broker, filter, payload, pointer, typeName string) contracts.Source {
	t.Helper()
	doc := map[string]any{
		"source_id": "foreign_1",
		"protocol":  "mqtt",
		"mqtt": map[string]any{
			"broker":       broker,
			"topic_filter": filter,
			"payload":      payload,
		},
	}
	m := doc["mqtt"].(map[string]any)
	if pointer != "" {
		m["pointer"] = pointer
	}
	if typeName != "" {
		m["type"] = typeName
	}
	b, err := json.Marshal(doc)
	if err != nil {
		t.Fatalf("marshal: %v", err)
	}
	var src contracts.Source
	if err := json.Unmarshal(b, &src); err != nil {
		t.Fatalf("unmarshal source: %v", err)
	}
	return src
}

// run starts a driver and returns the samples channel and a stop function.
func run(t *testing.T, d mqttin.Driver, src contracts.Source) (<-chan driver.Sample, *recorder, func()) {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	out := make(chan driver.Sample, 16)
	rec := &recorder{}
	done := make(chan error, 1)
	go func() { done <- d.Run(ctx, src, out, rec.set) }()
	// Idempotent: a test that stops the driver itself is also cleaned up, and
	// waiting on `done` a second time would block until the deadline and
	// report a shutdown failure that never happened.
	var once sync.Once
	stop := func() {
		once.Do(func() {
			cancel()
			select {
			case err := <-done:
				if err != nil {
					t.Errorf("Run returned %v", err)
				}
			case <-time.After(5 * time.Second):
				t.Error("Run did not return after its context was cancelled")
			}
		})
	}
	t.Cleanup(stop)
	return out, rec, stop
}

func TestAMessageBecomesASampleAddressedByItsForeignTopic(t *testing.T) {
	b := newFakeBroker(t)
	src := source(t, b.url(), "site/+/temperature", "json_pointer", "/value", "Double")
	out, rec, _ := run(t, mqttin.Driver{AllowInsecure: true}, src)

	waitFor(t, "the subscription", func() bool { return len(b.subscriptions()) > 0 })
	if got := b.subscriptions()[0]; got != "site/+/temperature" {
		t.Fatalf("subscribed to %q, want the source's filter", got)
	}
	if !rec.sawConnected() {
		t.Error("the source never reported connected, so health shows nothing collecting")
	}

	b.publish(t, "site/north/temperature", []byte(`{"value":21.5}`), false)

	s := next(t, out)
	if s.SourceID != "foreign_1" {
		t.Errorf("source %q", s.SourceID)
	}
	if s.Address != "site/north/temperature" {
		t.Errorf("address %q; the foreign topic is the address, so lineage survives", s.Address)
	}
	if s.Value != 21.5 {
		t.Errorf("value %v (%T), want 21.5", s.Value, s.Value)
	}
	if s.DataType != "Double" {
		t.Errorf("type %q, want the declared Double", s.DataType)
	}
	if s.Quality != driver.Good {
		t.Errorf("quality %v", s.Quality)
	}
	if s.SourceTime.IsZero() || s.GatewayTime.IsZero() {
		t.Error("a sample with no timestamp cannot be ordered in history")
	}
}

// The foreign topic carries slashes, which are topic separators, so it cannot
// go into the raw topic as it stands: the historian splits on them to name the
// tag a row came from.
func TestTheForeignTopicSurvivesTheRawTopicIntact(t *testing.T) {
	b := newFakeBroker(t)
	src := source(t, b.url(), "site/#", "raw_string", "", "")
	out, _, _ := run(t, mqttin.Driver{AllowInsecure: true}, src)

	waitFor(t, "the subscription", func() bool { return len(b.subscriptions()) > 0 })
	const foreign = "site/north/line 1/temperature"
	b.publish(t, foreign, []byte("warm"), false)

	s := next(t, out)
	topic := raw.Topic("gw_site_b", s.SourceID, s.Address)
	if n := strings.Count(topic, "/"); n != 3 {
		t.Fatalf("%s has %d levels; the address must occupy exactly one", topic, n+1)
	}
	back, err := raw.DecodeNodeID(strings.Split(topic, "/")[3])
	if err != nil {
		t.Fatalf("decode: %v", err)
	}
	if back != foreign {
		t.Fatalf("the foreign topic came back as %q, want %q", back, foreign)
	}
}

func TestAMessageThatDisagreesWithItsTypeIsPublishedBadRatherThanDropped(t *testing.T) {
	b := newFakeBroker(t)
	src := source(t, b.url(), "site/#", "json_value", "", "Double")
	out, _, _ := run(t, mqttin.Driver{AllowInsecure: true}, src)

	waitFor(t, "the subscription", func() bool { return len(b.subscriptions()) > 0 })
	b.publish(t, "site/north/temperature", []byte(`"warm"`), false)

	s := next(t, out)
	if s.Quality != driver.Bad {
		t.Fatalf("quality %v; a string declared Double must not be published as good", s.Quality)
	}
	if s.Value != nil {
		t.Fatalf("value %v; nothing stands behind it", s.Value)
	}
	if s.Address != "site/north/temperature" {
		t.Errorf("address %q; a refused message must still say which tag it was", s.Address)
	}

	// And it reaches the wire as a null with quality bad, still matching the
	// envelope's own schema.
	env, err := raw.Envelope(s, 1)
	if err != nil {
		t.Fatalf("envelope: %v", err)
	}
	if err := contracts.ValidateBytes("raw-envelope", env); err != nil {
		t.Fatalf("the envelope does not match its own schema: %v\n%s", err, env)
	}
	var decoded map[string]any
	if err := json.Unmarshal(env, &decoded); err != nil {
		t.Fatalf("decode: %v", err)
	}
	if decoded["quality"] != "bad" || decoded["value"] != nil {
		t.Fatalf("published %s", env)
	}
}

func TestABrokerThatDisconnectsIsReportedDown(t *testing.T) {
	b := newFakeBroker(t)
	src := source(t, b.url(), "site/#", "raw_string", "", "")
	_, rec, _ := run(t, mqttin.Driver{AllowInsecure: true}, src)

	waitFor(t, "the first connection", func() bool { return rec.sawConnected() })
	b.disconnectAll()

	waitFor(t, "the source to be reported down", rec.sawDisconnectAfterConnect)
}

// A cable, not a polite shutdown: the socket closes with no DISCONNECT.
func TestAConnectionDroppedWithoutWarningIsReportedDown(t *testing.T) {
	b := newFakeBroker(t)
	src := source(t, b.url(), "site/#", "raw_string", "", "")
	_, rec, _ := run(t, mqttin.Driver{AllowInsecure: true}, src)

	waitFor(t, "the first connection", func() bool { return rec.sawConnected() })
	b.dropAll()

	waitFor(t, "the source to be reported down", rec.sawDisconnectAfterConnect)
}

func TestTheDriverReconnectsAndResubscribes(t *testing.T) {
	b := newFakeBroker(t)
	src := source(t, b.url(), "site/#", "raw_string", "", "")
	out, rec, _ := run(t, mqttin.Driver{AllowInsecure: true}, src)

	waitFor(t, "the first subscription", func() bool { return len(b.subscriptions()) == 1 })
	b.dropAll()

	// Two subscriptions means the second connection subscribed again. With a
	// clean start the broker keeps nothing for this client, so a driver that
	// only subscribed once would be connected and collecting nothing.
	waitFor(t, "the second subscription", func() bool { return len(b.subscriptions()) >= 2 })
	waitFor(t, "the second connection", func() bool { return b.connections() >= 2 })
	if !rec.sawDisconnectAfterConnect() {
		t.Error("the outage was never reported")
	}

	b.publish(t, "site/north/temperature", []byte("warm"), false)
	if s := next(t, out); s.Value != "warm" {
		t.Fatalf("after reconnecting, got %v", s.Value)
	}
}

// Connected but collecting nothing is its own state, and it is not "up".
func TestASubscriptionTheBrokerRefusesIsNotReportedAsCollecting(t *testing.T) {
	b := newFakeBroker(t)
	b.refuseSubscriptions()
	src := source(t, b.url(), "site/#", "raw_string", "", "")
	_, rec, _ := run(t, mqttin.Driver{AllowInsecure: true}, src)

	waitFor(t, "the subscribe attempt", func() bool { return len(b.subscriptions()) > 0 })
	time.Sleep(200 * time.Millisecond)
	if rec.sawConnected() {
		t.Fatal("reported connected while the broker refused the subscription")
	}
	if !rec.gave("refused to send \"site/#\"") {
		t.Errorf("nobody is told why nothing is collected: %+v", rec.all())
	}
}

// What a person reads on the device's page. The library puts the whole address
// in its errors, and an address may carry a password.
func TestTheReasonIsGivenAndNeverHoldsThePassword(t *testing.T) {
	b := newFakeBroker(t)
	b.mu.Lock()
	b.connAckReason = 0x86
	b.mu.Unlock()
	withPassword := func(url string) string { return strings.Replace(url, "mqtt://", "mqtt://reader:hunter2@", 1) }

	for want, broker := range map[string]string{
		"bad user name or password": b.url(),
		"connection refused":        withPassword("mqtt://127.0.0.1:1"),
	} {
		_, rec, _ := run(t, mqttin.Driver{AllowInsecure: true}, source(t, broker, "site/#", "raw_string", "", ""))
		waitFor(t, want, func() bool { return rec.gave(want) })
		if rec.gave("hunter2") {
			t.Errorf("the password is in the reason: %+v", rec.all())
		}
	}
}

func (r *recorder) gave(reason string) bool {
	for _, c := range r.all() {
		if !c.connected && strings.Contains(c.reason, reason) {
			return true
		}
	}
	return false
}

func TestTheCredentialsFromConfigurationReachTheBroker(t *testing.T) {
	b := newFakeBroker(t)
	t.Setenv("GW_TEST_FOREIGN_PASSWORD", "s3cret")

	src := source(t, b.url(), "site/#", "raw_string", "", "")
	user := "uns_reader"
	env := "GW_TEST_FOREIGN_PASSWORD"
	src.Mqtt.Username = &user
	src.Mqtt.PasswordEnv = &env
	_, _, _ = run(t, mqttin.Driver{AllowInsecure: true}, src)

	waitFor(t, "the connection", func() bool {
		ids, _, _ := b.credentials()
		return len(ids) > 0
	})
	ids, users, passwords := b.credentials()
	if users[0] != "uns_reader" || passwords[0] != "s3cret" {
		t.Fatalf("connected as %q/%q", users[0], passwords[0])
	}
	if !strings.Contains(ids[0], "foreign_1") {
		t.Errorf("client id %q does not name the source; two sources would fight "+
			"over one session on the same broker", ids[0])
	}
}

func TestAMissingPasswordEnvironmentVariableIsRefusedRatherThanSentEmpty(t *testing.T) {
	b := newFakeBroker(t)
	src := source(t, b.url(), "site/#", "raw_string", "", "")
	env := "GW_TEST_PASSWORD_THAT_IS_NOT_SET"
	src.Mqtt.PasswordEnv = &env

	err := mqttin.Driver{AllowInsecure: true}.Run(
		context.Background(), src, make(chan driver.Sample, 1), func(string, bool, string, time.Time) {})
	if err == nil {
		t.Fatal("connected with an empty password")
	}
	if !strings.Contains(err.Error(), env) {
		t.Errorf("error does not name the variable: %v", err)
	}
	if b.connections() != 0 {
		t.Error("it connected anyway")
	}
}

// It can never succeed, so retrying makes a refused configuration look like an
// unreachable broker -- the same failure the OPC UA driver had.
func TestAnUnencryptedBrokerIsRefusedBeforeConnecting(t *testing.T) {
	b := newFakeBroker(t)
	src := source(t, b.url(), "site/#", "raw_string", "", "")

	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	err := mqttin.Driver{}.Run(ctx, src, make(chan driver.Sample, 1), func(string, bool, string, time.Time) {})
	if err == nil {
		t.Fatal("an mqtt:// broker was accepted without GW_ALLOW_INSECURE")
	}
	if ctx.Err() != nil {
		t.Fatal("it waited for the context instead of refusing outright")
	}
	if b.connections() != 0 {
		t.Error("it connected before refusing")
	}
}

func TestTheSameSwitchAllowsIt(t *testing.T) {
	b := newFakeBroker(t)
	src := source(t, b.url(), "site/#", "raw_string", "", "")
	_, rec, _ := run(t, mqttin.Driver{AllowInsecure: true}, src)
	waitFor(t, "the connection", func() bool { return rec.sawConnected() })
}

// The whole reason the filter is validated: a gateway subscribing to this
// platform's own namespaces republishes its own output as device data.
func TestAFilterReachingThePlatformsOwnNamespacesIsRefused(t *testing.T) {
	b := newFakeBroker(t)
	for _, filter := range []string{"#", "raw/#", "+/gw_site_b/#", "_meta/#", "config/+"} {
		t.Run(filter, func(t *testing.T) {
			src := source(t, b.url(), filter, "raw_string", "", "")
			err := mqttin.Driver{AllowInsecure: true}.Run(
				context.Background(), src, make(chan driver.Sample, 1), func(string, bool, string, time.Time) {})
			if err == nil {
				t.Fatalf("subscribed to %q", filter)
			}
		})
	}
}

func TestASourceOfAnotherProtocolIsRefused(t *testing.T) {
	src := source(t, "mqtts://foreign.example:8883", "site/#", "raw_string", "", "")
	src.Protocol = contracts.SourceProtocolModbusTcp
	err := mqttin.Driver{}.Run(
		context.Background(), src, make(chan driver.Sample, 1), func(string, bool, string, time.Time) {})
	if err == nil {
		t.Fatal("ran a modbus source")
	}
	// Named for what it is. Falling through to the contract check would also
	// refuse it, but as "modbus_tcp settings are missing" -- a true statement
	// that sends the reader to the wrong file.
	if !strings.Contains(err.Error(), "not an mqtt source") {
		t.Errorf("refused as %q, which does not say the driver was the wrong one", err)
	}
}

// Retained messages are the broker's record of the last value on a topic, and
// for a tag that changes rarely they are the only value a new subscriber will
// see for a long time. They are collected, stamped with the receive time,
// because the alternative is a tag with no value at all.
func TestARetainedMessageIsCollected(t *testing.T) {
	b := newFakeBroker(t)
	src := source(t, b.url(), "site/#", "json_value", "", "Int64")
	out, _, _ := run(t, mqttin.Driver{AllowInsecure: true}, src)

	waitFor(t, "the subscription", func() bool { return len(b.subscriptions()) > 0 })
	b.publish(t, "site/north/count", []byte(`7`), true)

	s := next(t, out)
	if s.Value != int64(7) {
		t.Fatalf("value %v (%T)", s.Value, s.Value)
	}
	if s.Quality != driver.Good {
		t.Fatalf("quality %v", s.Quality)
	}
}

func TestRunReturnsWhenItsContextIsDone(t *testing.T) {
	b := newFakeBroker(t)
	src := source(t, b.url(), "site/#", "raw_string", "", "")
	_, rec, stop := run(t, mqttin.Driver{AllowInsecure: true}, src)
	waitFor(t, "the connection", func() bool { return rec.sawConnected() })

	stop() // asserts Run returned without error, within five seconds

	if !rec.sawDisconnectAfterConnect() {
		t.Error("shutting down left the source reported as still collecting")
	}
}

func next(t *testing.T, out <-chan driver.Sample) driver.Sample {
	t.Helper()
	select {
	case s := <-out:
		return s
	case <-time.After(5 * time.Second):
		t.Fatal("no sample arrived")
		return driver.Sample{}
	}
}

// A password typed into the console is on this side of the broker only.
func TestAStoredPasswordReachesTheBroker(t *testing.T) {
	b, err := os.ReadFile("../../../testdata/seal-vectors.json")
	if err != nil {
		t.Fatal(err)
	}
	var v struct {
		Key   string
		Cases []struct{ Password, Sealed string }
	}
	if err := json.Unmarshal(b, &v); err != nil {
		t.Fatal(err)
	}
	key, err := seal.Parse(v.Key)
	if err != nil {
		t.Fatal(err)
	}

	broker := newFakeBroker(t)
	user := "reader"
	src := source(t, broker.url(), "site-b/#", "json_value", "", "Double")
	src.Mqtt.Username, src.Mqtt.PasswordSealed = &user, &v.Cases[0].Sealed
	// Accepted for this broker, with the gateway's own switch off.
	src.Mqtt.AllowUnencrypted = true
	_, states, stop := run(t, mqttin.Driver{Passwords: key}, src)
	defer stop()
	waitFor(t, "the source to connect", states.sawConnected)

	// The same to test it before it is saved.
	req := contracts.DiscoveryRequest{
		SourceId: "test", Protocol: contracts.DiscoveryRequestProtocolMqtt,
		Mqtt: &contracts.MqttConnection{BrokerUrl: broker.url(), TopicFilter: ptr("site-b/#"),
			Username: &user, PasswordSealed: &v.Cases[1].Sealed, AllowUnencrypted: true},
	}
	if err := (mqttin.Driver{Passwords: key}).Check(t.Context(), req); err != nil {
		t.Errorf("the connection test failed: %v", err)
	}
	_, _, passwords := broker.credentials()
	if len(passwords) != 2 || passwords[0] != v.Cases[0].Password || passwords[1] != v.Cases[1].Password {
		t.Errorf("the broker was given %q", passwords)
	}
}

// Why it did not work is what somebody testing a connection wants to know.
func TestAConnectionTestSaysWhyItFailed(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), time.Second)
	defer cancel()
	err := mqttin.Driver{AllowInsecure: true}.Check(ctx, contracts.DiscoveryRequest{
		SourceId: "test", Protocol: contracts.DiscoveryRequestProtocolMqtt,
		Mode: contracts.DiscoveryRequestModeConnect,
		Mqtt: &contracts.MqttConnection{BrokerUrl: "mqtt://127.0.0.1:1", TopicFilter: ptr("site-b/#")},
	})
	if err == nil || !strings.Contains(err.Error(), "refused") {
		t.Errorf("got %v, want connection refused", err)
	}
}
