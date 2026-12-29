package mqttin

import (
	"errors"
	"fmt"
	"strings"
	"testing"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/discover"
)

func browseRequest(filter string) contracts.DiscoveryRequest {
	return contracts.DiscoveryRequest{
		GatewayId:     "gw_site_b",
		CorrelationId: "4d9e7b1a2c8f6035",
		SourceId:      "weather_station",
		Protocol:      contracts.DiscoveryRequestProtocolMqtt,
		Mqtt: &contracts.MqttConnection{
			BrokerUrl:   "mqtts://sensors.site-b.example:8883",
			TopicFilter: &filter,
		},
	}
}

// The reserved-namespace rule, reached through Browse rather than through
// Parse. A driver called any other way -- a test, something that built a
// request in memory -- would otherwise subscribe to this platform's own
// broker and offer the gateway's own output back as tags to collect.
func TestBrowseRefusesAFilterIntoOurOwnNamespaces(t *testing.T) {
	for _, filter := range []string{"#", "raw/#", "config/+/desired", "_meta/#"} {
		_, err := Driver{AllowInsecure: true}.Browse(t.Context(), browseRequest(filter))
		if err == nil {
			t.Errorf("filter %q must be refused before anything is dialled", filter)
			continue
		}
		var r discover.Refusal
		if !errors.As(err, &r) {
			t.Errorf("filter %q: got %T, want a Refusal; no retry makes this "+
				"filter acceptable", filter, err)
		}
	}
}

// The same gateway-wide switch as the OPC UA driver's. An mqtt:// URL sends
// the username and password in the CONNECT packet, so discovery must not be a
// way around the switch that refuses that for collection.
func TestAnUnencryptedBrowseIsRefusedWithoutTheOptIn(t *testing.T) {
	req := browseRequest("site-b/#")
	req.Mqtt.BrokerUrl = "mqtt://sensors.site-b.example:1883"

	_, err := Driver{AllowInsecure: false}.Browse(t.Context(), req)
	if err == nil {
		t.Fatal("an unencrypted browse nobody accepted must be refused")
	}
	var r discover.Refusal
	if !errors.As(err, &r) {
		t.Fatalf("got %T, want a Refusal", err)
	}
	if !strings.Contains(r.Reason, "nobody has accepted") {
		t.Errorf("the refusal must say what is missing, got %q", r.Reason)
	}
}

// A password named but absent cannot be supplied later, so it is refused
// before a connection is attempted rather than failing as an auth error
// against a broker that is working perfectly.
func TestAMissingPasswordIsRefusedNotDialled(t *testing.T) {
	req := browseRequest("site-b/#")
	env := "GW_A_PASSWORD_NOBODY_SET"
	req.Mqtt.PasswordEnv = &env

	_, err := Driver{AllowInsecure: true}.Browse(t.Context(), req)
	if err == nil {
		t.Fatal("a password_env that is not set must be refused")
	}
	var r discover.Refusal
	if !errors.As(err, &r) {
		t.Fatalf("got %T, want a Refusal", err)
	}
	if !strings.Contains(r.Reason, env) {
		t.Errorf("the refusal must name the variable, got %q", r.Reason)
	}
}

func TestTheObservationWindowFallsBackToTheSchemasDefault(t *testing.T) {
	// A request built in memory, which has not been through the schema's
	// defaulting decoder, arrives with observe_ms zero. Observing for no time
	// would report an empty broker and look like a plant that publishes
	// nothing.
	if got := observeMs(&contracts.MqttConnection{}); got != defaultObserveMs {
		t.Errorf("observeMs with nothing set = %d, want %d", got, defaultObserveMs)
	}
	if got := observeMs(&contracts.MqttConnection{ObserveMs: 7500}); got != 7500 {
		t.Errorf("observeMs = %d, want the 7500 that was asked for", got)
	}
}

// A browse must not take over a running source's session. Brokers close the
// older session when a second connection claims the same client id, so sharing
// one would stop collection to run a browse.
func TestABrowseUsesAClientIDOfItsOwn(t *testing.T) {
	d := Driver{}
	collecting := d.clientID(contracts.Source{SourceId: "weather_station"})
	browsing := d.browseClientID(browseRequest("site-b/#"))
	if collecting == browsing {
		t.Fatalf("both are %q; a browse would close the collecting session", collecting)
	}

	// Nor may two people trying one broker close each other's.
	other := browseRequest("site-b/#")
	other.CorrelationId = "another-question"
	if d.browseClientID(other) == browsing {
		t.Fatalf("two browses are both %q", browsing)
	}
}

func TestObservedCountsAndKeepsTheFirstPayload(t *testing.T) {
	o := &observed{first: make(map[string]int)}
	o.add("plant/b/temp", []byte("18.4"))
	o.add("plant/a/count", []byte("1"))
	o.add("plant/b/temp", []byte("18.9"))
	o.add("plant/b/temp", []byte("19.1"))

	nodes := o.nodes()
	if len(nodes) != 2 {
		t.Fatalf("got %d distinct topics, want 2", len(nodes))
	}
	// Sorted, not in arrival order: two browses of one broker must list the
	// same topics the same way, or a person comparing before and after is
	// reading noise.
	if nodes[0].Address != "plant/a/count" || nodes[1].Address != "plant/b/temp" {
		t.Errorf("got %q then %q, want them in topic order",
			nodes[0].Address, nodes[1].Address)
	}
	if nodes[1].Seen != 3 {
		t.Errorf("seen = %d, want 3", nodes[1].Seen)
	}
	// The first payload, which on a plant that retains its values is the
	// retained one -- the value the topic is actually carrying, rather than
	// whatever happened to land last.
	if nodes[1].Sample != "18.4" {
		t.Errorf("sample = %q, want the first seen", nodes[1].Sample)
	}
	if !nodes[1].Readable || nodes[1].HasChildren {
		t.Error("an observed topic is readable and has no children a broker can " +
			"be asked about")
	}
	if nodes[1].Name != nodes[1].Address {
		t.Errorf("name %q must be the topic; a broker offers nothing else to "+
			"call it", nodes[1].Name)
	}
}

// A filter of `#` on a busy plant is a real thing someone will type. The map
// stops growing at the limit, but the counts on topics already seen keep
// rising, so the answer still says how busy it was.
func TestObservedStopsCollectingDistinctTopicsAtTheLimit(t *testing.T) {
	o := &observed{first: make(map[string]int)}
	for i := 0; i < discover.MaxNodes+50; i++ {
		o.add(fmt.Sprintf("plant/tag%05d", i), []byte("1"))
	}
	o.add("plant/tag00000", []byte("2"))

	nodes := o.nodes()
	if len(nodes) != discover.MaxNodes {
		t.Fatalf("got %d topics, want to stop at %d", len(nodes), discover.MaxNodes)
	}
	if nodes[0].Seen != 2 {
		t.Errorf("a topic already seen must keep counting past the limit, seen = %d",
			nodes[0].Seen)
	}
}

// The guess that saves a person picking a type from a dropdown. The sample
// sits next to it so they can check it, which is why guessing is acceptable
// at all.
func TestInferTypeGuessesOnlyWhatAnMqttSourceMayDeclare(t *testing.T) {
	for sample, want := range map[string]string{
		"true":                 "Boolean",
		"false":                "Boolean",
		`"running"`:            "String",
		`""`:                   "String",
		"42":                   "Int64",
		"-7":                   "Int64",
		"0":                    "Int64",
		"18.4":                 "Double",
		"-0.5":                 "Double",
		"1e3":                  "Double",
		"  true  ":             "Boolean",
		`{"value":18.4}`:       "",
		"[1,2,3]":              "",
		"null":                 "",
		"not json at all":      "",
		"":                     "",
		"   ":                  "",
		`{"value":18.4` + "":   "",
		"18.4 and then some":   "",
		"9007199254740993":     "Int64",
		"-9007199254740993":    "Int64",
		"9007199254740992":     "Int64",
		"99999999999999999999": "Double",
	} {
		if got := inferType(sample); got != want {
			t.Errorf("inferType(%q) = %q, want %q", sample, got, want)
		}
	}
}

// The guess is made from the literal the publisher wrote, not from a float64
// it was squeezed through first.
//
// 9007199254740993 is 2^53+1. It is an Int64 exactly, and it is NOT a float64
// exactly -- read as one it becomes 9007199254740992. A guess made from the
// float would see something integral and comfortably inside the float's
// integer range and offer Int64, for a value the float had already corrupted.
// The answer happens to be right; the reasoning would have been wrong, and the
// next value up would have been wrong too. This is the bug the samples table's
// num_i64 column exists to avoid, and the first version of inferType had it.
func TestNumbersAreJudgedByTheirLiteralNotByAFloat(t *testing.T) {
	if got := inferType("9007199254740993"); got != "Int64" {
		t.Errorf("2^53+1 fits an int64 exactly, got %q", got)
	}
	// Past int64 entirely: only a Double can carry it, inexactly, and saying
	// so is honest.
	if got := inferType("99999999999999999999"); got != "Double" {
		t.Errorf("a magnitude past int64 must be Double, got %q", got)
	}
	// And the distinction a float64 cannot make is preserved: these two
	// literals are different int64s and the same float64.
	if inferType("9007199254740992") != "Int64" || inferType("9007199254740993") != "Int64" {
		t.Error("both must be Int64; a float64 cannot tell them apart")
	}
}

func TestBrowseRefusesARequestForAnotherProtocol(t *testing.T) {
	req := browseRequest("site-b/#")
	req.Protocol = contracts.DiscoveryRequestProtocolOpcua
	req.Mqtt = nil
	if _, err := (Driver{}).Browse(t.Context(), req); err == nil {
		t.Fatal("an opcua request handed to the mqtt driver must be refused")
	}
}
