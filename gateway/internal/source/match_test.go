package source

import (
	"testing"

	"github.com/gopcua/opcua/ua"
)

func endpoints() []*ua.EndpointDescription {
	return []*ua.EndpointDescription{
		{
			EndpointURL:       "opc.tcp://host:4840/",
			SecurityPolicyURI: "http://opcfoundation.org/UA/SecurityPolicy#None",
			SecurityMode:      ua.MessageSecurityModeNone,
		},
		{
			EndpointURL:       "opc.tcp://host:4840/",
			SecurityPolicyURI: "http://opcfoundation.org/UA/SecurityPolicy#Basic256Sha256",
			SecurityMode:      ua.MessageSecurityModeSign,
		},
		{
			EndpointURL:       "opc.tcp://host:4840/",
			SecurityPolicyURI: "http://opcfoundation.org/UA/SecurityPolicy#Basic256Sha256",
			SecurityMode:      ua.MessageSecurityModeSignAndEncrypt,
		},
	}
}

// The configured policy and mode are the names used in configuration and in
// the OPC UA specification. Matching them against the Go constants' own
// String() output does not work -- it yields "MessageSecurityModeNone" -- and
// getting this wrong means the gateway finds no endpoint at all and retries
// forever against a server that is working.
func TestMatchEndpointFindsTheRequestedSecurity(t *testing.T) {
	for _, tc := range []struct {
		policy, mode string
		wantMode     ua.MessageSecurityMode
	}{
		{"None", "None", ua.MessageSecurityModeNone},
		{"Basic256Sha256", "Sign", ua.MessageSecurityModeSign},
		{"Basic256Sha256", "SignAndEncrypt", ua.MessageSecurityModeSignAndEncrypt},
	} {
		t.Run(tc.policy+"/"+tc.mode, func(t *testing.T) {
			ep := matchEndpoint(endpoints(), tc.policy, tc.mode)
			if ep == nil {
				t.Fatalf("no endpoint matched %s with %s", tc.policy, tc.mode)
			}
			if ep.SecurityMode != tc.wantMode {
				t.Errorf("matched mode %v, want %v", ep.SecurityMode, tc.wantMode)
			}
		})
	}
}

// The policy URI's last segment is what configuration names, but a full URI
// must work too.
// The short name begins after the '#' in the policy URI, not after a final
// slash: getting that wrong matched nothing and the gateway retried forever
// against a healthy server.
func TestPolicyMatchesOnTheFragment(t *testing.T) {
	const uri = "http://opcfoundation.org/UA/SecurityPolicy#Basic256Sha256"
	if !policyMatches(uri, "Basic256Sha256") {
		t.Error("the short policy name should match the URI's fragment")
	}
	if policyMatches(uri, "SecurityPolicy#Basic256Sha256") {
		t.Error("the path segment before the fragment should not match")
	}
	if policyMatches(uri, "Basic256") {
		t.Error("a prefix of the policy name should not match")
	}
}

func TestMatchEndpointAcceptsAFullPolicyURI(t *testing.T) {
	uri := "http://opcfoundation.org/UA/SecurityPolicy#Basic256Sha256"
	if ep := matchEndpoint(endpoints(), uri, "SignAndEncrypt"); ep == nil {
		t.Errorf("a full policy URI should match")
	}
}

func TestMatchEndpointRefusesWhatIsNotOffered(t *testing.T) {
	for _, tc := range []struct{ policy, mode string }{
		{"Basic256Sha256", "None"},     // offered only with Sign or SignAndEncrypt
		{"None", "SignAndEncrypt"},     // offered only with None
		{"Aes256Sha256RsaPss", "Sign"}, // policy not offered at all
		{"Basic256Sha256", "Nonsense"}, // mode is not an OPC UA mode
	} {
		t.Run(tc.policy+"/"+tc.mode, func(t *testing.T) {
			if ep := matchEndpoint(endpoints(), tc.policy, tc.mode); ep != nil {
				t.Errorf("matched %s with %s, which no endpoint offers", tc.policy, tc.mode)
			}
		})
	}
}
