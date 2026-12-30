package source

import (
	"context"
	"strings"
	"testing"
	"time"

	"github.com/gopcua/opcua/ua"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/driver"
)

// Reading an OPC UA status code is OPC UA's rule, so it lives with the OPC UA
// driver. This test moved here from internal/raw along with the code: that
// package used to import the OPC UA library for this one decision, which was
// most of what made the gateway's publishing path protocol-specific.
func TestStatusCodeMapsToNeutralQuality(t *testing.T) {
	for _, tc := range []struct {
		name   string
		status ua.StatusCode
		want   driver.Quality
	}{
		{"good", ua.StatusOK, driver.Good},
		// Uncertain is its own severity in OPC UA and deliberately collapses
		// to bad here: a consumer that cannot act differently on the two is
		// better served by trusting neither.
		{"uncertain", ua.StatusUncertain, driver.Bad},
		{"bad", ua.StatusBad, driver.Bad},
		{"bad node id unknown", ua.StatusBadNodeIDUnknown, driver.Bad},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if got := quality(tc.status); got != tc.want {
				t.Errorf("quality(%v) = %v, want %v", tc.status, got, tc.want)
			}
		})
	}
}

// The severity bits are the top two, and only severity decides. A code with a
// Good severity and a non-zero sub-code -- which real servers do send, for
// instance to say a value is good but from a cache -- must stay good; a
// comparison against ua.StatusOK alone would call every one of those bad.
func TestOnlyTheSeverityBitsDecide(t *testing.T) {
	for _, tc := range []struct {
		name string
		code ua.StatusCode
		want driver.Quality
	}{
		{"good with sub-code bits set", ua.StatusCode(0x0000_0400), driver.Good},
		{"uncertain severity", ua.StatusCode(0x4000_0000), driver.Bad},
		{"bad severity", ua.StatusCode(0x8000_0000), driver.Bad},
		{"reserved severity", ua.StatusCode(0xC000_0000), driver.Bad},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if got := quality(tc.code); got != tc.want {
				t.Errorf("quality(%#08x) = %v, want %v", uint32(tc.code), got, tc.want)
			}
		})
	}
}

// GW_ALLOW_INSECURE is a gateway-wide setting bound into the driver when it is
// constructed, and a configuration cannot ask for it. A driver that ignored
// the setting it was built with would refuse every unencrypted source on a
// development rig -- or, the other way round, open an unencrypted session on a
// gateway whose operator had not allowed one.
func TestTheDriverHonoursTheSettingItWasBuiltWith(t *testing.T) {
	insecure := contracts.Source{
		SourceId: "plc1",
		Protocol: contracts.SourceProtocolOpcua,
		Opcua: &contracts.OpcuaSettings{
			// Port 1: nothing answers, so the only thing that can come back
			// quickly is the refusal itself.
			Endpoint:       "opc.tcp://127.0.0.1:1",
			SecurityPolicy: contracts.OpcuaSettingsSecurityPolicyNone,
			SecurityMode:   contracts.OpcuaSettingsSecurityModeNone,
			Tags:           []string{"ns=2;s=A"},
		},
	}
	noop := func(string, bool, string, time.Time) {}

	// Without the opt-in the driver must refuse at once. It can never succeed,
	// and retrying forever would look exactly like an unreachable server.
	//
	// The context is bounded so that a driver which stopped refusing fails
	// this test rather than hanging it: it would then sit in the retry loop
	// until the context expired and return nil, which is the assertion below.
	refuseCtx, cancelRefuse := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancelRefuse()
	err := Driver{AllowInsecure: false}.Run(refuseCtx, insecure, make(chan Sample, 1), noop)
	if err == nil {
		t.Fatal("an unencrypted source must be refused without the opt-in")
	}
	if !strings.Contains(err.Error(), "nobody has accepted") {
		t.Errorf("the error must name the setting that would allow it, got: %v", err)
	}

	// With the opt-in the same configuration gets as far as trying, and keeps
	// trying until its context is done -- which is a connection problem, not a
	// configuration one.
	ctx, cancel := context.WithTimeout(context.Background(), 150*time.Millisecond)
	defer cancel()
	var why string
	if err := (Driver{AllowInsecure: true}).Run(ctx, insecure, make(chan Sample, 1),
		func(_ string, _ bool, reason string, _ time.Time) { why = reason }); err != nil {
		t.Errorf("with the opt-in the driver must retry rather than refuse, got: %v", err)
	}
	if !strings.Contains(why, "connection refused") {
		t.Errorf("a server that is not there is reported as %q", why)
	}
}

// The halves are checked together: a policy and a mode that disagree are still
// unencrypted, and must not slip through whichever branch they are not caught
// by.
func TestHalfInsecureIsStillInsecure(t *testing.T) {
	for _, tc := range []struct {
		policy contracts.OpcuaSettingsSecurityPolicy
		mode   contracts.OpcuaSettingsSecurityMode
		refuse bool
	}{
		{contracts.OpcuaSettingsSecurityPolicyNone, contracts.OpcuaSettingsSecurityModeNone, true},
		{contracts.OpcuaSettingsSecurityPolicyBasic256Sha256, contracts.OpcuaSettingsSecurityModeNone, true},
		{contracts.OpcuaSettingsSecurityPolicyNone, contracts.OpcuaSettingsSecurityModeSignAndEncrypt, true},
		{contracts.OpcuaSettingsSecurityPolicyBasic256Sha256, contracts.OpcuaSettingsSecurityModeSignAndEncrypt, false},
	} {
		cfg := contracts.Source{
			SourceId: "plc1",
			Protocol: contracts.SourceProtocolOpcua,
			Opcua: &contracts.OpcuaSettings{
				Endpoint:       "opc.tcp://127.0.0.1:1",
				SecurityPolicy: tc.policy,
				SecurityMode:   tc.mode,
				Tags:           []string{"ns=2;s=A"},
			},
		}
		conn := connectionOf(cfg)
		err := insecureRefusal(conn, false)
		if tc.refuse && err == nil {
			t.Errorf("policy %s with mode %s must be refused", tc.policy, tc.mode)
		}
		if !tc.refuse && err != nil {
			t.Errorf("policy %s with mode %s is encrypted: %v", tc.policy, tc.mode, err)
		}
		if err := insecureRefusal(conn, true); err != nil {
			t.Errorf("policy %s with mode %s must be allowed by the opt-in: %v",
				tc.policy, tc.mode, err)
		}
	}
}
