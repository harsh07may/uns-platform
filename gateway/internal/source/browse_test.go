package source

import (
	"errors"
	"reflect"
	"sort"
	"strings"
	"testing"

	"github.com/gopcua/opcua/ua"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/discover"
)

// The two spellings of an OPC UA connection -- gateway-config's opcua_settings
// and discovery-request's opcua_connection -- are deliberately separate
// schemas, because what is needed to browse is strictly less than what is
// needed to collect. The cost of that choice is drift: a field added to one
// and not the other would leave a browse quietly ignoring, say, a username,
// and the browse would then fail with "access denied" against a server the
// configured source reaches fine.
//
// So the two field sets are held to each other here. The connection's fields
// must be exactly the settings' fields minus the collection-only ones, with
// the same JSON names, and connectionOfRequest must actually carry each across.
func TestTheTwoSpellingsOfAnOpcuaConnectionAgree(t *testing.T) {
	// The fields that exist to collect, and so have no business in a request
	// that collects nothing. Each one named, rather than a count, so that
	// adding a field to opcua_settings forces a decision here about which kind
	// it is rather than silently passing.
	collectionOnly := map[string]string{
		"tags":                 "what to subscribe to; a browse is how you find out",
		"sampling_interval_ms": "how often to sample; nothing is being sampled",
		"queue_size":           "how many samples to buffer; there are none",
	}

	settings := jsonFields(reflect.TypeOf(contracts.OpcuaSettings{}))
	connection := jsonFields(reflect.TypeOf(contracts.OpcuaConnection{}))

	want := make([]string, 0, len(settings))
	for _, f := range settings {
		if _, skip := collectionOnly[f]; skip {
			continue
		}
		want = append(want, f)
	}
	sort.Strings(want)
	sort.Strings(connection)

	if !reflect.DeepEqual(want, connection) {
		t.Errorf("opcua_connection carries %v, but opcua_settings minus its "+
			"collection-only fields is %v.\n"+
			"A field in one and not the other is drift between two spellings of "+
			"one contract: either add it to discovery-request.schema.json, or "+
			"name it in collectionOnly above with the reason it does not belong "+
			"in a browse.", connection, want)
	}

	// Naming a field that is not there would make the exclusion silently cover
	// nothing while a real field went unchecked.
	for name := range collectionOnly {
		if !contains(settings, name) {
			t.Errorf("collectionOnly names %q, which opcua_settings does not have; "+
				"the exclusion is stale and may be hiding a field that needs a "+
				"decision", name)
		}
	}
}

// Agreeing on the field names is half of it. connectionOfRequest is what
// actually moves them, and a field it forgot would be a credential silently
// dropped on the way to the server.
func TestConnectionOfRequestCarriesEveryConnectionField(t *testing.T) {
	user, env, sealed := "uns_reader", "GW_SITE_B_PASSWORD", "v1.AAAA"
	req := contracts.DiscoveryRequest{
		SourceId: "line_plc",
		Protocol: contracts.DiscoveryRequestProtocolOpcua,
		Opcua: &contracts.OpcuaConnection{
			Endpoint:         "opc.tcp://plc.site-b.example:4840",
			SecurityPolicy:   contracts.OpcuaConnectionSecurityPolicyBasic256Sha256,
			SecurityMode:     contracts.OpcuaConnectionSecurityModeSignAndEncrypt,
			Username:         &user,
			PasswordEnv:      &env,
			PasswordSealed:   &sealed,
			AllowUnencrypted: true,
		},
	}
	got := connectionOfRequest(req)
	want := connection{
		sourceID:         "line_plc",
		endpoint:         "opc.tcp://plc.site-b.example:4840",
		policy:           "Basic256Sha256",
		mode:             "SignAndEncrypt",
		username:         "uns_reader",
		passwordEnv:      &env,
		sealed:           &sealed,
		allowUnencrypted: true,
	}
	if got != want {
		t.Errorf("connectionOfRequest = %+v, want %+v", got, want)
	}
}

// Collection and discovery must read the same connection out of their two
// documents, or the same server would be reached two different ways.
func TestBothConstructorsAgreeOnTheSameServer(t *testing.T) {
	user, env, sealed := "uns_reader", "GW_SITE_B_PASSWORD", "v1.AAAA"
	fromSource := connectionOf(contracts.Source{
		SourceId: "line_plc",
		Protocol: contracts.SourceProtocolOpcua,
		Opcua: &contracts.OpcuaSettings{
			Endpoint:         "opc.tcp://plc.site-b.example:4840",
			SecurityPolicy:   contracts.OpcuaSettingsSecurityPolicyBasic256Sha256,
			SecurityMode:     contracts.OpcuaSettingsSecurityModeSignAndEncrypt,
			Username:         &user,
			PasswordEnv:      &env,
			PasswordSealed:   &sealed,
			AllowUnencrypted: true,
			Tags:             []string{"ns=2;s=A"},
		},
	})
	fromRequest := connectionOfRequest(contracts.DiscoveryRequest{
		SourceId: "line_plc",
		Protocol: contracts.DiscoveryRequestProtocolOpcua,
		Opcua: &contracts.OpcuaConnection{
			Endpoint:         "opc.tcp://plc.site-b.example:4840",
			SecurityPolicy:   contracts.OpcuaConnectionSecurityPolicyBasic256Sha256,
			SecurityMode:     contracts.OpcuaConnectionSecurityModeSignAndEncrypt,
			Username:         &user,
			PasswordEnv:      &env,
			PasswordSealed:   &sealed,
			AllowUnencrypted: true,
		},
	})
	if fromSource != fromRequest {
		t.Errorf("the same server reads as %+v when configured and %+v when "+
			"browsed", fromSource, fromRequest)
	}
}

// What governs collection governs a browse and a connection test. If it did
// not, discovery would be a way to open an unencrypted session, with a password
// in it, that nobody accepted.
func TestAnUnencryptedBrowseIsRefusedWithoutTheOptIn(t *testing.T) {
	req := contracts.DiscoveryRequest{
		SourceId: "rig_plc",
		Protocol: contracts.DiscoveryRequestProtocolOpcua,
		Opcua: &contracts.OpcuaConnection{
			Endpoint:       "opc.tcp://testserver:4840",
			SecurityPolicy: contracts.OpcuaConnectionSecurityPolicyNone,
			SecurityMode:   contracts.OpcuaConnectionSecurityModeNone,
		},
	}
	if err := (Driver{}).Check(t.Context(), req); err == nil || !strings.Contains(err.Error(), "nobody has accepted") {
		t.Errorf("a connection test must be refused too, got %v", err)
	}
	_, err := Driver{AllowInsecure: false}.Browse(t.Context(), req)
	if err == nil {
		t.Fatal("an unencrypted browse nobody accepted must be refused")
	}
	// A Refusal, not a plain error: no retry will help, and a person told to
	// try again would waste their afternoon on a setting.
	var r discover.Refusal
	if !errors.As(err, &r) {
		t.Fatalf("it must be refused rather than failed, so the console stops "+
			"offering a retry; got %T: %v", err, err)
	}
	if !strings.Contains(r.Reason, "nobody has accepted") {
		t.Errorf("the refusal must say what is missing, got %q", r.Reason)
	}

	// Accepted for this device, it is tried. Nothing listens here, and that is
	// then the answer.
	req.Opcua.AllowUnencrypted, req.Opcua.Endpoint = true, "opc.tcp://127.0.0.1:1"
	_, err = Driver{}.Browse(t.Context(), req)
	if err == nil || errors.As(err, &r) {
		t.Errorf("got %v, want a failure to connect", err)
	}
}

// A password that cannot be opened stops the attempt with a reason. Trying
// without it would look like a device that refuses a good password.
func TestAPasswordThatCannotBeOpenedIsSaid(t *testing.T) {
	user, sealed := "reader", "v1.AAAA"
	err := Driver{AllowInsecure: true}.Check(t.Context(), contracts.DiscoveryRequest{
		SourceId: "press",
		Protocol: contracts.DiscoveryRequestProtocolOpcua,
		Opcua: &contracts.OpcuaConnection{
			Endpoint:       "opc.tcp://127.0.0.1:1",
			SecurityPolicy: contracts.OpcuaConnectionSecurityPolicyNone,
			SecurityMode:   contracts.OpcuaConnectionSecurityModeNone,
			Username:       &user,
			PasswordSealed: &sealed,
		},
	})
	if err == nil || !strings.Contains(err.Error(), "no key to open") {
		t.Errorf("got %v, want the missing key named", err)
	}
}

// A path a person typed is theirs to be told about. A node id that does not
// parse cannot be browsed by any server, so it is refused with what was wrong
// with it rather than dialled and failed.
func TestABadPathIsRefusedBeforeAnythingIsDialled(t *testing.T) {
	for _, bad := range []string{"ns=x;i=1", "i=notanumber", "ns=2;i=-1"} {
		_, err := browseRoot(contracts.DiscoveryRequest{Path: &bad})
		if err == nil {
			t.Errorf("%q does not parse as a node id and must be refused", bad)
			continue
		}
		var r discover.Refusal
		if !errors.As(err, &r) {
			t.Errorf("%q: got %T, want a Refusal: no server can browse this", bad, err)
			continue
		}
		if !strings.Contains(r.Reason, bad) {
			t.Errorf("%q: the refusal must quote what was typed, got %q", bad, r.Reason)
		}
	}
}

// What ParseNodeID actually does with a typo, recorded because it is not what
// one would guess: anything it does not recognise becomes a *string* node id
// in namespace 0, so "Conveyer.Speed" parses cleanly as s=Conveyer.Speed.
//
// This is left alone rather than tightened. A string node id with no ns= and
// no s= prefix is legal and some servers really do use them, so refusing the
// shape would refuse real addresses. The typo is caught one step later and
// just as clearly: the server answers BadNodeIdUnknown, and children() turns
// that into a failure naming the status, which is a sentence the person can
// read. Guessing locally at which bare strings are typos would be worse.
func TestABareStringIsAStringNodeIDNotAnError(t *testing.T) {
	typo := "Conveyer.Speed"
	got, err := browseRoot(contracts.DiscoveryRequest{Path: &typo})
	if err != nil {
		t.Fatalf("a bare string is a legal string node id: %v", err)
	}
	if got.String() != "s=Conveyer.Speed" {
		t.Errorf("parsed as %s, want s=Conveyer.Speed", got)
	}
}

func TestAnAbsentPathBrowsesTheObjectsFolder(t *testing.T) {
	// Not the Root folder: Root holds Types and Views as well, which is the
	// server describing its own machinery rather than offering a device.
	for _, path := range []*string{nil, strPtr(""), strPtr("   ")} {
		got, err := browseRoot(contracts.DiscoveryRequest{Path: path})
		if err != nil {
			t.Fatalf("path %v: %v", path, err)
		}
		if got.String() != BrowseRootID {
			t.Errorf("path %v browsed %s, want the Objects folder %s",
				path, got, BrowseRootID)
		}
	}
}

func TestAGivenPathIsBrowsedAsGiven(t *testing.T) {
	got, err := browseRoot(contracts.DiscoveryRequest{Path: strPtr(" ns=2;s=Press1 ")})
	if err != nil {
		t.Fatalf("a string node id: %v", err)
	}
	if got.String() != "ns=2;s=Press1" {
		t.Errorf("browsed %s, want ns=2;s=Press1", got)
	}
}

// The numeric identifiers of the built-in DataType nodes in namespace 0 are
// the OPC UA built-in type numbers. That is what lets a browse name a type
// with the same function collection uses, so a tag's declared type here and
// its reported type later cannot disagree.
func TestABuiltinDataTypeNodeIsNamedAsTheEnvelopeNamesIt(t *testing.T) {
	for id, want := range map[uint32]string{
		1:  "Boolean",
		2:  "SByte",
		3:  "Byte",
		4:  "Int16",
		5:  "UInt16",
		6:  "Int32",
		7:  "UInt32",
		8:  "Int64",
		9:  "UInt64",
		10: "Float",
		11: "Double",
		12: "String",
		13: "DateTime",
	} {
		got := builtinTypeName(ua.NewNumericNodeID(0, id))
		if got != want {
			t.Errorf("DataType i=%d named %q, want %q", id, got, want)
		}
		// Whatever the server used on the wire, the answer is the same: a
		// numeric node id has three encodings and a server may pick any.
		if other := builtinTypeName(ua.NewFourByteNodeID(0, uint16(id))); other != want {
			t.Errorf("DataType i=%d as a four-byte id named %q, want %q", id, other, want)
		}
	}
}

func TestATypeThisPlatformCannotRepresentIsNotNamed(t *testing.T) {
	cases := map[string]*ua.NodeID{
		// Guid, ByteString, XmlElement and the rest of the built-ins past
		// DateTime: real OPC UA types with no place in the raw envelope.
		"Guid":                   ua.NewNumericNodeID(0, 14),
		"ByteString":             ua.NewNumericNodeID(0, 15),
		"Structure":              ua.NewNumericNodeID(0, 22),
		"Duration, a subtype":    ua.NewNumericNodeID(0, 290),
		"a vendor type":          ua.NewNumericNodeID(3, 3001),
		"a string id":            ua.NewStringNodeID(0, "Int32"),
		"namespace 0 is implied": ua.NewNumericNodeID(1, 6),
	}
	for name, nid := range cases {
		if got := builtinTypeName(nid); got != "" {
			t.Errorf("%s (%s) was named %q; an unrepresentable type must be "+
				"left undeclared, not guessed", name, nid, got)
		}
	}
}

func TestDisplayNameFallsBackToTheBrowseName(t *testing.T) {
	withDisplay := &ua.ReferenceDescription{
		DisplayName: &ua.LocalizedText{Text: "Press 1"},
		BrowseName:  &ua.QualifiedName{Name: "Press1"},
	}
	if got := displayName(withDisplay); got != "Press 1" {
		t.Errorf("got %q, want the display name", got)
	}

	// Every node has a browse name; the display name is optional, and an empty
	// one is a server saying nothing rather than saying "".
	blankDisplay := &ua.ReferenceDescription{
		DisplayName: &ua.LocalizedText{Text: ""},
		BrowseName:  &ua.QualifiedName{Name: "Press1"},
	}
	if got := displayName(blankDisplay); got != "Press1" {
		t.Errorf("got %q, want the browse name", got)
	}

	if got := displayName(&ua.ReferenceDescription{}); got != "" {
		t.Errorf("got %q, want empty: the address is all there is", got)
	}
}

func jsonFields(t reflect.Type) []string {
	out := make([]string, 0, t.NumField())
	for i := 0; i < t.NumField(); i++ {
		tag := t.Field(i).Tag.Get("json")
		if tag == "" || tag == "-" {
			continue
		}
		name := tag
		if c := indexByte(tag, ','); c >= 0 {
			name = tag[:c]
		}
		out = append(out, name)
	}
	return out
}

func indexByte(s string, b byte) int {
	for i := 0; i < len(s); i++ {
		if s[i] == b {
			return i
		}
	}
	return -1
}

func contains(haystack []string, needle string) bool {
	for _, h := range haystack {
		if h == needle {
			return true
		}
	}
	return false
}

func strPtr(s string) *string { return &s }
