package source

import (
	"context"
	"crypto/rsa"
	"fmt"
	"strings"

	"github.com/gopcua/opcua"
	"github.com/gopcua/opcua/id"
	"github.com/gopcua/opcua/ua"

	"uns/gateway/internal/contracts"
	"uns/gateway/internal/discover"
	"uns/gateway/internal/driver"
)

// Browse enumerates one level of a server's address space.
//
// One level, not the whole tree. A UI asks for a folder, shows what came back,
// and asks again when someone opens a child: walking the whole address space
// in one request would be minutes of work against a large server for an answer
// nobody has looked at yet, and `has_children` is there so the UI knows which
// entries are worth asking about.
//
// It opens its own short-lived session and closes it. Nothing here touches the
// sources the gateway is collecting from, and nothing it does survives the
// call: a browse against a device that is also configured neither disturbs its
// subscription nor appears in its health.
func (d Driver) Browse(
	ctx context.Context,
	req contracts.DiscoveryRequest,
) ([]driver.Node, error) {
	if req.Protocol != contracts.DiscoveryRequestProtocolOpcua || req.Opcua == nil {
		return nil, fmt.Errorf("source %s is not an opcua discovery request", req.SourceId)
	}

	client, err := d.open(ctx, req)
	if err != nil {
		return nil, err
	}
	defer func() { _ = client.Close(ctx) }()

	root, err := browseRoot(req)
	if err != nil {
		return nil, err
	}

	refs, err := children(ctx, client, root)
	if err != nil {
		return nil, fmt.Errorf("source %s: browse %s: %w", req.SourceId, root, err)
	}

	nodes := make([]driver.Node, 0, len(refs))
	for _, r := range refs {
		if r == nil || r.NodeID == nil {
			continue
		}
		nodes = append(nodes, driver.Node{
			Address:     r.NodeID.NodeID.String(),
			Name:        displayName(r),
			HasChildren: r.NodeClass == ua.NodeClassObject,
			Readable:    r.NodeClass == ua.NodeClassVariable,
		})
	}
	// Types come from the DataType attribute, read in one request for every
	// variable at once. See declaredTypes for why reading that attribute is
	// not the value read a browse must avoid.
	declaredTypes(ctx, client, refs, nodes)
	return nodes, nil
}

// Check opens a session on the device a request describes and closes it again.
func (d Driver) Check(ctx context.Context, req contracts.DiscoveryRequest) error {
	if req.Protocol != contracts.DiscoveryRequestProtocolOpcua || req.Opcua == nil {
		return fmt.Errorf("source %s is not an opcua discovery request", req.SourceId)
	}
	client, err := d.open(ctx, req)
	if err != nil {
		return err
	}
	return client.Close(ctx)
}

// open is a session of a request's own, on the terms collection has.
func (d Driver) open(ctx context.Context, req contracts.DiscoveryRequest) (*opcua.Client, error) {
	c := connectionOfRequest(req)
	c.key = d.Passwords

	// Before anything is dialled. A Refusal rather than a plain error: no
	// retry will make an unencrypted session one that somebody accepted, and
	// telling a person to try again would waste their afternoon.
	if err := insecureRefusal(c, d.AllowInsecure); err != nil {
		return nil, discover.Refuse("%s", err.Error())
	}

	var certDER []byte
	var key *rsa.PrivateKey
	if needsCertificate(c) {
		var err error
		// Named for the source so a server's trust list and audit log say
		// which source asked, the same as collection does.
		certDER, key, err = selfSignedCert(c.sourceID)
		if err != nil {
			return nil, fmt.Errorf("source %s: client certificate: %w", c.sourceID, err)
		}
	}

	opts, err := clientOptions(ctx, c, d.AllowInsecure, certDER, key)
	if err != nil {
		return nil, err
	}
	client, err := opcua.NewClient(c.endpoint, opts...)
	if err != nil {
		return nil, fmt.Errorf("source %s: new client: %w", c.sourceID, err)
	}
	if err := client.Connect(ctx); err != nil {
		return nil, fmt.Errorf("source %s: connect: %w", c.sourceID, err)
	}
	return client, nil
}

// BrowseRootID is where a browse starts when the request names no path: the
// Objects folder, which is where a server puts what it is actually for. The
// Root folder above it holds Types and Views as well, which is the server's
// own machinery and not a device's tags.
const BrowseRootID = "i=85"

func browseRoot(req contracts.DiscoveryRequest) (*ua.NodeID, error) {
	path := BrowseRootID
	if req.Path != nil && strings.TrimSpace(*req.Path) != "" {
		path = strings.TrimSpace(*req.Path)
	}
	nid, err := ua.ParseNodeID(path)
	if err != nil {
		// A path a person typed, so the refusal says what was wrong with it
		// rather than being retried against a server that cannot help.
		//
		// This catches less than it looks like it does, and deliberately:
		// ParseNodeID reads anything it does not recognise as a *string* node
		// id in namespace 0, so a typo like "Conveyer.Speed" parses cleanly as
		// s=Conveyer.Speed. That shape is legal and some servers really use
		// it, so it is not refused here; the typo surfaces one step later as
		// BadNodeIdUnknown from the server, which children() reports as a
		// failure naming the status. See TestABareStringIsAStringNodeIDNotAnError.
		return nil, discover.Refuse("%q is not a node id: %s", path, err)
	}
	return nid, nil
}

// children lists one level below a node, following every continuation point
// the server hands back.
//
// Servers are entitled to return a page at a time, and a browse that ignored
// the continuation point would show a person the first few hundred children of
// a large folder and call that the device. The limit on the total is
// discover.MaxNodes, applied by the caller, so paging stops once the answer is
// already more than a message may carry.
func children(
	ctx context.Context,
	client *opcua.Client,
	node *ua.NodeID,
) ([]*ua.ReferenceDescription, error) {
	desc := &ua.BrowseDescription{
		NodeID:          node,
		BrowseDirection: ua.BrowseDirectionForward,
		// Hierarchical references with subtypes: Organizes, HasComponent and
		// HasProperty all descend from it, and those three are how every
		// server this platform has met arranges a device. Asking for all
		// references instead would also return the type definitions and
		// modelling rules, which are the server describing itself.
		ReferenceTypeID: ua.NewNumericNodeID(0, id.HierarchicalReferences),
		IncludeSubtypes: true,
		NodeClassMask:   uint32(ua.NodeClassObject | ua.NodeClassVariable),
		ResultMask:      uint32(ua.BrowseResultMaskAll),
	}

	res, err := client.Browse(ctx, &ua.BrowseRequest{
		// 0 asks the server for as many as it wants to send; it answers with
		// a continuation point when it has more.
		RequestedMaxReferencesPerNode: 0,
		NodesToBrowse:                 []*ua.BrowseDescription{desc},
	})
	if err != nil {
		return nil, err
	}
	if len(res.Results) == 0 {
		return nil, fmt.Errorf("the server answered a browse with no result")
	}
	first := res.Results[0]
	if first.StatusCode != ua.StatusOK {
		return nil, fmt.Errorf("the server refused the browse: %s", first.StatusCode)
	}

	out := append([]*ua.ReferenceDescription(nil), first.References...)
	cp := first.ContinuationPoint
	for len(cp) > 0 && len(out) < discover.MaxNodes {
		if ctx.Err() != nil {
			return out, nil
		}
		next, err := client.BrowseNext(ctx, &ua.BrowseNextRequest{
			ContinuationPoints: [][]byte{cp},
		})
		if err != nil {
			// What is already in hand is a true partial answer; the caller
			// marks it truncated rather than discarding it.
			return out, nil
		}
		if len(next.Results) == 0 || next.Results[0].StatusCode != ua.StatusOK {
			return out, nil
		}
		out = append(out, next.Results[0].References...)
		cp = next.Results[0].ContinuationPoint
	}
	// A continuation point left open holds memory on the server until it times
	// out, so it is released when paging stops early.
	if len(cp) > 0 {
		_, _ = client.BrowseNext(ctx, &ua.BrowseNextRequest{
			ReleaseContinuationPoints: true,
			ContinuationPoints:        [][]byte{cp},
		})
	}
	return out, nil
}

// declaredTypes fills in DataType for the variables in nodes, from the
// server's own DataType attribute.
//
// This reads attributes, not values. The distinction is the whole reason a
// browse is safe: the Value attribute is the device's process value, and
// reading one can have side effects on some servers and is at best work nobody
// asked for; the DataType attribute is a fact about the address space, which
// is exactly what is being enumerated. Collection reads values. Discovery does
// not.
//
// Failures are silent on purpose. A type is a convenience -- it saves a person
// choosing one from a dropdown -- and a server that will not answer this must
// not cost them the list of nodes it already answered.
func declaredTypes(
	ctx context.Context,
	client *opcua.Client,
	refs []*ua.ReferenceDescription,
	nodes []driver.Node,
) {
	reads := make([]*ua.ReadValueID, 0, len(nodes))
	at := make([]int, 0, len(nodes))
	for i := range nodes {
		if !nodes[i].Readable || i >= len(refs) || refs[i] == nil || refs[i].NodeID == nil {
			continue
		}
		reads = append(reads, &ua.ReadValueID{
			NodeID:      refs[i].NodeID.NodeID,
			AttributeID: ua.AttributeIDDataType,
		})
		at = append(at, i)
	}
	if len(reads) == 0 {
		return
	}

	res, err := client.Read(ctx, &ua.ReadRequest{
		// 0 means "whatever the server has", which for an attribute of the
		// address space is the only sensible answer; a max age would let a
		// server hand back a cached type.
		MaxAge:             0,
		TimestampsToReturn: ua.TimestampsToReturnNeither,
		NodesToRead:        reads,
	})
	if err != nil || res == nil || len(res.Results) != len(at) {
		return
	}
	for j, dv := range res.Results {
		if dv == nil || dv.Status != ua.StatusOK || dv.Value == nil {
			continue
		}
		nid, ok := dv.Value.Value().(*ua.NodeID)
		if !ok || nid == nil {
			continue
		}
		if name := builtinTypeName(nid); name != "" {
			nodes[at[j]].DataType = name
		}
	}
}

// builtinTypeName maps a DataType node id onto the platform's type vocabulary,
// or "" for anything else.
//
// The numeric identifiers of the built-in DataType nodes in namespace 0 are
// the OPC UA built-in type numbers: Boolean is i=1, Int32 is i=6, Double is
// i=11. That is the specification's own numbering, which is why this can hand
// the identifier straight to TypeName -- the same function the collection path
// uses to name a sample's type, so a tag's declared type here and its reported
// type later cannot disagree.
//
// Anything outside that range is a type this platform has no representation
// for: a structure, an enumeration, or a subtype such as Duration. Those come
// back as "" and the node is offered with no declared type, which is honest
// and still collectable -- the gateway will report whatever arrives.
func builtinTypeName(nid *ua.NodeID) string {
	if nid.Namespace() != 0 {
		return ""
	}
	// A numeric node id has three encodings on the wire -- two-byte, four-byte
	// and full numeric -- and a server may use any of them for the same node.
	// Checking only one of the three would make the declared type depend on
	// how the server chose to encode it.
	switch nid.Type() {
	case ua.NodeIDTypeTwoByte, ua.NodeIDTypeFourByte, ua.NodeIDTypeNumeric:
	default:
		return ""
	}
	n := nid.IntID()
	if n < uint32(ua.TypeIDBoolean) || n > uint32(ua.TypeIDDateTime) {
		return ""
	}
	return TypeName(ua.TypeID(n))
}

// displayName prefers what a server means for people to read, falling back to
// the browse name, which every node has.
func displayName(r *ua.ReferenceDescription) string {
	if r.DisplayName != nil && r.DisplayName.Text != "" {
		return r.DisplayName.Text
	}
	if r.BrowseName != nil {
		return r.BrowseName.Name
	}
	return ""
}
